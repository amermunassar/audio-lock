//! `AudioBackend` on Core Audio's documented interfaces.

use std::cell::RefCell;
use std::collections::HashMap;

use audiolock_engine::backend::Result;
use audiolock_engine::{
    AppIdentity, AudioBackend, BackendError, DeviceId, DeviceInfo, DeviceState, EventSink, Flow,
    LevelState, MicUser, Role, SessionId, SessionInfo,
};
use windows::core::{Interface, Result as WinResult, HSTRING};
use windows::Win32::Devices::FunctionDiscovery::{
    PKEY_Device_ContainerId, PKEY_Device_FriendlyName,
};
use windows::Win32::Foundation::{PROPERTYKEY, S_OK};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioMeterInformation,
};
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, eMultimedia, eRender, AudioSessionStateActive,
    AudioSessionStateExpired, IAudioSessionControl2, IAudioSessionEvents, IAudioSessionManager2,
    IAudioSessionNotification, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
    ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE, DEVICE_STATEMASK_ALL,
    DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED, DEVICE_STATE_NOTPRESENT,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL, STGM_READ};
use windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
};

use crate::callbacks::{
    DeviceCallback, LevelCallback, NewSessionCallback, SessionCallback, EVENT_CONTEXT,
};
use crate::process;
use crate::util::{take_string, to_backend, DEVICE_INVALIDATED};

pub struct WindowsAudio {
    sink: EventSink,
    objects: Option<Objects>,
}

/// Everything that goes stale together.
struct Objects {
    enumerator: IMMDeviceEnumerator,
    device_callback: IMMNotificationClient,
    /// Connected devices we listen to. Kept in step by `devices`.
    endpoints: RefCell<HashMap<DeviceId, Endpoint>>,
}

struct Endpoint {
    device: IMMDevice,
    flow: Flow,
    volume: IAudioEndpointVolume,
    level_callback: IAudioEndpointVolumeCallback,
    sessions: IAudioSessionManager2,
    session_callback: IAudioSessionNotification,
    open: RefCell<HashMap<SessionId, Session>>,
}

struct Session {
    control: IAudioSessionControl2,
    volume: ISimpleAudioVolume,
    callback: IAudioSessionEvents,
    pid: u32,
    app: AppIdentity,
    name: String,
}

// Callbacks must be unregistered before the objects go, or Windows may call
// into freed memory. Failures are fine: the object was already dead.

impl Drop for Objects {
    fn drop(&mut self) {
        self.endpoints.borrow_mut().clear();
        let _ = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.device_callback)
        };
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.open.borrow_mut().clear();
        unsafe {
            let _ = self
                .sessions
                .UnregisterSessionNotification(&self.session_callback);
            let _ = self
                .volume
                .UnregisterControlChangeNotify(&self.level_callback);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = unsafe {
            self.control
                .UnregisterAudioSessionNotification(&self.callback)
        };
    }
}

impl WindowsAudio {
    pub fn new(sink: EventSink) -> Self {
        Self {
            sink,
            objects: None,
        }
    }

    fn objects(&self) -> Result<&Objects> {
        let missing = || BackendError::Lost("not built yet".into());
        self.objects.as_ref().ok_or_else(missing)
    }

    /// Runs `f` on a connected device. A device that was just unplugged is
    /// "not found"; one that is still there but broken means audio is lost.
    fn on_device<T>(&self, id: &str, f: impl FnOnce(&Endpoint) -> WinResult<T>) -> Result<T> {
        let objects = self.objects()?;
        let mut endpoints = objects.endpoints.borrow_mut();
        let endpoint = endpoints.get(id).ok_or(BackendError::NotFound)?;
        let error = match f(endpoint) {
            Ok(value) => return Ok(value),
            Err(e) => e,
        };
        let state = unsafe { endpoint.device.GetState() };
        if error.code() == DEVICE_INVALIDATED && state.is_ok_and(|s| s != DEVICE_STATE_ACTIVE) {
            endpoints.remove(id);
            return Err(BackendError::NotFound);
        }
        Err(to_backend(error))
    }
}

impl Objects {
    fn build(sink: &EventSink) -> WinResult<Self> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device_callback: IMMNotificationClient =
                DeviceCallback { sink: sink.clone() }.into();
            enumerator.RegisterEndpointNotificationCallback(&device_callback)?;
            Ok(Self {
                enumerator,
                device_callback,
                endpoints: RefCell::default(),
            })
        }
    }

    fn list(&self, flow: Flow, sink: &EventSink) -> WinResult<Vec<DeviceInfo>> {
        let data_flow = match flow {
            Flow::Output => eRender,
            Flow::Mic => eCapture,
        };
        let mut found = Vec::new();
        let mut endpoints = self.endpoints.borrow_mut();
        unsafe {
            let all = self
                .enumerator
                .EnumAudioEndpoints(data_flow, DEVICE_STATE(DEVICE_STATEMASK_ALL))?;
            for i in 0..all.GetCount()? {
                let device = all.Item(i)?;
                // One odd device must not hide the others.
                let Ok(info) = describe(&device, flow) else {
                    continue;
                };
                if info.connected() && !endpoints.contains_key(&info.id) {
                    match Endpoint::open(device, &info.id, flow, sink) {
                        Ok(endpoint) => {
                            endpoints.insert(info.id.clone(), endpoint);
                        }
                        Err(e) => audiolock_engine::applog::write(
                            crate::clock::now().wall,
                            &format!("can't listen to {}: {e}", info.name),
                        ),
                    }
                }
                found.push(info);
            }
        }
        endpoints.retain(|id, endpoint| {
            endpoint.flow != flow || found.iter().any(|d| d.id == *id && d.connected())
        });
        Ok(found)
    }
}

