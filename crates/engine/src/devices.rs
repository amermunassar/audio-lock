//! Default device priority lock. Filled in after the mic lock.

use crate::command::Command;
use crate::engine::Engine;
use crate::state::FlowView;
use crate::types::*;

#[derive(Default)]
pub struct FlowRuntime {}

impl FlowRuntime {
    pub(crate) fn deadline(&self) -> Option<u64> {
        None
    }
    pub(crate) fn cancel_settling(&mut self) {}
}

impl Engine {
    pub(crate) fn devices_changed(&mut self) {}
    pub(crate) fn tick_devices(&mut self) {}
    pub(crate) fn evaluate_flow(&mut self, _flow: Flow, _quiet: bool) {}
    pub(crate) fn lock_current_device(&mut self, _flow: Flow) {}
    pub(crate) fn device_command(&mut self, _command: &Command) -> bool {
        false
    }
    pub(crate) fn flow_view(&mut self, _flow: Flow) -> FlowView {
        FlowView::default()
    }
}
