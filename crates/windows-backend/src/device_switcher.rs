//! Setting the default device.
//!
//! Windows has no documented API for this. `IPolicyConfig` is the interface
//! the Sound control panel uses; SoundSwitch, EarTrumpet and NirCmd have
//! relied on it since Windows 7. It is used here and nowhere else, so if an
//! update breaks it only the device lock stops.

// COM method names, as Windows spells them.
#![allow(non_snake_case)]

use std::ffi::c_void;

use audiolock_engine::backend::Result;
use audiolock_engine::{BackendError, DeviceSwitcher, Role};
use windows::core::{interface, IUnknown, IUnknown_Vtbl, GUID, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Media::Audio::{eCommunications, eConsole, eMultimedia, ERole};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

use crate::util::to_backend;

const POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Only `SetDefaultEndpoint` is called. The other methods hold its place in
/// the vtable, so their order and count matter and their arguments don't.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    unsafe fn GetMixFormat(&self, a: PCWSTR, b: *mut *mut c_void) -> HRESULT;
    unsafe fn GetDeviceFormat(&self, a: PCWSTR, b: i32, c: *mut *mut c_void) -> HRESULT;
    unsafe fn ResetDeviceFormat(&self, a: PCWSTR) -> HRESULT;
    unsafe fn SetDeviceFormat(&self, a: PCWSTR, b: *mut c_void, c: *mut c_void) -> HRESULT;
    unsafe fn GetProcessingPeriod(&self, a: PCWSTR, b: i32, c: *mut i64, d: *mut i64) -> HRESULT;
    unsafe fn SetProcessingPeriod(&self, a: PCWSTR, b: *mut i64) -> HRESULT;
    unsafe fn GetShareMode(&self, a: PCWSTR, b: *mut c_void) -> HRESULT;
    unsafe fn SetShareMode(&self, a: PCWSTR, b: *mut c_void) -> HRESULT;
    unsafe fn GetPropertyValue(&self, a: PCWSTR, b: *const c_void, c: *mut c_void) -> HRESULT;
    unsafe fn SetPropertyValue(&self, a: PCWSTR, b: *const c_void, c: *mut c_void) -> HRESULT;
    unsafe fn SetDefaultEndpoint(&self, device: PCWSTR, role: ERole) -> HRESULT;
    unsafe fn SetEndpointVisibility(&self, a: PCWSTR, b: i32) -> HRESULT;
}

/// Creates the COM object on first use, so an app that never locks a device
/// never touches the undocumented interface.
#[derive(Default)]
pub struct PolicyConfigSwitcher {
    policy: Option<IPolicyConfig>,
}

impl PolicyConfigSwitcher {
    fn policy(&mut self) -> Result<IPolicyConfig> {
        if let Some(policy) = &self.policy {
            return Ok(policy.clone());
        }
        // SAFETY: plain object creation on a thread that has joined COM.
        let made = unsafe { CoCreateInstance(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) };
        let policy: IPolicyConfig =
            made.map_err(|e| BackendError::Other(format!("IPolicyConfig: {e}")))?;
        self.policy = Some(policy.clone());
        Ok(policy)
    }
}

impl DeviceSwitcher for PolicyConfigSwitcher {
    fn set_default(&mut self, device: &str, role: Role) -> Result<()> {
        let role = match role {
            Role::Console => eConsole,
            Role::Multimedia => eMultimedia,
            Role::Communications => eCommunications,
        };
        let id = HSTRING::from(device);
        // SAFETY: `id` outlives the call, and the vtable above matches the
        // layout this interface has had since Windows 7.
        let result = unsafe { self.policy()?.SetDefaultEndpoint(PCWSTR(id.as_ptr()), role) };
        result.ok().map_err(to_backend)
    }
}
