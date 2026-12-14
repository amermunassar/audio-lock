//! Microphone level lock. Filled in next.

use crate::command::Command;
use crate::engine::Engine;
use crate::state::MicLevelView;

impl Engine {
    pub(crate) fn level_changed(&mut self, _device: &str) {}
    pub(crate) fn mic_users_changed(&mut self, _device: &str) {}
    pub(crate) fn check_mic(&mut self, _device: &str, _quiet: bool) {}
    pub(crate) fn apply_mics(&mut self) {}
    pub(crate) fn check_master(&mut self, _quiet: bool) {}
    pub(crate) fn apply_master(&mut self) {}
    pub(crate) fn remember_master_level(&mut self) {}
    pub(crate) fn lock_current_mic_level(&mut self, _device: Option<&str>) {}
    pub(crate) fn mic_lock_on(&self) -> bool {
        false
    }
    pub(crate) fn mic_command(&mut self, _command: &Command) -> bool {
        false
    }
    pub(crate) fn mic_view(&mut self) -> Option<MicLevelView> {
        None
    }
}
