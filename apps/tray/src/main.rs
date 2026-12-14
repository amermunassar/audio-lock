//! Audio Lock's tray process: the engine, the icon and the toasts. The
//! windows are a separate program, started only while one is open.

#![windows_subsystem = "windows"]

mod icon;
mod pipe;
mod protocol;
mod registry;
mod toast;
mod tray;
mod windows_process;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use audiolock_engine::activity::LogEntry;
use audiolock_engine::notify::Toast;
use audiolock_engine::state::{Snapshot, TrayState};
use audiolock_engine::store::{LoadStatus, SettingsStore};
use audiolock_engine::worker::{Host, Worker};
use audiolock_engine::{applog, Command, Now, SystemEvent};
use audiolock_windows::clock;
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_APP, QUNS_BUSY, QUNS_PRESENTATION_MODE,
    QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetSystemMetrics, GetWindowThreadProcessId, MessageBoxW,
    PostMessageW, MB_ICONERROR, SM_REMOTESESSION,
};

use protocol::{Page, ToUi};
use toast::Toasts;
use tray::{Action, Poster};
use windows_process::Windows;

fn main() {
    if let Err(message) = start() {
        note(&message);
        let text = HSTRING::from(message);
        unsafe { MessageBoxW(None, &text, w!("Audio Lock"), MB_ICONERROR) };
    }
}

fn note(text: &str) {
    applog::write(clock::now().wall, text);
}

fn start() -> Result<(), String> {
    // Kept until the process ends, so a second copy can see the first.
    let only = unsafe { CreateMutexW(None, false, w!(r"Local\AudioLock")) };
    let _only = only.map_err(|e| e.to_string())?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        show_first_copy();
        return Ok(());
    }
    let settings_dir = known_folder("APPDATA")?;
    let log_dir = known_folder("LOCALAPPDATA")?;
    applog::init(&log_dir);
    note(&format!("started, version {}", env!("CARGO_PKG_VERSION")));

    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if let Err(e) = Toasts::register() {
        note(&format!("toasts may not show: {e}"));
    }

    let mut store = SettingsStore::new(&settings_dir);
    let (settings, status) = store
        .load()
        .map_err(|e| format!("Can't read settings: {e}"))?;
    let first_run = matches!(status, LoadStatus::FirstRun | LoadStatus::Broken);

    let first_page = match status {
        LoadStatus::Broken => Page::FirstRunAfterError,
        _ => Page::FirstRun,
    };

    let app = Arc::new(App {
        first_page,
        worker: OnceLock::new(),
        windows: OnceLock::new(),
        poster: OnceLock::new(),
        toasts: OnceLock::new(),
        set_up: AtomicBool::new(!first_run),
        start_with_windows: Mutex::new(None),
    });
    let windows = {
        let app = app.clone();
        Windows::new(move |command| app.before_command(command))
    };
    let _ = app.windows.set(windows.clone());
    let clicked = app.clone();
    let _ = app.toasts.set(Toasts::new(move |command| {
        if let Some(worker) = clicked.worker.get() {
            worker.command(command);
        }
    }));

    let on_action = app.clone();
    let poster = tray::create(move |action| on_action.act(action)).map_err(|e| e.to_string())?;
    let _ = app.poster.set(poster);

    let host: Arc<dyn Host> = app.clone();
    let factory = audiolock_windows::factory();
    let worker = Worker::spawn(factory, host, settings, store, log_dir);
    worker.system(SystemEvent::RemoteSession(is_remote()));
    windows.attach(worker.clone());
    let _ = app.worker.set(worker);

    if first_run {
        app.show(first_page);
    }
    tray::run_messages();
    note("stopped");
    Ok(())
}

/// Opens the running copy's flyout instead of starting again.
fn show_first_copy() {
    unsafe {
        let Ok(window) = FindWindowW(tray::CLASS, None) else {
            return;
        };
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        let message = tray::WM_SHOW_FLYOUT;
        let _ = PostMessageW(Some(window), message, WPARAM(0), LPARAM(0));
    }
}

fn known_folder(variable: &str) -> Result<PathBuf, String> {
    let base = std::env::var_os(variable).ok_or_else(|| format!("%{variable}% isn't set"))?;
    Ok(PathBuf::from(base).join("AudioLock"))
}