fn describe(device: &IMMDevice, flow: Flow) -> WinResult<DeviceInfo> {
    unsafe {
        let id = take_string(device.GetId()?).unwrap_or_default();
        let state = match device.GetState()? {
            DEVICE_STATE_ACTIVE => DeviceState::Active,
            DEVICE_STATE_DISABLED => DeviceState::Disabled,
            DEVICE_STATE_NOTPRESENT => DeviceState::NotPresent,
            _ => DeviceState::Unplugged,
        };
        let name = property(device, &PKEY_Device_FriendlyName);
        let name = name.unwrap_or_else(|| "Unknown device".into());
        Ok(DeviceInfo {
            hands_free: name.contains("Hands-Free"),
            container: property(device, &PKEY_Device_ContainerId),
            id,
            name,
            flow,
            state,
        })
    }
}

fn property(device: &IMMDevice, key: &PROPERTYKEY) -> Option<String> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let mut value = store.GetValue(key).ok()?;
        let text = PropVariantToStringAlloc(&value).ok().and_then(take_string);
        let _ = PropVariantClear(&mut value);
        text.filter(|t| !t.is_empty())
    }
}

impl Endpoint {
    fn open(device: IMMDevice, id: &str, flow: Flow, sink: &EventSink) -> WinResult<Self> {
        unsafe {
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            let sessions: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let level_callback: IAudioEndpointVolumeCallback = LevelCallback {
                sink: sink.clone(),
                device: id.into(),
            }
            .into();
            let session_callback: IAudioSessionNotification = NewSessionCallback {
                sink: sink.clone(),
                device: id.into(),
                flow,
            }
            .into();
            volume.RegisterControlChangeNotify(&level_callback)?;
            // From here `Drop` unregisters whatever was registered.
            let endpoint = Self {
                device,
                flow,
                volume,
                level_callback,
                sessions,
                session_callback,
                open: RefCell::default(),
            };
            endpoint
                .sessions
                .RegisterSessionNotification(&endpoint.session_callback)?;
            // Windows sends no new-session callbacks until the sessions have
            // been listed once.
            endpoint.refresh(id, sink)?;
            Ok(endpoint)
        }
    }

    /// Brings `open` in line with the sessions that exist now.
    fn refresh(&self, device: &str, sink: &EventSink) -> WinResult<()> {
        let mut open = self.open.borrow_mut();
        let mut alive = Vec::new();
        unsafe {
            let list = self.sessions.GetSessionEnumerator()?;
            for i in 0..list.GetCount()? {
                // Sessions can end while we read them; skip those.
                let Ok(control) = list.GetSession(i) else {
                    continue;
                };
                let Ok(control) = control.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                if control
                    .GetState()
                    .is_ok_and(|s| s == AudioSessionStateExpired)
                {
                    continue;
                }
                let Ok(id) = control.GetSessionInstanceIdentifier() else {
                    continue;
                };
                let Some(id) = take_string(id) else { continue };
                if !open.contains_key(&id) {
                    let callback: IAudioSessionEvents = SessionCallback {
                        sink: sink.clone(),
                        device: device.into(),
                        flow: self.flow,
                        session: id.clone(),
                    }
                    .into();
                    match Session::open(control, callback) {
                        Ok(session) => {
                            open.insert(id.clone(), session);
                        }
                        Err(_) => continue,
                    }
                }
                alive.push(id);
            }
        }
        open.retain(|id, _| alive.contains(id));
        Ok(())
    }
}

impl Session {
    fn open(control: IAudioSessionControl2, callback: IAudioSessionEvents) -> WinResult<Self> {
        unsafe {
            let volume: ISimpleAudioVolume = control.cast()?;
            let pid = control.GetProcessId().unwrap_or(0);
            let (app, name) = if control.IsSystemSoundsSession() == S_OK {
                let app = AppIdentity {
                    system_sounds: true,
                    ..Default::default()
                };
                (app, "System sounds".to_string())
            } else {
                process::identify(pid)
            };
            control.RegisterAudioSessionNotification(&callback)?;
            Ok(Self {
                control,
                volume,
                callback,
                pid,
                app,
                name,
            })
        }
    }
}

/// COM can create the enumerator while the audio service is stopped, and then
/// no callback ever arrives. So ask Windows whether the service is running.
fn audio_service_running() -> WinResult<bool> {
    unsafe {
        let manager = OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?;
        let service = OpenServiceW(manager, &HSTRING::from("Audiosrv"), SERVICE_QUERY_STATUS);
        let mut status = SERVICE_STATUS::default();
        let result = service.and_then(|service| {
            let result = QueryServiceStatus(service, &mut status);
            let _ = CloseServiceHandle(service);
            result
        });
        let _ = CloseServiceHandle(manager);
        result.map(|()| status.dwCurrentState == SERVICE_RUNNING)
    }
}

