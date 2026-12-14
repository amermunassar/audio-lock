//! Who is behind an audio session: exe path, Store package and friendly name.

use audiolock_engine::{file_name, AppIdentity};
use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::Storage::Packaging::Appx::GetPackageFamilyName;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

struct Process(HANDLE);

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: the handle came from OpenProcess and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub fn identify(pid: u32) -> (AppIdentity, String) {
    let mut app = AppIdentity::default();
    // SAFETY: asks only for the right to read the process's name.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) };
    if let Ok(handle) = process {
        let process = Process(handle);
        app.exe_path = exe_path(&process);
        app.package_family = package_family(&process);
    }
    let name = app
        .exe_path
        .as_deref()
        .map(friendly_name)
        .unwrap_or_else(|| format!("App {pid}"));
    (app, name)
}

fn exe_path(process: &Process) -> Option<String> {
    let mut buffer = vec![0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: `len` is the buffer's real length; Windows updates it.
    unsafe {
        let out = PWSTR(buffer.as_mut_ptr());
        QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, out, &mut len).ok()?;
    }
    Some(String::from_utf16_lossy(&buffer[..len as usize]))
}

fn package_family(process: &Process) -> Option<String> {
    let mut buffer = [0u16; 128];
    let mut len = buffer.len() as u32;
    // SAFETY: as above. Fails for apps that aren't packaged.
    let result =
        unsafe { GetPackageFamilyName(process.0, &mut len, Some(PWSTR(buffer.as_mut_ptr()))) };
    if result != ERROR_SUCCESS {
        return None;
    }
    let text = String::from_utf16_lossy(&buffer[..len as usize]);
    Some(text.trim_end_matches('\0').into())
}

/// The exe's description, such as "Discord", or its file name without `.exe`.
fn friendly_name(path: &str) -> String {
    file_description(path)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            let file = file_name(path);
            let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
            stem.to_string()
        })
}

fn file_description(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: the version block outlives every pointer read out of it, and
    // each length comes from Windows.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()).ok()?;
        let query = |key: &str| -> Option<(*const u16, usize)> {
            let mut at = std::ptr::null_mut();
            let mut len = 0u32;
            let key = HSTRING::from(key);
            let found = VerQueryValueW(block.as_ptr().cast(), &key, &mut at, &mut len);
            (found.as_bool() && !at.is_null() && len > 0)
                .then_some((at as *const u16, len as usize))
        };
        let (codes, bytes) = query(r"\VarFileInfo\Translation")?;
        if bytes < 4 {
            return None;
        }
        let (language, code_page) = (*codes, *codes.add(1));
        let key = format!(r"\StringFileInfo\{language:04x}{code_page:04x}\FileDescription");
        let (text, len) = query(&key)?;
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        Some(text.trim_end_matches('\0').trim().to_string())
    }
}
