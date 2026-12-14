//! The tray icon, its menu, and the hidden window that receives Windows'
//! messages about clicks, power, sessions and theme.

use std::cell::RefCell;
use std::sync::Mutex;

use audiolock_engine::state::{Status, TrayState};
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::RegisterSuspendResumeNotification;
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconGetRect, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW,
    NOTIFYICONIDENTIFIER, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::icon::{draw, Look};
use crate::protocol::Anchor;
use crate::registry::light_taskbar;

pub const CLASS: PCWSTR = w!("AudioLockTray");
/// Posted by a second copy of the app, and by our own threads.
pub const WM_SHOW_FLYOUT: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const WM_STATE: u32 = WM_APP + 3;
const WM_PULSE: u32 = WM_APP + 4;
const WM_SESSION_CHANGE: u32 = 0x02B1;
const NIN_KEYSELECT: u32 = NIN_SELECT + 1;
const ICON_ID: u32 = 1;
const PULSE_TIMER: usize = 1;
const PULSE_MS: u32 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    OpenFlyout,
    OpenActivity,
    OpenSettings,
    Pause(Option<u64>),
    Resume,
    Woke,
    SessionChanged,
    EndSession,
    Quit,
}

/// Written by the worker thread, read by the window's thread.
static NEXT: Mutex<(Option<TrayState>, Option<String>)> = Mutex::new((None, None));

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

struct Tray {
    window: HWND,
    icon: HICON,
    state: TrayState,
    /// The last correction, while the icon pulses.
    pulse: Option<String>,
    shown: bool,
    taskbar_created: u32,
    act: Box<dyn Fn(Action)>,
}

/// The window's handle, for use from other threads.
#[derive(Clone, Copy)]
pub struct Poster(isize);

impl Poster {
    fn post(self, message: u32) {
        let window = HWND(self.0 as *mut _);
        let _ = unsafe { PostMessageW(Some(window), message, WPARAM(0), LPARAM(0)) };
    }

    pub fn state(self, state: TrayState) {
        NEXT.lock().unwrap_or_else(|e| e.into_inner()).0 = Some(state);
        self.post(WM_STATE);
    }

    pub fn pulse(self, summary: &str) {
        NEXT.lock().unwrap_or_else(|e| e.into_inner()).1 = Some(summary.into());
        self.post(WM_PULSE);
    }
}

/// Creates the hidden window and the icon. Call from the main thread.
pub fn create(act: impl Fn(Action) + 'static) -> Result<Poster> {
    unsafe {
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        // A normal hidden window: message-only windows get no broadcasts.
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            w!("Audio Lock"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )?;
        // Both are extras: without them only sleep or Remote Desktop handling
        // is lost, so a failure is not fatal.
        let _ = RegisterSuspendResumeNotification(HANDLE(window.0), DEVICE_NOTIFY_WINDOW_HANDLE);
        let _ = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION);
        let mut tray = Tray {
            window,
            icon: HICON::default(),
            state: TrayState {
                status: Status::Protecting,
                tooltip: "Audio Lock".into(),
                hide_when_unlocked: false,
                start_with_windows: false,
            },
            pulse: None,
            shown: false,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            act: Box::new(act),
        };
        tray.refresh();
        TRAY.set(Some(tray));
        Ok(Poster(window.0 as isize))
    }
}

pub fn run_messages() {
    let mut message = MSG::default();
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

/// Removes the icon and ends `run_messages`.
pub fn quit() {
    TRAY.with_borrow_mut(|tray| {
        if let Some(tray) = tray {
            tray.remove();
        }
    });
    unsafe { PostQuitMessage(0) };
}

/// Where the icon is, so the flyout can open above it. Falls back to the
/// corner of the main screen when the icon is hidden.
pub fn anchor() -> Anchor {
    let rect = TRAY.with_borrow(|tray| {
        let tray = tray.as_ref()?;
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: tray.window,
            uID: ICON_ID,
            ..Default::default()
        };
        unsafe { Shell_NotifyIconGetRect(&id) }.ok()
    });
    match rect {
        Some(r) => Anchor {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        },
        None => unsafe {
            let (x, y) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            Anchor {
                left: x,
                top: y,
                right: x,
                bottom: y,
            }
        },
    }
}

impl Tray {
    /// Makes the icon match the state.
    fn refresh(&mut self) {
        let hide = self.state.hide_when_unlocked && self.state.status == Status::NothingLocked;
        if hide {
            self.remove();
            return;
        }
        let look = Look {
            status: self.state.status,
            pulse: self.pulse.is_some(),
            light_taskbar: light_taskbar(),
        };
        let Ok(icon) = make_icon(icon_size(), look) else {
            return;
        };
        let old = std::mem::replace(&mut self.icon, icon);
        let mut data = self.data();
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = WM_TRAY;
        data.hIcon = icon;
        let tip = self.pulse.as_ref().unwrap_or(&self.state.tooltip);
        copy_text(&mut data.szTip, tip);
        unsafe {
            if !self.shown || !Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() {
                self.shown = Shell_NotifyIconW(NIM_ADD, &data).as_bool();
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
            }
            if !old.is_invalid() {
                let _ = DestroyIcon(old);
            }
        }
    }

    fn remove(&mut self) {
        if std::mem::take(&mut self.shown) {
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: ICON_ID,
            ..Default::default()
        }
    }
}

fn copy_text(to: &mut [u16], text: &str) {
    let room = to.len() - 1;
    let units: Vec<u16> = text.encode_utf16().take(room).collect();
    to[..units.len()].copy_from_slice(&units);
    to[units.len()] = 0;
}

