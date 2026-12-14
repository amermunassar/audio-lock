//! COM callbacks. Windows calls these on its own threads and they must return
//! quickly, so each one builds an event, posts it and returns. None of them
//! calls back into an audio API.

use std::panic::{catch_unwind, AssertUnwindSafe};

use audiolock_engine::{AudioEvent, DeviceId, EventSink, Flow, SessionId};
use windows::core::{implement, Ref, Result, BOOL, GUID, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    eCapture, eRender, AudioSessionDisconnectReason, AudioSessionState, AudioSessionStateExpired,
    DisconnectReasonServerShutdown, EDataFlow, ERole, IAudioSessionControl, IAudioSessionEvents,
    IAudioSessionEvents_Impl, IAudioSessionNotification, IAudioSessionNotification_Impl,
    IMMNotificationClient, IMMNotificationClient_Impl, AUDIO_VOLUME_NOTIFICATION_DATA,
    DEVICE_STATE,
};

/// Attached to every change we make. A notification carrying it is our own.
pub const EVENT_CONTEXT: GUID = GUID::from_u128(0x6b7f4c1e_93d2_4a58_b0c6_5e1d8a27f349);

/// SAFETY: `context` is null or points at a GUID for the whole callback, as
/// the Core Audio callback contracts promise.
unsafe fn is_ours(context: *const GUID) -> bool {
    unsafe { context.as_ref() == Some(&EVENT_CONTEXT) }
}

/// Posts an event. A panic must never travel back into Windows.
fn post(sink: &EventSink, event: impl FnOnce() -> Option<AudioEvent>) -> Result<()> {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if let Some(event) = event() {
            sink(event);
        }
    }));
    if result.is_err() {
        audiolock_engine::applog::write(crate::clock::now().wall, "panic in an audio callback");
    }
    Ok(())
}

#[implement(IMMNotificationClient)]
pub struct DeviceCallback {
    pub sink: EventSink,
}

impl IMMNotificationClient_Impl for DeviceCallback_Impl {
    fn OnDeviceStateChanged(&self, _id: &PCWSTR, _state: DEVICE_STATE) -> Result<()> {
        post(&self.sink, || Some(AudioEvent::DevicesChanged))
    }

    fn OnDeviceAdded(&self, _id: &PCWSTR) -> Result<()> {
        post(&self.sink, || Some(AudioEvent::DevicesChanged))
    }

    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> Result<()> {
        post(&self.sink, || Some(AudioEvent::DevicesChanged))
    }

    #[allow(non_upper_case_globals)]
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, _role: ERole, _id: &PCWSTR) -> Result<()> {
        post(&self.sink, || {
            let flow = match flow {
                eRender => Flow::Output,
                eCapture => Flow::Mic,
                _ => return None,
            };
            Some(AudioEvent::DefaultChanged { flow })
        })
    }

    fn OnPropertyValueChanged(&self, _id: &PCWSTR, key: &PROPERTYKEY) -> Result<()> {
        post(&self.sink, || {
            (*key == PKEY_Device_FriendlyName).then_some(AudioEvent::DevicesChanged)
        })
    }
}

#[implement(IAudioEndpointVolumeCallback)]
pub struct LevelCallback {
    pub sink: EventSink,
    pub device: DeviceId,
}

impl IAudioEndpointVolumeCallback_Impl for LevelCallback_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        post(&self.sink, || {
            // SAFETY: Windows passes a valid struct for the whole callback.
            let data = unsafe { data.as_ref() }?;
            Some(AudioEvent::LevelChanged {
                device: self.device.clone(),
                own: data.guidEventContext == EVENT_CONTEXT,
            })
        })
    }
}

#[implement(IAudioSessionNotification)]
pub struct NewSessionCallback {
    pub sink: EventSink,
    pub device: DeviceId,
    pub flow: Flow,
}

impl IAudioSessionNotification_Impl for NewSessionCallback_Impl {
    fn OnSessionCreated(&self, _session: Ref<IAudioSessionControl>) -> Result<()> {
        post(&self.sink, || {
            Some(AudioEvent::SessionsChanged {
                device: self.device.clone(),
                flow: self.flow,
            })
        })
    }
}

