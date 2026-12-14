//! The three per-user registry values the app uses. None needs admin rights.

use windows::core::{Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_DWORD,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Audio Lock";
const THEME_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

pub fn set_string(key: &str, name: &str, value: &str) -> Result<()> {
    let data: Vec<u16> = value.encode_utf16().chain([0]).collect();
    // SAFETY: `data` is NUL-terminated and its size is given in bytes.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from(name),
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * 2) as u32,
        )
        .ok()
    }
}

/// Adds or removes the "start with Windows" entry.
pub fn set_start_with_windows(on: bool) -> Result<()> {
    if on {
        let exe = std::env::current_exe().map_err(windows::core::Error::from)?;
        let command = format!("\"{}\" --startup", exe.display());
        return set_string(RUN_KEY, RUN_VALUE, &command);
    }
    let removed = unsafe {
        RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY),
            &HSTRING::from(RUN_VALUE),
        )
    };
    if removed == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    removed.ok()
}

pub fn light_taskbar() -> bool {
    let key = HSTRING::from(THEME_KEY);
    let name = HSTRING::from("SystemUsesLightTheme");
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: asks only for a DWORD, into a DWORD.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    result.is_ok() && value != 0
}
