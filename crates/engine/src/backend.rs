use std::sync::Arc;

use crate::types::*;

/// Where an audio backend posts its events. Must never block.
pub type EventSink = Arc<dyn Fn(AudioEvent) + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendError {
    /// An object went stale, or the Windows Audio service is down. The engine
    /// drops everything, waits and rebuilds.
    Lost(String),
    NotFound,
    /// Another app holds the device in exclusive mode.
    Busy,
    /// This backend was replaced after a call hung. Do nothing more.
    Superseded,
    Other(String),
}

impl std::fmt::Display for BackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Lost(why) => write!(f, "audio lost: {why}"),
            Self::NotFound => f.write_str("not found"),
            Self::Busy => f.write_str("device in exclusive use"),
            Self::Superseded => f.write_str("backend was replaced"),
            Self::Other(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for BackendError {}

pub type Result<T> = std::result::Result<T, BackendError>;

/// The audio system as the engine sees it. Called from the worker thread only.
pub trait AudioBackend {
    /// Drops every device and session object and unregisters callbacks.
    fn release(&mut self);
    /// Builds all objects from scratch and registers callbacks.
    fn rebuild(&mut self) -> Result<()>;

    /// Every endpoint Windows knows about, connected or not.
    fn devices(&self, flow: Flow) -> Result<Vec<DeviceInfo>>;
    fn default_device(&self, flow: Flow, role: Role) -> Result<Option<DeviceId>>;

    fn level(&self, device: &str) -> Result<LevelState>;
    /// Both setters tag the change so its event comes back with `own: true`.
    fn set_level(&mut self, device: &str, level: f32) -> Result<()>;
    fn set_mute(&mut self, device: &str, muted: bool) -> Result<()>;
    /// Current input peak, 0 to 1. Reads Windows' meter; never opens the mic.
    fn peak(&self, device: &str) -> Result<f32>;
    fn mic_users(&self, device: &str) -> Result<Vec<MicUser>>;

    /// App sessions on every connected output device.
    fn sessions(&self) -> Result<Vec<SessionInfo>>;
    fn set_session_volume(&mut self, session: &str, volume: f32) -> Result<()>;
}

/// Sets the default device. Separate from `AudioBackend` because Windows has no
/// documented way to do it, so it must be easy to replace or turn off.
pub trait DeviceSwitcher {
    fn set_default(&mut self, device: &str, role: Role) -> Result<()>;
}
