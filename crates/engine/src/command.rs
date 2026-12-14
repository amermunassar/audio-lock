//! Everything the user can ask for, from the flyout, a toast, the tray menu or
//! the console. Serialized as JSON on the named pipe and in toast buttons.

use serde::{Deserialize, Serialize};

use crate::settings::{Advanced, AppMatch, DeviceScope, General, NotifyLevel};
use crate::types::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Command {
    /// Moves the mic level. Updates its lock too, so it is never fought.
    SetMicLevel {
        device: Option<DeviceId>,
        level: f32,
    },
    SetMicLock {
        device: Option<DeviceId>,
        on: bool,
    },
    SetMicMode {
        mode: LockMode,
    },
    /// "Keep 43% instead".
    KeepMicLevel {
        device: DeviceId,
        level: f32,
    },
    KeepMute {
        muted: bool,
    },
    /// "Pause mic lock for 1 hour".
    PauseMicLock {
        minutes: u64,
    },
    SetMicOptions {
        lock_mute: Option<bool>,
        follow_default: Option<bool>,
        level_per_device: Option<bool>,
    },

    /// Makes a device the default and puts it first in the list.
    SelectDevice {
        flow: Flow,
        id: DeviceId,
    },
    SetDeviceLock {
        flow: Flow,
        on: bool,
    },
    /// Replaces a priority list. IDs may be any device Windows knows about.
    SetPriority {
        flow: Flow,
        #[serde(default)]
        communications: bool,
        ids: Vec<DeviceId>,
    },
    SetCommunicationsFollows {
        flow: Flow,
        on: bool,
    },
    /// "Use Speakers for now".
    UseForNow {
        flow: Flow,
        id: DeviceId,
    },

    SetAppVolume {
        app: String,
        volume: f32,
    },
    SetAppLock {
        app: String,
        on: bool,
    },
    SetAppMode {
        app: String,
        mode: LockMode,
    },
    SetAppDevices {
        app: String,
        devices: DeviceScope,
    },
    KeepAppVolume {
        app: String,
        volume: f32,
    },
    AddAppRule {
        matches: AppMatch,
        name: String,
        volume: f32,
    },
    SetIgnoredApps {
        apps: Vec<String>,
    },

    KeepMaster {
        percent: u32,
    },
    /// Switches the lock to aggressive mode.
    KeepFighting {
        lock: LockKey,
    },

    /// `None` pauses until restart.
    Pause {
        minutes: Option<u64>,
    },
    Resume,
    /// Saves the current setup for the parts that are true.
    FirstRun {
        output: bool,
        mic: bool,
        mic_level: bool,
    },
    SetGeneral {
        general: General,
    },
    SetNotifications {
        level: NotifyLevel,
    },
    SetAdvanced {
        advanced: Advanced,
    },
    ImportSettings {
        json: String,
    },
    Reset,
}
