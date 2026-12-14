//! Starts the WPF windows when they are needed and talks to them over a pipe.
//! While no window is open there is no process, no pipe and no thread.

use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Process};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use audiolock_engine::worker::Worker;
use audiolock_engine::{applog, Command};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
use windows_core::GUID;

use crate::pipe::Pipe;
use crate::protocol::{Anchor, FromUi, Page, ToUi};

const EXE: &str = "AudioLock.UI.exe";
const START_LIMIT_MS: u32 = 20_000;
/// A message this long is not from our window.
const MAX_LINE: usize = 1024 * 1024;

pub struct Windows {
    worker: OnceLock<Worker>,
    open: Mutex<Option<Session>>,
    /// Called for every command, before the engine gets it.
    on_command: Box<dyn Fn(&Command) + Send + Sync>,
}

struct Session {
    pid: u32,
    to_ui: SyncSender<String>,
    pipe: Arc<Pipe>,
}

fn note(text: &str) {
    applog::write(audiolock_windows::clock::now().wall, text);
}

impl Windows {
    pub fn new(on_command: impl Fn(&Command) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            worker: OnceLock::new(),
            open: Mutex::new(None),
            on_command: Box::new(on_command),
        })
    }

    pub fn attach(&self, worker: Worker) {
        let _ = self.worker.set(worker);
    }

    fn session(&self) -> MutexGuard<'_, Option<Session>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Shows a page, starting the window process if it isn't running.
    pub fn show(self: &Arc<Self>, page: Page, anchor: Anchor) -> Result<(), String> {
        let mut open = self.session();
        if let Some(session) = &*open {
            // Lets the window come to the front: we have the user's click.
            let _ = unsafe { AllowSetForegroundWindow(session.pid) };
            let message = ToUi::Show { page, anchor }.line();
            if session.to_ui.try_send(message).is_ok() {
                return Ok(());
            }
        }
        *open = Some(self.start(page, anchor)?);
        Ok(())
    }

    fn start(self: &Arc<Self>, page: Page, anchor: Anchor) -> Result<Session, String> {
        let id = GUID::new().map_err(|e| e.to_string())?;
        let name = format!("AudioLock-{id:?}");
        let pipe = Arc::new(Pipe::create(&name).map_err(|e| format!("pipe: {e}"))?);
        let exe = find_exe().ok_or_else(|| format!("{EXE} is missing. Reinstall Audio Lock."))?;
        let child = Process::new(&exe)
            .args(["--pipe", &name, "--page", page.name()])
            .spawn()
            .map_err(|e| format!("{}: {e}", exe.display()))?;
        let pid = child.id();
        let _ = unsafe { AllowSetForegroundWindow(pid) };

        let (to_ui, from_us) = sync_channel::<String>(256);
        let _ = to_ui.try_send(ToUi::Show { page, anchor }.line());
        let this = self.clone();
        let reader = pipe.clone();
        let writer = pipe.clone();
        let spawned = std::thread::Builder::new()
            .name("windows".into())
            .spawn(move || {
                this.serve(child, &reader, move || {
                    for line in from_us {
                        if writer.write_all(line.as_bytes()).is_err() {
                            break;
                        }
                    }
                });
            });
        spawned.map_err(|e| e.to_string())?;
        Ok(Session { pid, to_ui, pipe })
    }

    /// Runs for as long as the window process does.
    fn serve(&self, mut child: Child, pipe: &Pipe, write: impl FnOnce() + Send + 'static) {
        let pid = child.id();
        let process = HANDLE(child.as_raw_handle());
        match pipe.accept(process, pid, START_LIMIT_MS) {
            Ok(()) => {
                std::thread::spawn(write);
                if let Some(worker) = self.worker.get() {
                    worker.set_watching(true);
                }
                self.read(pipe);
            }
            Err(e) => {
                note(&format!("the window didn't connect: {e}"));
                // It is ours, and without the pipe it can't do anything.
                let _ = child.kill();
            }
        }
        {
            let mut open = self.session();
            // A newer session may have replaced this one already.
            if open.as_ref().is_some_and(|s| s.pid == pid) {
                *open = None;
                if let Some(worker) = self.worker.get() {
                    worker.set_watching(false);
                    worker.set_meter(false);
                }
            }
        }
        pipe.cancel();
        let _ = child.wait();
    }

    fn read(&self, pipe: &Pipe) {
        let mut pending = Vec::new();
        let mut buffer = vec![0; 16 * 1024];
        loop {
            let n = match pipe.read(&mut buffer) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            pending.extend_from_slice(&buffer[..n]);
            while let Some(end) = pending.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = pending.drain(..=end).collect();
                match serde_json::from_slice(&line) {
                    Ok(message) => self.handle(message),
                    Err(e) => note(&format!("unreadable message from the window: {e}")),
                }
            }
            if pending.len() > MAX_LINE {
                note("oversized message from the window");
                return;
            }
        }
    }

    fn handle(&self, message: FromUi) {
        let Some(worker) = self.worker.get() else {
            return;
        };
        match message {
            FromUi::Command { command } => {
                (self.on_command)(&command);
                worker.command(command);
            }
            FromUi::Meter { on } => worker.set_meter(on),
            FromUi::Activity => worker.send_activity(),
            FromUi::ClearActivity => worker.clear_activity(),
        }
    }

    /// Never waits: this is called on the audio worker thread.
    pub fn send(&self, message: &ToUi) {
        let mut open = self.session();
        let Some(session) = &*open else { return };
        match session.to_ui.try_send(message.line()) {
            // A lost meter reading doesn't matter; the next one is 33 ms away.
            Err(TrySendError::Full(_)) if matches!(message, ToUi::Meter { .. }) => {}
            Err(TrySendError::Full(_)) => {
                note("the window stopped reading; closing its pipe");
                session.pipe.cancel();
                *open = None;
            }
            Ok(()) | Err(TrySendError::Disconnected(_)) => {}
        }
    }

    /// Closes the pipe. The window process sees that and exits.
    pub fn close(&self) {
        if let Some(session) = self.session().take() {
            session.pipe.cancel();
        }
    }
}

fn find_exe() -> Option<PathBuf> {
    let own = std::env::current_exe().ok()?;
    let beside = |dir: &Path| Some(dir.join(EXE)).filter(|p| p.is_file());
    let dir = own.parent()?;
    let installed = beside(&dir.join("ui")).or_else(|| beside(dir));
    if installed.is_some() || !cfg!(debug_assertions) {
        return installed;
    }
    // Development: target\debug\AudioLock.exe next to ui\AudioLock.UI\bin.
    let root = dir.parent()?.parent()?;
    beside(&root.join(r"ui\AudioLock.UI\bin\Debug\net9.0-windows"))
}