fn is_remote() -> bool {
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}

/// Ties the parts together. The cells are filled once, during `start`.
struct App {
    first_page: Page,
    worker: OnceLock<Worker>,
    windows: OnceLock<Arc<Windows>>,
    poster: OnceLock<Poster>,
    toasts: OnceLock<Toasts>,
    /// False until the first-run choice is made. Nothing is written to the
    /// startup list before that.
    set_up: AtomicBool,
    start_with_windows: Mutex<Option<bool>>,
}

impl App {
    fn act(&self, action: Action) {
        let Some(worker) = self.worker.get() else {
            return;
        };
        match action {
            Action::OpenFlyout if !self.set_up.load(Ordering::SeqCst) => self.show(self.first_page),
            Action::OpenFlyout => self.show(Page::Flyout),
            Action::OpenActivity => self.show(Page::Activity),
            Action::OpenSettings => self.show(Page::Settings),
            Action::Pause(minutes) => worker.command(Command::Pause { minutes }),
            Action::Resume => worker.command(Command::Resume),
            Action::Woke => worker.system(SystemEvent::Resumed),
            Action::SessionChanged => worker.system(SystemEvent::RemoteSession(is_remote())),
            Action::EndSession => worker.stop(),
            Action::Quit => {
                if let Some(windows) = self.windows.get() {
                    windows.close();
                }
                worker.stop();
                tray::quit();
            }
        }
    }

    fn show(&self, page: Page) {
        let Some(windows) = self.windows.get() else {
            return;
        };
        if let Err(why) = windows.show(page, tray::anchor()) {
            note(&format!("can't open a window: {why}"));
            let text = HSTRING::from(format!("Audio Lock is running, but: {why}"));
            unsafe { MessageBoxW(None, &text, w!("Audio Lock"), MB_ICONERROR) };
        }
    }

    fn before_command(&self, command: &Command) {
        if matches!(
            command,
            Command::FirstRun { .. } | Command::ImportSettings { .. }
        ) {
            self.set_up.store(true, Ordering::SeqCst);
            let wanted = *self.startup();
            if let Some(on) = wanted {
                write_startup(on);
            }
        }
    }

    fn startup(&self) -> std::sync::MutexGuard<'_, Option<bool>> {
        self.start_with_windows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }
}

fn write_startup(on: bool) {
    if let Err(e) = registry::set_start_with_windows(on) {
        note(&format!("start with Windows: {e}"));
    }
}

impl Host for App {
    fn now(&self) -> Now {
        clock::now()
    }

    fn tray(&self, state: &TrayState) {
        let on = state.start_with_windows;
        let changed = self.startup().replace(on) != Some(on);
        if changed && self.set_up.load(Ordering::SeqCst) {
            write_startup(on);
        }
        if let Some(poster) = self.poster.get() {
            poster.state(state.clone());
        }
    }

    fn snapshot(&self, snapshot: &Snapshot) {
        if let Some(windows) = self.windows.get() {
            windows.send(&ToUi::Snapshot { data: snapshot });
        }
    }

    fn meter(&self, peak: f32) {
        if let Some(windows) = self.windows.get() {
            windows.send(&ToUi::Meter { peak });
        }
    }

    fn toast(&self, toast: &Toast) {
        if let Some(Err(e)) = self.toasts.get().map(|t| t.show(toast)) {
            note(&format!("toast: {e}"));
        }
    }

    fn blocked(&self, summary: &str) {
        if let Some(poster) = self.poster.get() {
            poster.pulse(summary);
        }
    }

    fn activity(&self, entries: &[LogEntry]) {
        if let Some(windows) = self.windows.get() {
            windows.send(&ToUi::Activity { entries });
        }
    }

    /// True while a full-screen app is in front. Windows itself keeps toasts
    /// quiet in Do Not Disturb and puts them in the notification center.
    fn is_quiet(&self) -> bool {
        let state = unsafe { SHQueryUserNotificationState() };
        [
            QUNS_BUSY,
            QUNS_RUNNING_D3D_FULL_SCREEN,
            QUNS_PRESENTATION_MODE,
            QUNS_APP,
        ]
        .iter()
        .any(|quiet| state.as_ref() == Ok(quiet))
    }

    fn diag(&self, line: &str) {
        note(line);
    }
}
