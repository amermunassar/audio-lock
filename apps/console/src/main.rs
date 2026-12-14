//! Console prototype. Reads audio settings by default; changes them only with
//! `--allow-changes`, and puts the originals back when it exits.

mod args;

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use args::{Args, Mode};
use audiolock_engine::activity::LogEntry;
use audiolock_engine::backend::Result;
use audiolock_engine::notify::Toast;
use audiolock_engine::state::{Snapshot, TrayState};
use audiolock_engine::store::SettingsStore;
use audiolock_engine::worker::{Host, Worker};
use audiolock_engine::*;
use audiolock_windows::{clock, PolicyConfigSwitcher, WindowsAudio};
use windows::core::BOOL;
use windows::Win32::System::Console::SetConsoleCtrlHandler;

fn main() -> ExitCode {
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let result = match args.mode {
        Mode::Help => {
            println!("{}", args::HELP);
            Ok(())
        }
        Mode::Status => status(),
        Mode::Watch => run(None),
        Mode::Lock => run(Some(&args)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// An audio layer for this thread that ignores events.
fn open_audio() -> Result<WindowsAudio> {
    audiolock_windows::init_com()?;
    let mut audio = WindowsAudio::new(Arc::new(|_| {}));
    audio.rebuild()?;
    Ok(audio)
}

fn status() -> Result<()> {
    let audio = open_audio()?;
    for (flow, title) in [(Flow::Output, "Output"), (Flow::Mic, "Microphone")] {
        println!("{title}");
        let default = audio.default_device(flow, Role::Console)?;
        let calls = audio.default_device(flow, Role::Communications)?;
        for d in audio.devices(flow)? {
            let mark = if Some(&d.id) == default.as_ref() {
                "*"
            } else {
                " "
            };
            let mut notes = vec![format!("{:?}", d.state)];
            if d.connected() {
                let state = audio.level(&d.id)?;
                notes.push(format!("{}%", percent(state.level)));
                if state.muted {
                    notes.push("muted".into());
                }
            }
            if Some(&d.id) == calls.as_ref() && calls != default {
                notes.push("used for calls".into());
            }
            println!("  {mark} {} [{}]", d.name, notes.join(", "));
        }
        if let (Flow::Mic, Some(mic)) = (flow, &default) {
            let users: Vec<_> = audio.mic_users(mic)?.into_iter().map(|u| u.name).collect();
            println!(
                "    In use by: {}",
                if users.is_empty() {
                    "nothing".into()
                } else {
                    users.join(", ")
                }
            );
        }
    }
    println!("Apps");
    for s in audio.sessions()? {
        println!("    {} {}%", s.name, percent(s.volume));
    }
    Ok(())
}

/// Every value the prototype could change, as it was at the start.
struct Original {
    defaults: Vec<(Flow, Role, DeviceId)>,
    mic_levels: BTreeMap<DeviceId, LevelState>,
    names: BTreeMap<DeviceId, String>,
}

impl Original {
    fn read(audio: &WindowsAudio) -> Result<Self> {
        let mut original = Self {
            defaults: Vec::new(),
            mic_levels: BTreeMap::new(),
            names: BTreeMap::new(),
        };
        for flow in Flow::ALL {
            for d in audio.devices(flow)? {
                if flow == Flow::Mic && d.connected() {
                    original
                        .mic_levels
                        .insert(d.id.clone(), audio.level(&d.id)?);
                }
                original.names.insert(d.id, d.name);
            }
            for role in Role::ALL {
                if let Some(id) = audio.default_device(flow, role)? {
                    original.defaults.push((flow, role, id));
                }
            }
        }
        Ok(original)
    }

    fn name(&self, id: &str) -> &str {
        self.names.get(id).map_or("unknown device", |n| n)
    }

    fn print(&self) {
        println!("Values now, which are put back when you stop:");
        for (flow, role, id) in &self.defaults {
            println!("  Default {flow:?} ({role:?}): {}", self.name(id));
        }
        for (id, state) in &self.mic_levels {
            println!("  {}: {}%", self.name(id), percent(state.level));
        }
        println!();
    }

    /// Puts back only what differs, so it is safe to run twice.
    fn restore(&self) {
        let mut audio = match open_audio() {
            Ok(audio) => audio,
            Err(e) => {
                eprintln!("Couldn't restore: {e}. Use the values printed at the start.");
                return;
            }
        };
        let mut switcher = PolicyConfigSwitcher::default();
        for (flow, role, id) in &self.defaults {
            if audio.default_device(*flow, *role).ok().flatten().as_ref() != Some(id) {
                let result = switcher.set_default(id, *role);
                report(
                    &format!("Default {flow:?} ({role:?}) -> {}", self.name(id)),
                    result,
                );
            }
        }
        for (id, was) in &self.mic_levels {
            if audio
                .level(id)
                .is_ok_and(|now| differs(now.level, was.level))
            {
                let result = audio.set_level(id, was.level);
                report(
                    &format!("{} -> {}%", self.name(id), percent(was.level)),
                    result,
                );
            }
        }
        println!("Original values are back.");
    }
}

fn report(what: &str, result: Result<()>) {
    match result {
        Ok(()) => println!("  Restored {what}"),
        Err(e) => eprintln!("  Couldn't restore {what}: {e}"),
    }
}

static STOP: AtomicBool = AtomicBool::new(false);
static MAIN: std::sync::OnceLock<std::thread::Thread> = std::sync::OnceLock::new();
static FINISHED: AtomicBool = AtomicBool::new(false);

/// Ctrl+C, or the window closing. Windows ends the process when this returns
/// after a close, so wait for the restore to finish.
unsafe extern "system" fn on_ctrl(_kind: u32) -> BOOL {
    STOP.store(true, Ordering::SeqCst);
    if let Some(main) = MAIN.get() {
        main.unpark();
    }
    for _ in 0..80 {
        if FINISHED.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    true.into()
}

fn run(lock: Option<&Args>) -> Result<()> {
    let _ = MAIN.set(std::thread::current());
    let original = Original::read(&open_audio()?)?;
    if lock.is_some() {
        original.print();
    }
    // SAFETY: registers a function that lives as long as the program.
    if let Err(e) = unsafe { SetConsoleCtrlHandler(Some(on_ctrl), true) } {
        return Err(BackendError::Other(format!("can't catch Ctrl+C: {e}")));
    }
    let dir = std::env::temp_dir().join("AudioLock-console");
    let worker = Worker::spawn(
        audiolock_windows::factory(),
        Arc::new(Console),
        Settings::default(),
        SettingsStore::new(&dir),
        dir.clone(),
    );
    if let Some(args) = lock {
        for command in args.commands() {
            worker.command(command);
        }
        println!("Locked. Press Ctrl+C to stop and put everything back.");
    } else {
        println!("Watching only; nothing is changed. Press Ctrl+C to stop.");
        worker.set_watching(true);
    }
    while !STOP.load(Ordering::SeqCst) {
        std::thread::park();
    }
    worker.stop();
    if lock.is_some() {
        original.restore();
    }
    FINISHED.store(true, Ordering::SeqCst);
    Ok(())
}

struct Console;

impl Console {
    fn line(&self, text: &str) {
        println!(
            "[{}] {text}",
            text::clock_time(clock::now().wall, &clock::now())
        );
    }
}

impl Host for Console {
    fn now(&self) -> Now {
        clock::now()
    }
    fn tray(&self, state: &TrayState) {
        self.line(&state.tooltip);
    }
    fn snapshot(&self, s: &Snapshot) {
        let name = |view: &state::FlowView| {
            let current = view
                .devices
                .iter()
                .find(|d| Some(&d.id) == view.current.as_ref());
            current.map_or("none".into(), |d| d.name.clone())
        };
        let level = s.mic_level.as_ref().map_or(0, |m| percent(m.level));
        self.line(&format!(
            "Output: {} | Mic: {} at {level}%",
            name(&s.output),
            name(&s.mic)
        ));
    }
    fn meter(&self, _peak: f32) {}
    fn toast(&self, toast: &Toast) {
        self.line(&format!("Notification: {}", toast.text));
    }
    fn blocked(&self, summary: &str) {
        self.line(summary);
    }
    fn activity(&self, _entries: &[LogEntry]) {}
    fn is_quiet(&self) -> bool {
        false
    }
    fn diag(&self, line: &str) {
        self.line(&format!("({line})"));
    }
}