impl AudioBackend for WindowsAudio {
    fn release(&mut self) {
        self.objects = None;
    }

    fn rebuild(&mut self) -> Result<()> {
        self.objects = None;
        // If the question itself fails, go on and let Core Audio answer.
        if let Ok(false) = audio_service_running() {
            return Err(BackendError::Lost("Windows Audio isn't running".into()));
        }
        let objects = Objects::build(&self.sink).map_err(to_backend)?;
        for flow in Flow::ALL {
            objects.list(flow, &self.sink).map_err(to_backend)?;
        }
        self.objects = Some(objects);
        Ok(())
    }

    fn devices(&self, flow: Flow) -> Result<Vec<DeviceInfo>> {
        let objects = self.objects()?;
        objects.list(flow, &self.sink).map_err(to_backend)
    }

    fn default_device(&self, flow: Flow, role: Role) -> Result<Option<DeviceId>> {
        let flow = match flow {
            Flow::Output => eRender,
            Flow::Mic => eCapture,
        };
        let role = match role {
            Role::Console => eConsole,
            Role::Multimedia => eMultimedia,
            Role::Communications => eCommunications,
        };
        let enumerator = &self.objects()?.enumerator;
        let found = unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) };
        match found.map_err(to_backend) {
            Ok(device) => {
                let id = unsafe { device.GetId() }.map_err(to_backend)?;
                Ok(take_string(id))
            }
            // No device of this kind is connected.
            Err(BackendError::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn level(&self, device: &str) -> Result<LevelState> {
        self.on_device(device, |d| unsafe {
            Ok(LevelState {
                level: d.volume.GetMasterVolumeLevelScalar()?,
                muted: d.volume.GetMute()?.as_bool(),
            })
        })
    }

    fn set_level(&mut self, device: &str, level: f32) -> Result<()> {
        let level = level.clamp(0.0, 1.0);
        self.on_device(device, |d| unsafe {
            d.volume.SetMasterVolumeLevelScalar(level, &EVENT_CONTEXT)
        })
    }

    fn set_mute(&mut self, device: &str, muted: bool) -> Result<()> {
        self.on_device(device, |d| unsafe {
            d.volume.SetMute(muted, &EVENT_CONTEXT)
        })
    }

    fn peak(&self, device: &str) -> Result<f32> {
        self.on_device(device, |d| unsafe {
            let meter: IAudioMeterInformation = d.device.Activate(CLSCTX_ALL, None)?;
            meter.GetPeakValue()
        })
    }

    fn mic_users(&self, device: &str) -> Result<Vec<MicUser>> {
        let own_pid = std::process::id();
        self.on_device(device, |d| {
            d.refresh(device, &self.sink)?;
            let open = d.open.borrow();
            let using = open.values().filter(|s| {
                let state = unsafe { s.control.GetState() };
                s.pid != own_pid && state.is_ok_and(|s| s == AudioSessionStateActive)
            });
            Ok(using
                .map(|s| MicUser {
                    app: s.app.clone(),
                    name: s.name.clone(),
                })
                .collect())
        })
    }

    fn sessions(&self) -> Result<Vec<SessionInfo>> {
        let outputs: Vec<DeviceId> = {
            let endpoints = self.objects()?.endpoints.borrow();
            let outputs = endpoints.iter().filter(|(_, e)| e.flow == Flow::Output);
            outputs.map(|(id, _)| id.clone()).collect()
        };
        let mut all = Vec::new();
        for device in outputs {
            let listed = self.on_device(&device, |d| {
                d.refresh(&device, &self.sink)?;
                let open = d.open.borrow();
                for (id, s) in open.iter() {
                    let (volume, muted) =
                        unsafe { (s.volume.GetMasterVolume(), s.volume.GetMute()) };
                    let (Ok(volume), Ok(muted)) = (volume, muted) else {
                        continue;
                    };
                    all.push(SessionInfo {
                        id: id.clone(),
                        device: device.clone(),
                        app: s.app.clone(),
                        name: s.name.clone(),
                        volume,
                        muted: muted.as_bool(),
                    });
                }
                Ok(())
            });
            match listed {
                Ok(()) | Err(BackendError::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(all)
    }

    fn set_session_volume(&mut self, session: &str, volume: f32) -> Result<()> {
        let device = {
            let endpoints = self.objects()?.endpoints.borrow();
            let owner = endpoints
                .iter()
                .find(|(_, e)| e.open.borrow().contains_key(session));
            owner.map(|(id, _)| id.clone())
        };
        let device = device.ok_or(BackendError::NotFound)?;
        self.on_device(&device, |d| match d.open.borrow().get(session) {
            Some(s) => unsafe {
                s.volume
                    .SetMasterVolume(volume.clamp(0.0, 1.0), &EVENT_CONTEXT)
            },
            None => Ok(()),
        })
    }
}
