//! An in-memory audio system for tests. Touches no real device.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::backend::{AudioBackend, BackendError, DeviceSwitcher, EventSink, Result};
use crate::types::*;

#[derive(Default)]
pub struct FakeState {
    pub devices: Vec<DeviceInfo>,
    pub levels: HashMap<DeviceId, LevelState>,
    pub defaults: HashMap<(Flow, Role), DeviceId>,
    pub sessions: Vec<SessionInfo>,
    pub mic_users: HashMap<DeviceId, Vec<MicUser>>,
    /// Waiting to be delivered, when no sink is set.
    pub events: VecDeque<AudioEvent>,
    pub sink: Option<EventSink>,
    /// Every call fails with this until it is cleared.
    pub fail: Option<BackendError>,
    pub switcher_broken: bool,
    /// The next rebuild blocks for this long.
    pub hang_next_rebuild: Option<std::time::Duration>,
    pub level_writes: usize,
    pub default_writes: usize,
    pub session_writes: usize,
    pub rebuilds: usize,
}

impl FakeState {
    fn emit(&mut self, event: AudioEvent) {
        match &self.sink {
            Some(sink) => sink(event),
            None => self.events.push_back(event),
        }
    }

    fn check(&self) -> Result<()> {
        self.fail.clone().map_or(Ok(()), Err)
    }
}

#[derive(Clone, Default)]
pub struct FakeAudio(Arc<Mutex<FakeState>>);

impl FakeAudio {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn state(&self) -> MutexGuard<'_, FakeState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn add(&self, flow: Flow, id: &str, name: &str) {
        let mut s = self.state();
        s.devices.push(DeviceInfo {
            id: id.into(),
            name: name.into(),
            flow,
            state: DeviceState::Active,
            container: None,
            hands_free: name.contains("Hands-Free"),
        });
        let level = LevelState {
            level: 0.8,
            muted: false,
        };
        s.levels.insert(id.into(), level);
        for role in Role::ALL {
            s.defaults.entry((flow, role)).or_insert(id.into());
        }
        s.emit(AudioEvent::DevicesChanged);
    }

    pub fn set_state(&self, id: &str, state: DeviceState) {
        let mut s = self.state();
        for d in s.devices.iter_mut().filter(|d| d.id == id) {
            d.state = state;
        }
        s.emit(AudioEvent::DevicesChanged);
        if state == DeviceState::Active {
            return;
        }
        // Like Windows: a default that goes away is replaced by another device.
        let Some(flow) = s.devices.iter().find(|d| d.id == id).map(|d| d.flow) else {
            return;
        };
        let next = s
            .devices
            .iter()
            .find(|d| d.flow == flow && d.connected())
            .map(|d| d.id.clone());
        for role in Role::ALL {
            if s.defaults.get(&(flow, role)).is_some_and(|d| d == id) {
                match &next {
                    Some(next) => s.defaults.insert((flow, role), next.clone()),
                    None => s.defaults.remove(&(flow, role)),
                };
                s.emit(AudioEvent::DefaultChanged { flow });
            }
        }
    }

    pub fn unplug(&self, id: &str) {
        self.set_state(id, DeviceState::Unplugged);
    }

    pub fn plug(&self, id: &str) {
        self.set_state(id, DeviceState::Active);
    }

    /// Windows or another app picks a default device.
    pub fn steal_default(&self, flow: Flow, id: &str) {
        let mut s = self.state();
        for role in Role::ALL {
            s.defaults.insert((flow, role), id.into());
            s.emit(AudioEvent::DefaultChanged { flow });
        }
    }

    /// Another app moves a level.
    pub fn app_sets_level(&self, id: &str, level: f32) {
        let mut s = self.state();
        s.levels.get_mut(id).expect("known device").level = level;
        s.emit(AudioEvent::LevelChanged {
            device: id.into(),
            own: false,
        });
    }

    pub fn app_sets_mute(&self, id: &str, muted: bool) {
        let mut s = self.state();
        s.levels.get_mut(id).expect("known device").muted = muted;
        s.emit(AudioEvent::LevelChanged {
            device: id.into(),
            own: false,
        });
    }

    pub fn set_mic_users(&self, id: &str, names: &[&str]) {
        let users = names
            .iter()
            .map(|name| MicUser {
                app: exe(name),
                name: name.to_string(),
            })
            .collect();
        let mut s = self.state();
        s.mic_users.insert(id.into(), users);
        s.emit(AudioEvent::SessionsChanged {
            device: id.into(),
            flow: Flow::Mic,
        });
    }

    pub fn open_session(&self, id: &str, device: &str, app: AppIdentity, volume: f32) {
        let name = match app.exe_name() {
            Some(exe) => exe.trim_end_matches(".exe").to_string(),
            None => app.package_family.clone().unwrap_or("System sounds".into()),
        };
        let mut s = self.state();
        s.sessions.push(SessionInfo {
            id: id.into(),
            device: device.into(),
            app,
            name,
            volume,
            muted: false,
        });
        s.emit(AudioEvent::SessionsChanged {
            device: device.into(),
            flow: Flow::Output,
        });
    }

    pub fn close_session(&self, id: &str) {
        let mut s = self.state();
        let Some(at) = s.sessions.iter().position(|x| x.id == id) else {
            return;
        };
        let device = s.sessions.remove(at).device;
        s.emit(AudioEvent::SessionsChanged {
            device,
            flow: Flow::Output,
        });
    }

    pub fn app_sets_volume(&self, session: &str, volume: f32) {
        let mut s = self.state();
        let found = s.sessions.iter_mut().find(|x| x.id == session);
        found.expect("known session").volume = volume;
        s.emit(AudioEvent::SessionVolumeChanged {
            session: session.into(),
            own: false,
        });
    }

    pub fn volume_of(&self, session: &str) -> f32 {
        let s = self.state();
        let found = s.sessions.iter().find(|x| x.id == session);
        found.expect("known session").volume
    }

    pub fn level_of(&self, id: &str) -> f32 {
        self.state().levels[id].level
    }

    pub fn default_of(&self, flow: Flow, role: Role) -> Option<DeviceId> {
        self.state().defaults.get(&(flow, role)).cloned()
    }
}

