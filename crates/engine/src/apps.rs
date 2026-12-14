//! Per-app volume locks. The last phase.

use crate::command::Command;
use crate::engine::Engine;
use crate::settings::AppRule;
use crate::state::AppView;
use crate::types::*;

impl Engine {
    pub(crate) fn sessions_changed(&mut self) {}
    pub(crate) fn session_volume_changed(&mut self, _session: &str) {}
    pub(crate) fn tick_ducking(&mut self) {}
    pub(crate) fn check_app(&mut self, _app: &str, _quiet: bool) {}
    pub(crate) fn apply_apps(&mut self) {}
    pub(crate) fn rule_mut(&mut self, _app: &str) -> Option<&mut AppRule> {
        None
    }
    pub(crate) fn app_mode(&self, _app: &str) -> LockMode {
        LockMode::Normal
    }
    pub(crate) fn app_command(&mut self, _command: &Command) -> bool {
        false
    }
    pub(crate) fn app_views(&mut self) -> Vec<AppView> {
        Vec::new()
    }
}
