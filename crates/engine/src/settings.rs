//! The settings file's contents. One versioned JSON document per user.

use serde::{Deserialize, Serialize};

use crate::guard::GuardConfig;
use crate::types::*;

pub const VERSION: u64 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub version: u64,
    pub output: DeviceLock,
    pub mic: MicSettings,
    pub apps: Vec<AppRule>,
    pub ignored_apps: Vec<String>,
    pub notifications: NotifyLevel,
    pub general: General,
    pub advanced: Advanced,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: VERSION,
            output: DeviceLock::default(),
            mic: MicSettings::default(),
            apps: Vec::new(),
            ignored_apps: Vec::new(),
            notifications: NotifyLevel::Every,
            general: General::default(),
            advanced: Advanced::default(),
        }
    }
}

/// A ranked device list and whether it is enforced.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DeviceLock {
    pub locked: bool,
    pub priority: Vec<DeviceEntry>,
    pub communications_follows_default: bool,
    /// Used only when `communications_follows_default` is off.
    pub communications_priority: Vec<DeviceEntry>,
}

impl Default for DeviceLock {
    fn default() -> Self {
        Self {
            locked: false,
            priority: Vec::new(),
            communications_follows_default: true,
            communications_priority: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceEntry {
    pub id: DeviceId,
    pub name: String,
    /// Mics only: the saved level, 0 to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<f32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lock_level: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MicSettings {
    #[serde(flatten)]
    pub device: DeviceLock,
    pub lock_mute: bool,
    /// The mute state `lock_mute` keeps.
    pub muted: bool,
    /// Lock whichever mic is the default. Off: lock only `fixed_device`.
    pub follow_default: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixed_device: Option<DeviceId>,
    pub level_per_device: bool,
    /// The one level for every mic when `level_per_device` is off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_level: Option<f32>,
    pub mode: LockMode,
}

impl Default for MicSettings {
    fn default() -> Self {
        Self {
            device: DeviceLock::default(),
            lock_mute: false,
            muted: false,
            follow_default: true,
            fixed_device: None,
            level_per_device: true,
            shared_level: None,
            mode: LockMode::Normal,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRule {
    #[serde(rename = "match")]
    pub matches: AppMatch,
    #[serde(default)]
    pub name: String,
    pub volume: f32,
    #[serde(default)]
    pub devices: DeviceScope,
    #[serde(default)]
    pub mode: LockMode,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppMatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exe_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exe_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_family: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub system_sounds: bool,
}

/// `"all"` or a list of endpoint IDs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DeviceScope {
    All(AllDevices),
    Only(Vec<DeviceId>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AllDevices {
    All,
}

impl Default for DeviceScope {
    fn default() -> Self {
        Self::All(AllDevices::All)
    }
}

impl DeviceScope {
    pub fn includes(&self, device: &str) -> bool {
        match self {
            Self::All(_) => true,
            Self::Only(ids) => ids.iter().any(|id| id == device),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotifyLevel {
    #[default]
    Every,
    Daily,
    Silent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct General {
    pub start_with_windows: bool,
    pub hide_icon_when_unlocked: bool,
    pub check_for_updates: bool,
}

impl Default for General {
    fn default() -> Self {
        Self {
            start_with_windows: true,
            hide_icon_when_unlocked: false,
            check_for_updates: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Advanced {
    pub revert_wait_ms: u64,
    pub device_settle_ms: u64,
    pub max_reverts: usize,
    pub revert_window_seconds: u64,
    pub back_off_seconds: u64,
    pub allow_ducking: bool,
    pub lock_master_volume: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub master_percent: Option<u32>,
    /// The output the master lock was set on. Another device may need a very
    /// different level, so the lock rests while that one is the default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub master_device: Option<DeviceId>,
}

impl Default for Advanced {
    fn default() -> Self {
        Self {
            revert_wait_ms: 150,
            device_settle_ms: 1_500,
            max_reverts: 5,
            revert_window_seconds: 10,
            back_off_seconds: 60,
            allow_ducking: true,
            lock_master_volume: false,
            master_percent: None,
            master_device: None,
        }
    }
}

impl Advanced {
    pub fn guard(&self, mode: LockMode) -> GuardConfig {
        GuardConfig {
            wait_ms: self.revert_wait_ms,
            max_reverts: self.max_reverts,
            window_ms: self.revert_window_seconds * 1_000,
            back_off_ms: self.back_off_seconds * 1_000,
            mode,
        }
    }
}

impl Settings {
    pub fn device_lock(&self, flow: Flow) -> &DeviceLock {
        match flow {
            Flow::Output => &self.output,
            Flow::Mic => &self.mic.device,
        }
    }

    pub fn device_lock_mut(&mut self, flow: Flow) -> &mut DeviceLock {
        match flow {
            Flow::Output => &mut self.output,
            Flow::Mic => &mut self.mic.device,
        }
    }

    /// Pulls hand-edited values back into ranges the engine is safe with.
    pub fn sanitize(&mut self) {
        let unit = |v: &mut f32| {
            *v = if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                1.0
            }
        };
        for flow in Flow::ALL {
            let lock = self.device_lock_mut(flow);
            for list in [&mut lock.priority, &mut lock.communications_priority] {
                let mut seen = std::collections::HashSet::new();
                list.retain(|e| !e.id.is_empty() && seen.insert(e.id.clone()));
                for entry in list {
                    entry.level.iter_mut().for_each(unit);
                }
            }
        }
        self.mic.shared_level.iter_mut().for_each(unit);
        self.apps
            .retain(|r| r.matches != AppMatch::default() && r.devices != DeviceScope::Only(vec![]));
        self.apps.iter_mut().for_each(|r| unit(&mut r.volume));
        let a = &mut self.advanced;
        a.revert_wait_ms = a.revert_wait_ms.clamp(50, 5_000);
        a.device_settle_ms = a.device_settle_ms.clamp(250, 10_000);
        a.max_reverts = a.max_reverts.clamp(1, 20);
        a.revert_window_seconds = a.revert_window_seconds.clamp(1, 120);
        a.back_off_seconds = a.back_off_seconds.clamp(5, 3_600);
        a.master_percent = a.master_percent.map(|p| p.min(100));
    }
}