#[implement(IAudioSessionEvents)]
pub struct SessionCallback {
    pub sink: EventSink,
    pub device: DeviceId,
    pub flow: Flow,
    pub session: SessionId,
}

impl SessionCallback {
    fn sessions_changed(&self) -> AudioEvent {
        AudioEvent::SessionsChanged {
            device: self.device.clone(),
            flow: self.flow,
        }
    }
}

impl IAudioSessionEvents_Impl for SessionCallback_Impl {
    fn OnDisplayNameChanged(&self, _name: &PCWSTR, _context: *const GUID) -> Result<()> {
        Ok(())
    }

    fn OnIconPathChanged(&self, _path: &PCWSTR, _context: *const GUID) -> Result<()> {
        Ok(())
    }

    fn OnSimpleVolumeChanged(&self, _volume: f32, _mute: BOOL, ctx: *const GUID) -> Result<()> {
        post(&self.sink, || {
            // A capture session's own volume isn't the mic level.
            (self.flow == Flow::Output).then(|| AudioEvent::SessionVolumeChanged {
                session: self.session.clone(),
                own: unsafe { is_ours(ctx) },
            })
        })
    }

    fn OnChannelVolumeChanged(
        &self,
        _count: u32,
        _volumes: *const f32,
        _changed: u32,
        _context: *const GUID,
    ) -> Result<()> {
        Ok(())
    }

    fn OnGroupingParamChanged(&self, _param: *const GUID, _context: *const GUID) -> Result<()> {
        Ok(())
    }

    fn OnStateChanged(&self, state: AudioSessionState) -> Result<()> {
        post(&self.sink, || {
            // Active and inactive say who is using the mic. For output, every
            // play and pause would land here, and only the end matters.
            let matters = self.flow == Flow::Mic || state == AudioSessionStateExpired;
            matters.then(|| self.sessions_changed())
        })
    }

    fn OnSessionDisconnected(&self, reason: AudioSessionDisconnectReason) -> Result<()> {
        post(&self.sink, || {
            Some(if reason == DisconnectReasonServerShutdown {
                AudioEvent::AudioLost
            } else {
                self.sessions_changed()
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Calls the callback objects directly. No audio API is involved.
    #[test]
    fn callbacks_post_events_and_recognise_our_own_changes() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink: EventSink = {
            let events = events.clone();
            Arc::new(move |e| events.lock().unwrap().push(e))
        };
        let level: IAudioEndpointVolumeCallback = LevelCallback {
            sink: sink.clone(),
            device: "m".into(),
        }
        .into();
        for context in [EVENT_CONTEXT, GUID::zeroed()] {
            let mut data = AUDIO_VOLUME_NOTIFICATION_DATA {
                guidEventContext: context,
                ..Default::default()
            };
            unsafe { level.OnNotify(&mut data).unwrap() };
        }
        let session: IAudioSessionEvents = SessionCallback {
            sink,
            device: "o".into(),
            flow: Flow::Output,
            session: "s".into(),
        }
        .into();
        unsafe {
            session
                .OnSimpleVolumeChanged(0.5, false, std::ptr::null())
                .unwrap();
            session
                .OnSessionDisconnected(DisconnectReasonServerShutdown)
                .unwrap();
        }
        let level = |own| AudioEvent::LevelChanged {
            device: "m".into(),
            own,
        };
        assert_eq!(
            *events.lock().unwrap(),
            [
                level(true),
                level(false),
                AudioEvent::SessionVolumeChanged {
                    session: "s".into(),
                    own: false
                },
                AudioEvent::AudioLost,
            ]
        );
    }

    #[test]
    fn a_panicking_sink_never_reaches_windows() {
        let sink: EventSink = Arc::new(|_| panic!("boom"));
        assert!(post(&sink, || Some(AudioEvent::DevicesChanged)).is_ok());
    }
}
