use serde::{Deserialize, Serialize};

pub type DeviceId = String;
pub type SessionId = String;

/// Monotonic time for timers, wall time for logs and text. Both in milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Now {
    pub mono: u64,
    /// Unix time, UTC.
    pub wall: i64,
    /// Local time minus UTC.
    pub local_offset: i64,
}

impl Now {
    /// Days since 1970 in local time; changes at local midnight.
    pub fn local_day(&self) -> i64 {
        (self.wall + self.local_offset).div_euclid(86_400_000)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Flow {
    Output,
    Mic,
}

impl Flow {
    pub const ALL: [Flow; 2] = [Flow::Output, Flow::Mic];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    Console,
    Multimedia,
    Communications,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Console, Role::Multimedia, Role::Communications];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceState {
    Active,
    Disabled,
    NotPresent,
    Unplugged,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub id: DeviceId,
    pub name: String,
    pub flow: Flow,
    pub state: DeviceState,
    /// Shared by all endpoints of one physical device. Used to group a
    /// Bluetooth headset's stereo and Hands-Free endpoints.
    pub container: Option<String>,
    pub hands_free: bool,
}

impl DeviceInfo {
    pub fn connected(&self) -> bool {
        self.state == DeviceState::Active
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelState {
    pub level: f32,
    pub muted: bool,
}

/// What Windows can tell us about the app behind an audio session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppIdentity {
    pub exe_path: Option<String>,
    pub package_family: Option<String>,
    pub system_sounds: bool,
}

impl AppIdentity {
    pub fn exe_name(&self) -> Option<&str> {
        self.exe_path.as_deref().map(file_name)
    }
}

pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionInfo {
    pub id: SessionId,
    pub device: DeviceId,
    pub app: AppIdentity,
    /// Friendly name, such as "Discord".
    pub name: String,
    pub volume: f32,
    pub muted: bool,
}

/// An app that has the microphone open right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MicUser {
    pub app: AppIdentity,
    pub name: String,
}

/// Everything the audio layer can report. Callbacks build one of these, post
/// it and return; they never do any work.
#[derive(Clone, Debug, PartialEq)]
pub enum AudioEvent {
    /// `own` is set when the change carried our event-context GUID.
    LevelChanged {
        device: DeviceId,
        own: bool,
    },
    DefaultChanged {
        flow: Flow,
    },
    /// A device was added, removed, enabled, disabled, plugged in or renamed.
    DevicesChanged,
    /// A session appeared, ended, or started or stopped using a device.
    SessionsChanged {
        device: DeviceId,
        flow: Flow,
    },
    SessionVolumeChanged {
        session: SessionId,
        own: bool,
    },
    /// Audio objects went stale, or the Windows Audio service stopped.
    AudioLost,
}

/// Things the host process learns from Windows outside the audio APIs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemEvent {
    Resumed,
    RemoteSession(bool),
}

/// Identifies one lock. Each has its own revert guard and rate limit.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "camelCase")]
pub enum LockKey {
    Mic(DeviceId),
    Master,
    Device(Flow),
    App(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LockMode {
    /// Back off when an app keeps fighting the lock.
    #[default]
    Normal,
    /// Keep putting the value back, at a capped rate.
    Aggressive,
}

/// Some drivers round levels, so one percentage point is not a change.
pub fn differs(a: f32, b: f32) -> bool {
    (a - b).abs() > 0.0101
}

pub fn percent(level: f32) -> u32 {
    (level.clamp(0.0, 1.0) * 100.0).round() as u32
}
