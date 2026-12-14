//! Runs the engine on one thread. Callbacks and the UI only post messages.
//!
//! Every audio call is timed by a watchdog. If one hangs, that thread is
//! abandoned and a fresh one is started with new audio objects.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::activity::{ActivityLog, LogEntry};
use crate::backend::{AudioBackend, BackendError, DeviceSwitcher, EventSink, Result};
use crate::command::Command;
use crate::engine::{Engine, Output, Pause};
use crate::notify::{Notifier, Toast};
use crate::settings::Settings;
use crate::state::{Snapshot, TrayState};
use crate::store::SettingsStore;
use crate::types::*;

const HANG_LIMIT: Duration = Duration::from_secs(2);
/// Hung threads can't be stopped, so don't pile them up if audio is truly dead.
const MAX_RESTARTS: u64 = 5;
const SAVE_DELAY_MS: u64 = 1_000;
const METER_MS: u64 = 33;

/// The process around the engine. Called from the worker thread.
pub trait Host: Send + Sync + 'static {
    fn now(&self) -> Now;
    fn tray(&self, state: &TrayState);
    /// Only called while `set_watching(true)`.
    fn snapshot(&self, snapshot: &Snapshot);
    fn meter(&self, peak: f32);
    fn toast(&self, toast: &Toast);
    /// A change was just put back, for the icon's pulse.
    fn blocked(&self, summary: &str);
    fn activity(&self, entries: &[LogEntry]);
    /// A full-screen app is in front.
    fn is_quiet(&self) -> bool;
    fn diag(&self, line: &str);
}

pub struct Parts {
    pub backend: Box<dyn AudioBackend>,
    pub switcher: Box<dyn DeviceSwitcher>,
}

/// Builds the audio layer. Runs on the worker thread, which then owns it.
pub type Factory = Arc<dyn Fn(EventSink) -> Result<Parts> + Send + Sync>;

enum Msg {
    Audio(AudioEvent),
    System(SystemEvent),
    Command(Command),
    Watching(bool),
    Meter(bool),
    SendActivity,
    ClearActivity,
    Stop(Sender<()>),
}

/// Survives a worker restart.
struct Carry {
    settings: Settings,
    pause: Option<Pause>,
    remote: bool,
    watching: bool,
    meter: bool,
}

struct Shared {
    factory: Factory,
    host: Arc<dyn Host>,
    store: SettingsStore,
    log: Mutex<ActivityLog>,
    tx: Mutex<Sender<Msg>>,
    carry: Mutex<Carry>,
    /// Bumped on restart. An older worker that wakes up finds it has changed
    /// and stops before touching audio again.
    generation: AtomicU64,
    watch: Watch,
}

#[derive(Default)]
struct Watch {
    /// The audio call in progress: (serial, started).
    call: Mutex<WatchState>,
    changed: Condvar,
}

#[derive(Default)]
struct WatchState {
    serial: u64,
    running: Option<Instant>,
    stop: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Handle to the worker. Cheap to clone; every method only posts a message.
#[derive(Clone)]
pub struct Worker(Arc<Shared>);

impl Worker {
    pub fn spawn(
        factory: Factory,
        host: Arc<dyn Host>,
        settings: Settings,
        store: SettingsStore,
        log_dir: PathBuf,
    ) -> Self {
        let log = ActivityLog::open(&log_dir, &host.now());
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            factory,
            host,
            store,
            log: Mutex::new(log),
            tx: Mutex::new(tx),
            carry: Mutex::new(Carry {
                settings,
                pause: None,
                remote: false,
                watching: false,
                meter: false,
            }),
            generation: AtomicU64::new(0),
            watch: Watch::default(),
        });
        start_thread(&shared, rx, 0);
        let watched = shared.clone();
        std::thread::Builder::new()
            .name("watchdog".into())
            .stack_size(64 * 1024)
            .spawn(move || watchdog(watched))
            .expect("start watchdog");
        Self(shared)
    }

    fn post(&self, msg: Msg) {
        let _ = lock(&self.0.tx).send(msg);
    }

    pub fn command(&self, command: Command) {
        self.post(Msg::Command(command));
    }

    pub fn system(&self, event: SystemEvent) {
        self.post(Msg::System(event));
    }

    /// Send snapshots while a window is open.
    pub fn set_watching(&self, on: bool) {
        self.post(Msg::Watching(on));
    }

    pub fn set_meter(&self, on: bool) {
        self.post(Msg::Meter(on));
    }

    pub fn send_activity(&self) {
        self.post(Msg::SendActivity);
    }

    pub fn clear_activity(&self) {
        self.post(Msg::ClearActivity);
    }

    /// Writes everything to disk and stops. Changes no audio setting.
    pub fn stop(&self) {
        let (done, wait) = mpsc::channel();
        self.post(Msg::Stop(done));
        let _ = wait.recv_timeout(Duration::from_secs(3));
        self.0.generation.fetch_add(1, Ordering::SeqCst);
        lock(&self.0.watch.call).stop = true;
        self.0.watch.changed.notify_all();
    }
}