/// An identity for a normal desktop app, such as `exe("Zoom")`.
pub fn exe(name: &str) -> AppIdentity {
    AppIdentity {
        exe_path: Some(format!(r"C:\Apps\{name}\{name}.exe")),
        ..Default::default()
    }
}

impl AudioBackend for FakeAudio {
    fn release(&mut self) {}

    fn rebuild(&mut self) -> Result<()> {
        let hang = self.state().hang_next_rebuild.take();
        if let Some(time) = hang {
            std::thread::sleep(time);
        }
        let mut s = self.state();
        s.check()?;
        s.rebuilds += 1;
        Ok(())
    }

    fn devices(&self, flow: Flow) -> Result<Vec<DeviceInfo>> {
        let s = self.state();
        s.check()?;
        let of_flow = s.devices.iter().filter(|d| d.flow == flow);
        Ok(of_flow.cloned().collect())
    }

    fn default_device(&self, flow: Flow, role: Role) -> Result<Option<DeviceId>> {
        let s = self.state();
        s.check()?;
        Ok(s.defaults.get(&(flow, role)).cloned())
    }

    fn level(&self, device: &str) -> Result<LevelState> {
        let s = self.state();
        s.check()?;
        s.levels.get(device).copied().ok_or(BackendError::NotFound)
    }

    fn set_level(&mut self, device: &str, level: f32) -> Result<()> {
        let mut s = self.state();
        s.check()?;
        let found = s.levels.get_mut(device);
        found.ok_or(BackendError::NotFound)?.level = level;
        s.level_writes += 1;
        s.emit(AudioEvent::LevelChanged {
            device: device.into(),
            own: true,
        });
        Ok(())
    }

    fn set_mute(&mut self, device: &str, muted: bool) -> Result<()> {
        let mut s = self.state();
        s.check()?;
        let found = s.levels.get_mut(device);
        found.ok_or(BackendError::NotFound)?.muted = muted;
        s.level_writes += 1;
        s.emit(AudioEvent::LevelChanged {
            device: device.into(),
            own: true,
        });
        Ok(())
    }

    fn peak(&self, _device: &str) -> Result<f32> {
        self.state().check().map(|()| 0.25)
    }

    fn mic_users(&self, device: &str) -> Result<Vec<MicUser>> {
        let s = self.state();
        s.check()?;
        Ok(s.mic_users.get(device).cloned().unwrap_or_default())
    }

    fn sessions(&self) -> Result<Vec<SessionInfo>> {
        let s = self.state();
        s.check()?;
        Ok(s.sessions.clone())
    }

    fn set_session_volume(&mut self, session: &str, volume: f32) -> Result<()> {
        let mut s = self.state();
        s.check()?;
        let found = s.sessions.iter_mut().find(|x| x.id == session);
        found.ok_or(BackendError::NotFound)?.volume = volume;
        s.session_writes += 1;
        s.emit(AudioEvent::SessionVolumeChanged {
            session: session.into(),
            own: true,
        });
        Ok(())
    }
}

impl DeviceSwitcher for FakeAudio {
    fn set_default(&mut self, device: &str, role: Role) -> Result<()> {
        let mut s = self.state();
        s.check()?;
        if s.switcher_broken {
            return Err(BackendError::Other("no IPolicyConfig".into()));
        }
        let info = s.devices.iter().find(|d| d.id == device);
        let flow = info.ok_or(BackendError::NotFound)?.flow;
        s.defaults.insert((flow, role), device.into());
        s.default_writes += 1;
        s.emit(AudioEvent::DefaultChanged { flow });
        Ok(())
    }
}