/// The small-icon size on the screen that holds the taskbar.
fn icon_size() -> u32 {
    unsafe {
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), None).unwrap_or_default();
        let dpi = match GetDpiForWindow(taskbar) {
            0 => 96,
            dpi => dpi,
        };
        GetSystemMetricsForDpi(SM_CXSMICON, dpi).max(16) as u32
    }
}

fn make_icon(size: u32, look: Look) -> Result<HICON> {
    let pixels = draw(size, look);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            // Negative: rows run top to bottom, as `draw` makes them.
            biHeight: -(size as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        // SAFETY: the DIB section is exactly size * size * 4 bytes.
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast(), pixels.len());
        // All zero: the color bitmap's alpha decides what shows. Rows of a
        // 1-bit bitmap are padded to 16 bits.
        let empty = vec![0u8; (size.div_ceil(16) * 2 * size) as usize];
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, Some(empty.as_ptr().cast()));
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: true.into(),
            hbmMask: mask,
            hbmColor: color,
            ..Default::default()
        });
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

const ITEMS: [(Action, &str); 7] = [
    (Action::Pause(Some(5)), "Pause for 5 minutes"),
    (Action::Pause(Some(60)), "Pause for 1 hour"),
    (Action::Pause(None), "Pause until restart"),
    (Action::Resume, "Resume now"),
    (Action::OpenActivity, "Activity log"),
    (Action::OpenSettings, "Settings"),
    (Action::Quit, "Quit"),
];

fn show_menu(window: HWND, at: POINT, paused: bool) -> Option<Action> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (i, (action, label)) in ITEMS.iter().enumerate() {
            if *action == Action::Resume && !paused {
                continue;
            }
            if matches!(action, Action::OpenActivity | Action::Quit) {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            }
            let _ = AppendMenuW(menu, MF_STRING, i + 1, &HSTRING::from(*label));
        }
        // Without this the menu doesn't close when the user clicks elsewhere.
        let _ = SetForegroundWindow(window);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let picked = TrackPopupMenu(menu, flags, at.x, at.y, None, window, None);
        let _ = DestroyMenu(menu);
        let index = (picked.0 as usize).checked_sub(1)?;
        ITEMS.get(index).map(|(action, _)| *action)
    }
}

/// Runs an action with the tray not borrowed, because actions call back in.
fn act(action: Action) {
    let callback = TRAY.with_borrow_mut(|tray| {
        let tray = tray.as_mut()?;
        Some(std::mem::replace(&mut tray.act, Box::new(|_| {})))
    });
    let Some(callback) = callback else { return };
    callback(action);
    TRAY.with_borrow_mut(|tray| {
        if let Some(tray) = tray {
            tray.act = callback;
        }
    });
}

fn with_tray(f: impl FnOnce(&mut Tray)) {
    // Borrowed only if Windows calls back while we are already refreshing.
    TRAY.with(|cell| {
        if let Ok(mut tray) = cell.try_borrow_mut() {
            if let Some(tray) = tray.as_mut() {
                f(tray);
            }
        }
    });
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        on_message(window, message, wparam, lparam)
    }));
    match handled {
        Ok(Some(result)) => result,
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

fn on_message(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    match message {
        WM_SHOW_FLYOUT => act(Action::OpenFlyout),
        WM_TRAY => match (lparam.0 & 0xFFFF) as u32 {
            NIN_SELECT | NIN_KEYSELECT => act(Action::OpenFlyout),
            WM_CONTEXTMENU => {
                let at = POINT {
                    x: i32::from(wparam.0 as i16),
                    y: i32::from((wparam.0 >> 16) as i16),
                };
                let mut paused = false;
                with_tray(|t| paused = t.state.status == Status::Paused);
                if let Some(action) = show_menu(window, at, paused) {
                    act(action);
                }
            }
            _ => {}
        },
        WM_STATE => {
            let next = NEXT.lock().unwrap_or_else(|e| e.into_inner()).0.take();
            if let Some(state) = next {
                with_tray(|t| {
                    t.state = state;
                    t.refresh();
                });
            }
        }
        WM_PULSE => {
            let next = NEXT.lock().unwrap_or_else(|e| e.into_inner()).1.take();
            if next.is_some() {
                with_tray(|t| {
                    t.pulse = next;
                    t.refresh();
                });
                unsafe { SetTimer(Some(window), PULSE_TIMER, PULSE_MS, None) };
            }
        }
        WM_TIMER if wparam.0 == PULSE_TIMER => {
            let _ = unsafe { KillTimer(Some(window), PULSE_TIMER) };
            with_tray(|t| {
                t.pulse = None;
                t.refresh();
            });
        }
        WM_POWERBROADCAST if wparam.0 as u32 == PBT_APMRESUMEAUTOMATIC => {
            act(Action::Woke);
            return Some(LRESULT(1));
        }
        WM_SESSION_CHANGE => act(Action::SessionChanged),
        // Windows is closing the session: write files now.
        WM_ENDSESSION if wparam.0 != 0 => act(Action::EndSession),
        // Theme or display scale may have changed.
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
            with_tray(Tray::refresh);
            return None;
        }
        _ => {
            // Explorer restarted and lost every icon.
            let mut restarted = false;
            with_tray(|t| {
                restarted = message == t.taskbar_created;
                if restarted {
                    t.shown = false;
                    t.refresh();
                }
            });
            if !restarted {
                return None;
            }
        }
    }
    Some(LRESULT(0))
}