fn start_thread(shared: &Arc<Shared>, rx: Receiver<Msg>, generation: u64) {
    let shared = shared.clone();
    std::thread::Builder::new()
        .name("audio-worker".into())
        .spawn(move || run(shared, rx, generation))
        .expect("start worker");
}

/// Sleeps without a timer until an audio call starts, then gives it 2 seconds.
fn watchdog(shared: Arc<Shared>) {
    loop {
        let mut state = lock(&shared.watch.call);
        while state.running.is_none() && !state.stop {
            state = wait(&shared.watch.changed, state);
        }
        if state.stop {
            return;
        }
        let serial = state.serial;
        let started = state.running.unwrap_or_else(Instant::now);
        while state.serial == serial && state.running.is_some() && !state.stop {
            let left = HANG_LIMIT.saturating_sub(started.elapsed());
            if left.is_zero() {
                state.running = None;
                drop(state);
                restart(&shared);
                break;
            }
            let result = shared.watch.changed.wait_timeout(state, left);
            state = result.unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

fn wait<'a, T>(cv: &Condvar, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
    cv.wait(guard).unwrap_or_else(|e| e.into_inner())
}

fn restart(shared: &Arc<Shared>) {
    let generation = shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
    shared.host.diag(&format!(
        "audio call hung; restarting worker ({generation})"
    ));
    if generation > MAX_RESTARTS {
        shared
            .host
            .diag("too many hung audio calls; locks are off until restart");
        return;
    }
    let (tx, rx) = mpsc::channel();
    *lock(&shared.tx) = tx;
    start_thread(shared, rx, generation);
}

/// Times every audio call and refuses to make any once replaced.
struct Guarded {
    parts: Parts,
    shared: Arc<Shared>,
    generation: u64,
}

#[derive(Clone)]
struct GuardedHandle(std::rc::Rc<std::cell::RefCell<Guarded>>);

impl GuardedHandle {
    fn call<T>(&self, f: impl FnOnce(&mut Parts) -> Result<T>) -> Result<T> {
        let mut guarded = self.0.borrow_mut();
        let Guarded {
            parts,
            shared,
            generation,
        } = &mut *guarded;
        let current = || shared.generation.load(Ordering::SeqCst) == *generation;
        if !current() {
            return Err(BackendError::Superseded);
        }
        {
            let mut state = lock(&shared.watch.call);
            state.serial += 1;
            state.running = Some(Instant::now());
        }
        shared.watch.changed.notify_one();
        let result = f(parts);
        if !current() {
            return Err(BackendError::Superseded);
        }
        lock(&shared.watch.call).running = None;
        result
    }
}

impl AudioBackend for GuardedHandle {
    fn release(&mut self) {
        let _ = self.call(|p| {
            p.backend.release();
            Ok(())
        });
    }
    fn rebuild(&mut self) -> Result<()> {
        self.call(|p| p.backend.rebuild())
    }
    fn devices(&self, flow: Flow) -> Result<Vec<DeviceInfo>> {
        self.call(|p| p.backend.devices(flow))
    }
    fn default_device(&self, flow: Flow, role: Role) -> Result<Option<DeviceId>> {
        self.call(|p| p.backend.default_device(flow, role))
    }
    fn level(&self, device: &str) -> Result<LevelState> {
        self.call(|p| p.backend.level(device))
    }
    fn set_level(&mut self, device: &str, level: f32) -> Result<()> {
        self.call(|p| p.backend.set_level(device, level))
    }
    fn set_mute(&mut self, device: &str, muted: bool) -> Result<()> {
        self.call(|p| p.backend.set_mute(device, muted))
    }
    fn peak(&self, device: &str) -> Result<f32> {
        self.call(|p| p.backend.peak(device))
    }
    fn mic_users(&self, device: &str) -> Result<Vec<MicUser>> {
        self.call(|p| p.backend.mic_users(device))
    }
    fn sessions(&self) -> Result<Vec<SessionInfo>> {
        self.call(|p| p.backend.sessions())
    }
    fn set_session_volume(&mut self, session: &str, volume: f32) -> Result<()> {
        self.call(|p| p.backend.set_session_volume(session, volume))
    }
}

impl DeviceSwitcher for GuardedHandle {
    fn set_default(&mut self, device: &str, role: Role) -> Result<()> {
        self.call(|p| p.switcher.set_default(device, role))
    }
}

fn run(shared: Arc<Shared>, rx: Receiver<Msg>, generation: u64) {
    // Events from this generation's callbacks go to this generation's queue.
    let events = lock(&shared.tx).clone();
    let sink: EventSink = {
        let events = Mutex::new(events);
        Arc::new(move |event| {
            let _ = lock(&events).send(Msg::Audio(event));
        })
    };
    let parts = match (shared.factory)(sink) {
        Ok(parts) => parts,
        Err(e) => {
            shared.host.diag(&format!("audio layer didn't start: {e}"));
            return;
        }
    };
    let handle = GuardedHandle(std::rc::Rc::new(std::cell::RefCell::new(Guarded {
        parts,
        shared: shared.clone(),
        generation,
    })));
    let (settings, pause, remote, watching, meter) = {
        let c = lock(&shared.carry);
        (c.settings.clone(), c.pause, c.remote, c.watching, c.meter)
    };
    let engine = Engine::new(Box::new(handle.clone()), Box::new(handle), settings, pause);
    let mut worker = Loop {
        engine,
        notifier: Notifier::default(),
        save_due: None,
        meter_due: meter.then_some(0),
        watching,
        last_tray: None,
        shared,
        generation,
    };
    let now = worker.shared.host.now();
    worker
        .engine
        .system(SystemEvent::RemoteSession(remote), now);
    worker.engine.start(now);
    worker.after(now);
    worker.run(rx);
}

struct Loop {
    engine: Engine,
    notifier: Notifier,
    save_due: Option<u64>,
    meter_due: Option<u64>,
    watching: bool,
    last_tray: Option<TrayState>,
    shared: Arc<Shared>,
    generation: u64,
}

impl Loop {
    /// False once the watchdog has started a replacement for this thread.
    fn current(&self) -> bool {
        self.shared.generation.load(Ordering::SeqCst) == self.generation
    }

    fn run(&mut self, rx: Receiver<Msg>) {
        while self.current() {
            let now = self.shared.host.now();
            let msg = match self.next_deadline() {
                // Nothing pending: sleep until a message arrives, no timer.
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(due) => rx.recv_timeout(Duration::from_millis(due.saturating_sub(now.mono))),
            };
            if !self.current() {
                return;
            }
            let now = self.shared.host.now();
            match msg {
                Ok(Msg::Stop(done)) => {
                    self.save_now();
                    let _ = lock(&self.shared.log).flush(&now);
                    let _ = done.send(());
                    return;
                }
                Ok(msg) => self.handle(msg, now),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.engine.tick(now);
            if self.current() {
                self.after(now);
            }
        }
    }

    fn next_deadline(&self) -> Option<u64> {
        [
            self.engine.next_deadline(),
            self.notifier.next_deadline(),
            lock(&self.shared.log).next_deadline(),
            self.save_due,
            self.meter_due,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn handle(&mut self, msg: Msg, now: Now) {
        match msg {
            Msg::Audio(event) => self.engine.handle(event, now),
            Msg::System(event) => {
                if let SystemEvent::RemoteSession(on) = event {
                    lock(&self.shared.carry).remote = on;
                }
                self.engine.system(event, now);
            }
            Msg::Command(command) => self.engine.command(command, now),
            Msg::Watching(on) => {
                self.watching = on;
                lock(&self.shared.carry).watching = on;
                if on {
                    self.send_snapshot(now);
                }
            }
            Msg::Meter(on) => {
                self.meter_due = on.then_some(now.mono);
                lock(&self.shared.carry).meter = on;
            }
            Msg::SendActivity => {
                let entries = lock(&self.shared.log).read();
                self.shared.host.activity(&entries);
            }
            Msg::ClearActivity => {
                if let Err(e) = lock(&self.shared.log).clear() {
                    self.shared.host.diag(&format!("clear activity log: {e}"));
                }
                self.shared.host.activity(&[]);
                self.send_snapshot(now);
            }
            Msg::Stop(_) => {}
        }
    }

    /// Delivers what the engine produced and runs the small timers.
    fn after(&mut self, now: Now) {
        let host = self.shared.host.clone();
        for output in self.engine.take_outputs() {
            match output {
                Output::Notice(notice) => {
                    let level = self.engine.settings().notifications;
                    let quiet = host.is_quiet();
                    if let Some(toast) = self.notifier.push(&notice, &now, level, quiet) {
                        host.toast(&toast);
                    }
                }
                Output::Log(entry) => {
                    if entry.action.counts_as_blocked() {
                        host.blocked(&format!("{} put back to {}", entry.what, entry.from));
                    }
                    lock(&self.shared.log).append(&entry, &now);
                }
                Output::Save => {
                    self.save_due.get_or_insert(now.mono + SAVE_DELAY_MS);
                }
                Output::Diag(line) => host.diag(&line),
            }
        }
        for toast in self.notifier.tick(&now, || host.is_quiet()) {
            host.toast(&toast);
        }
        if self.save_due.is_some_and(|due| now.mono >= due) {
            self.save_now();
        }
        let log_due = lock(&self.shared.log).next_deadline();
        if log_due.is_some_and(|due| now.mono >= due) {
            if let Err(e) = lock(&self.shared.log).flush(&now) {
                host.diag(&format!("write activity log: {e}"));
            }
        }
        if self.meter_due.is_some_and(|due| now.mono >= due) {
            host.meter(self.engine.mic_peak());
            self.meter_due = Some(now.mono + METER_MS);
        }
        if self.engine.take_dirty() {
            {
                let mut carry = lock(&self.shared.carry);
                carry.settings = self.engine.settings().clone();
                carry.pause = self.engine.pause();
            }
            let tray = self.engine.tray_state();
            if self.last_tray.as_ref() != Some(&tray) {
                host.tray(&tray);
                self.last_tray = Some(tray);
            }
            if self.watching {
                self.send_snapshot(now);
            }
        }
    }

    fn send_snapshot(&mut self, now: Now) {
        let blocked = lock(&self.shared.log).blocked_today(&now);
        let read_only = self.shared.store.read_only();
        let snapshot = self.engine.snapshot(now, blocked, read_only);
        self.shared.host.snapshot(&snapshot);
    }

    fn save_now(&mut self) {
        if self.save_due.take().is_none() {
            return;
        }
        if let Err(e) = self.shared.store.save(self.engine.settings()) {
            self.shared.host.diag(&format!("save settings: {e}"));
        }
    }
}
