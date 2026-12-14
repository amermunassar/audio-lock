//! One end of a named pipe that only the signed-in user can open.
//!
//! Overlapped I/O, because Windows makes a plain pipe handle wait its turn:
//! a thread blocked reading would also block every write.

use std::ffi::c_void;
use std::io;

use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcessToken, WaitForMultipleObjects,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

const BUFFER: u32 = 64 * 1024;

struct Handle(HANDLE);

// SAFETY: kernel handles can be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub struct Pipe(Handle);

impl Pipe {
    /// `name` has no `\\.\pipe\` prefix.
    pub fn create(name: &str) -> windows::core::Result<Self> {
        let path = HSTRING::from(format!(r"\\.\pipe\{name}"));
        let rights = HSTRING::from(format!("D:P(A;;GA;;;{})", current_user_sid()?));
        unsafe {
            let mut descriptor = PSECURITY_DESCRIPTOR::default();
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &rights,
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )?;
            let security = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.0,
                bInheritHandle: false.into(),
            };
            let handle = CreateNamedPipeW(
                &path,
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                BUFFER,
                BUFFER,
                0,
                Some(&security),
            );
            let error = windows::core::Error::from_thread();
            LocalFree(Some(HLOCAL(descriptor.0)));
            if handle.is_invalid() {
                return Err(error);
            }
            Ok(Self(Handle(handle)))
        }
    }

    /// Waits for the window process to connect. Gives up after `timeout_ms`
    /// or when that process ends. Refuses any other process.
    pub fn accept(&self, process: HANDLE, pid: u32, timeout_ms: u32) -> io::Result<()> {
        let event = new_event()?;
        let mut io = overlapped(&event);
        unsafe {
            match ConnectNamedPipe(self.0 .0, Some(&mut io)) {
                Ok(()) => {}
                Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => {}
                Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                    let woke = WaitForMultipleObjects(&[event.0, process], false, timeout_ms);
                    if woke != WAIT_OBJECT_0 {
                        // `io` must stay alive until the cancelled call ends.
                        let _ = CancelIoEx(self.0 .0, Some(&io));
                        let mut n = 0;
                        let _ = GetOverlappedResult(self.0 .0, &io, &mut n, true);
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                }
                Err(e) => return Err(e.into()),
            }
            let mut client = 0;
            GetNamedPipeClientProcessId(self.0 .0, &mut client)?;
            if client != pid {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
        }
        Ok(())
    }

    /// Returns 0 when the other end is gone.
    pub fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        self.transfer(|io| unsafe { ReadFile(self.0 .0, Some(buffer), None, Some(io)) })
    }

    pub fn write_all(&self, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            let n =
                self.transfer(|io| unsafe { WriteFile(self.0 .0, Some(data), None, Some(io)) })?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            data = &data[n..];
        }
        Ok(())
    }

    /// Makes reads and writes waiting on other threads fail.
    pub fn cancel(&self) {
        let _ = unsafe { CancelIoEx(self.0 .0, None) };
    }

    /// Starts one read or write and waits for it, so the buffer and `io` stay
    /// valid for as long as Windows uses them.
    fn transfer(
        &self,
        start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>,
    ) -> io::Result<usize> {
        let event = new_event()?;
        let mut io = overlapped(&event);
        match start(&mut io) {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {}
            Err(e) => return Err(e.into()),
        }
        let mut n = 0;
        unsafe { GetOverlappedResult(self.0 .0, &io, &mut n, true)? };
        Ok(n as usize)
    }
}

fn new_event() -> windows::core::Result<Handle> {
    unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map(Handle)
}

fn overlapped(event: &Handle) -> OVERLAPPED {
    OVERLAPPED {
        hEvent: event.0,
        ..Default::default()
    }
}

fn current_user_sid() -> windows::core::Result<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let token = Handle(token);
        let mut needed = 0;
        // Fails by design: this call only asks for the size.
        let _ = GetTokenInformation(token.0, TokenUser, None, 0, &mut needed);
        // u64 storage keeps the struct inside correctly aligned.
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
        let at = buffer.as_mut_ptr().cast::<c_void>();
        GetTokenInformation(token.0, TokenUser, Some(at), needed, &mut needed)?;
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text)?;
        let sid = text.to_string();
        LocalFree(Some(HLOCAL(text.as_ptr().cast())));
        sid.map_err(Into::into)
    }
}
