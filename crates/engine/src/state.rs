//! What the tray and the windows show. Serialized as JSON for the UI.

use serde::Serialize;

use crate::settings::{DeviceScope, Settings};
use crate::types::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Protecting,
    Paused,
    /// A lock is contested, or the device lock can't work.
    Attention,
    NothingLocked,
    NotResponding,
}

/// Enough for the tray icon. Cheap: makes no audio calls.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayState {
    pub status: Status,
    pub tooltip: String,
    pub hide_when_unlocked: bool,
    pub start_with_windows: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub tray: TrayState,
    /// The status line in the flyout's header.
    pub headline: String,
    /// Problems worth a line in the flyout.
    pub messages: Vec<String>,
    pub output: FlowView,
    pub mic: FlowView,
    pub mic_level: Option<MicLevelView>,
    pub apps: Vec<AppView>,
    /// Every app lock, for the settings window.
    pub rules: Vec<RuleView>,
    pub blocked_today: usize,
    /// The settings file is from a newer version, so changes aren't saved.
    pub read_only: bool,
    pub settings: Settings,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowView {
    pub locked: bool,
    pub current: Option<DeviceId>,
    pub devices: Vec<DeviceView>,
    /// The first choice, when it isn't connected.
    pub waiting_for: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    pub id: DeviceId,
    pub name: String,
    pub connected: bool,
    pub saved: bool,
    pub group: Option<String>,
    pub hands_free: bool,
    /// Several devices have this saved name; the user must pick one.
    pub ambiguous: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MicLevelView {
    pub device: DeviceId,
    pub level: f32,
    pub muted: bool,
    pub locked: bool,
    pub mode: LockMode,
    /// Set while an app is fighting the lock.
    pub warning: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppView {
    /// Pass this back in app commands.
    pub app: String,
    pub name: String,
    pub exe_path: Option<String>,
    pub volume: f32,
    pub locked: bool,
    pub running: bool,
    pub mode: LockMode,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleView {
    pub app: String,
    pub name: String,
    pub exe_path: Option<String>,
    pub volume: f32,
    pub devices: DeviceScope,
    pub mode: LockMode,
}
