use audiolock_engine::BackendError;
use windows::core::{Error, HRESULT, PWSTR};
use windows::Win32::System::Com::CoTaskMemFree;

const fn hr(code: u32) -> HRESULT {
    HRESULT(code as i32)
}

pub const DEVICE_INVALIDATED: HRESULT = hr(0x8889_0004);
const SERVICE_NOT_RUNNING: HRESULT = hr(0x8889_0010);
const RESOURCES_INVALIDATED: HRESULT = hr(0x8889_0026);
const DEVICE_IN_USE: HRESULT = hr(0x8889_000A);
const EXCLUSIVE_NOT_ALLOWED: HRESULT = hr(0x8889_000E);
const RPC_DISCONNECTED: HRESULT = hr(0x8001_0108);
const RPC_SERVER_UNAVAILABLE: HRESULT = hr(0x8007_06BA);
const RPC_CALL_FAILED: HRESULT = hr(0x8007_06BE);
const RPC_NO_ENDPOINTS: HRESULT = hr(0x8007_06D9);
const SERVICE_NOT_ACTIVE: HRESULT = hr(0x8007_0426);
const ELEMENT_NOT_FOUND: HRESULT = hr(0x8007_0490);
const FILE_NOT_FOUND: HRESULT = hr(0x8007_0002);

pub fn to_backend(e: Error) -> BackendError {
    match e.code() {
        DEVICE_INVALIDATED
        | SERVICE_NOT_RUNNING
        | RESOURCES_INVALIDATED
        | RPC_DISCONNECTED
        | RPC_SERVER_UNAVAILABLE
        | RPC_CALL_FAILED
        | RPC_NO_ENDPOINTS
        | SERVICE_NOT_ACTIVE => BackendError::Lost(describe(&e)),
        ELEMENT_NOT_FOUND | FILE_NOT_FOUND => BackendError::NotFound,
        DEVICE_IN_USE | EXCLUSIVE_NOT_ALLOWED => BackendError::Busy,
        _ => BackendError::Other(describe(&e)),
    }
}

fn describe(e: &Error) -> String {
    format!("{} (0x{:08X})", e.message(), e.code().0)
}

/// Copies and frees a string COM allocated for us.
pub fn take_string(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the callers pass pointers from COM calls that return a
    // NUL-terminated string owned by the caller.
    unsafe {
        let text = p.to_string().ok();
        CoTaskMemFree(Some(p.as_ptr().cast()));
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_what_the_engine_should_do() {
        let map = |code| to_backend(Error::from_hresult(code));
        assert!(matches!(map(DEVICE_INVALIDATED), BackendError::Lost(_)));
        assert!(matches!(map(RPC_SERVER_UNAVAILABLE), BackendError::Lost(_)));
        assert_eq!(map(ELEMENT_NOT_FOUND), BackendError::NotFound);
        assert_eq!(map(DEVICE_IN_USE), BackendError::Busy);
        assert!(matches!(map(hr(0x8000_4005)), BackendError::Other(_)));
    }
}
