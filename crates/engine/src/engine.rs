//! The lock engine: one state machine that decides every correction.
//!
//! Mic, device and app rules live in `mic.rs`, `devices.rs` and `apps.rs` as
//! further `impl Engine` blocks. This file holds what they share.

use std::collections::{BTreeMap, HashMap};

use crate::activity::{LogAction, LogEntry, LogKind};
use crate::backend::{self, AudioBackend, BackendError, DeviceSwitcher};
use crate::command::Command;
use crate::devices::FlowRuntime;
use crate::guard::{GuardConfig, RevertGuard, Verdict};
use crate::notify::Notice;
use crate::settings::Settings;
use crate::state::{Snapshot, Status, TrayState};
use crate::store;
use crate::text::{clock_time, count, join_names};
use crate::types::*;

const REBUILD_WAIT_MS: u64 = 2_000;
const REBUILD_RETRY_MS: u64 = 5_000;
const REBUILD_GIVE_UP_MS: u64 = 60_000;
/// Only used after an error: how often to look whether audio came back.
const FAILED_RETRY_MS: u64 = 10 * 60_000;
/// After a pause, values go back on the next change or after this long.
const RESUME_APPLY_MS: u64 = 3_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    Notice(Notice),
    Log(LogEntry),
    /// Settings changed and should be written to disk.
    Save,
    /// A line for the diagnostic log.
    Diag(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Health {
    Ready,
    Rebuilding { since: u64, next: u64 },
    Failed { next: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pause {
    Until { mono: u64, wall: i64 },
    UntilRestart,
}

pub struct Engine {
    pub(crate) backend: Box<dyn AudioBackend>,
    pub(crate) switcher: Box<dyn DeviceSwitcher>,
    pub(crate) settings: Settings,
    /// Set on every entry point, so rules don't pass it around.
    pub(crate) now: Now,
    pub(crate) guards: BTreeMap<LockKey, RevertGuard>,
    /// Why a lock is contested, for the flyout and tooltip.
    pub(crate) warnings: HashMap<LockKey, String>,
    pub(crate) flows: HashMap<Flow, FlowRuntime>,
    /// Setting the default device failed; the device lock is off until restart.
    pub(crate) switcher_broken: bool,
    /// "Pause mic lock for 1 hour".
    pub(crate) mic_snooze: Option<u64>,
    /// Who was using a mic when its lock gave up.
    pub(crate) parked_users: HashMap<DeviceId, Vec<String>>,
    /// Apps whose volume drop is being left alone, and until when.
    pub(crate) ducked: HashMap<String, u64>,
    /// Sessions already handled, so only new ones get the first apply.
    pub(crate) known_sessions: std::collections::HashSet<SessionId>,
    health: Health,
    pause: Option<Pause>,
    resume_apply: Option<u64>,
    remote: bool,
    import_error: Option<String>,
    last_diag: String,
    out: Vec<Output>,
    dirty: bool,
}

impl Engine {
    pub fn new(
        backend: Box<dyn AudioBackend>,
        switcher: Box<dyn DeviceSwitcher>,
        settings: Settings,
        pause: Option<Pause>,
    ) -> Self {
        Self {
            backend,
            switcher,
            settings,
            now: Now::default(),
            guards: BTreeMap::new(),
            warnings: HashMap::new(),
            flows: Flow::ALL.map(|f| (f, FlowRuntime::default())).into(),
            switcher_broken: false,
            mic_snooze: None,
            parked_users: HashMap::new(),
            ducked: HashMap::new(),
            known_sessions: Default::default(),
            health: Health::Rebuilding { since: 0, next: 0 },
            pause,
            resume_apply: None,
            remote: false,
            import_error: None,
            last_diag: String::new(),
            out: Vec::new(),
            dirty: true,
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn pause(&self) -> Option<Pause> {
        self.pause
    }

    pub fn take_outputs(&mut self) -> Vec<Output> {
        std::mem::take(&mut self.out)
    }

    /// True once after anything the UI shows may have changed.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    // ---- entry points -------------------------------------------------

    /// Builds the audio objects and applies every lock once, quietly.
    pub fn start(&mut self, now: Now) {
        self.now = now;
        self.health = Health::Rebuilding {
            since: now.mono,
            next: now.mono,
        };
        self.try_rebuild();
    }

    pub fn handle(&mut self, event: AudioEvent, now: Now) {
        self.now = now;
        if event == AudioEvent::AudioLost {
            self.lose_audio("reported by Windows");
            return;
        }
        if self.health != Health::Ready {
            return;
        }
        match event {
            AudioEvent::LevelChanged { device, own } => {
                self.dirty = true;
                if !own && self.active() {
                    self.level_changed(&device);
                }
            }
            AudioEvent::DefaultChanged { .. } | AudioEvent::DevicesChanged => {
                self.dirty = true;
                self.devices_changed();
            }
            AudioEvent::SessionsChanged { device, flow } => {
                self.dirty = true;
                match flow {
                    Flow::Mic => self.mic_users_changed(&device),
                    Flow::Output => self.sessions_changed(),
                }
            }
            AudioEvent::SessionVolumeChanged { session, own } => {
                self.dirty = true;
                if !own && self.active() {
                    self.session_volume_changed(&session);
                }
            }
            AudioEvent::AudioLost => {}
        }
    }

    pub fn system(&mut self, event: SystemEvent, now: Now) {
        self.now = now;
        match event {
            SystemEvent::Resumed => self.lose_audio("woke from sleep"),
            SystemEvent::RemoteSession(on) if on != self.remote => {
                self.remote = on;
                self.dirty = true;
                self.forget_pending();
                if !on {
                    self.lose_audio("remote session ended");
                }
            }
            SystemEvent::RemoteSession(_) => {}
        }
    }

    pub fn command(&mut self, command: Command, now: Now) {
        self.now = now;
        self.dirty = true;
        self.import_error = None;
        if let Health::Failed { .. } = self.health {
            // The user is here and waiting: look again now.
            self.health = Health::Rebuilding {
                since: now.mono,
                next: now.mono,
            };
            self.try_rebuild();
        }
        match command {
            Command::Pause { minutes } => {
                self.pause = Some(match minutes {
                    Some(m) => Pause::Until {
                        mono: now.mono + m * 60_000,
                        wall: now.wall + m as i64 * 60_000,
                    },
                    None => Pause::UntilRestart,
                });
                self.resume_apply = None;
                self.forget_pending();
            }
            Command::Resume => self.end_pause(),
            Command::FirstRun {
                output,
                mic,
                mic_level,
            } => {
                if output {
                    self.lock_current_device(Flow::Output);
                }
                if mic {
                    self.lock_current_device(Flow::Mic);
                }
                if mic_level {
                    self.lock_current_mic_level(None);
                }
                self.save();
            }
            Command::KeepFighting { lock } => self.keep_fighting(lock),
            Command::SetGeneral { general } => {
                self.settings.general = general;
                self.save();
            }
            Command::SetNotifications { level } => {
                self.settings.notifications = level;
                self.save();
            }
            Command::SetAdvanced { advanced } => {
                self.settings.advanced = advanced;
                self.settings.sanitize();
                self.remember_master_level();
                self.save();
            }
            Command::ImportSettings { json } => match store::import(&json) {
                Ok(settings) => self.replace_settings(settings),
                Err(why) => self.import_error = Some(why),
            },
            Command::Reset => self.replace_settings(Settings::default()),
            other => {
                let handled = self.mic_command(&other)
                    || self.device_command(&other)
                    || self.app_command(&other);
                if !handled {
                    self.diag(format!("command not handled: {other:?}"));
                }
            }
        }
    }

    /// Does whatever is due. Call at `next_deadline`, or any time.
    pub fn tick(&mut self, now: Now) {
        self.now = now;
        if matches!(self.pause, Some(Pause::Until { mono, .. }) if now.mono >= mono) {
            self.end_pause();
        }
        if self.mic_snooze.is_some_and(|until| now.mono >= until) {
            self.mic_snooze = None;
            self.dirty = true;
            self.resume_apply.get_or_insert(now.mono + RESUME_APPLY_MS);
        }
        match self.health {
            Health::Rebuilding { next, .. } | Health::Failed { next } if now.mono >= next => {
                self.try_rebuild();
            }
            _ => {}
        }
        if !self.active() {
            return;
        }
        if self.resume_apply.is_some_and(|due| now.mono >= due) {
            self.apply_all();
        }
        self.tick_devices();
        self.tick_ducking();
        for key in self.guards.keys().cloned().collect::<Vec<_>>() {
            let cfg = self.guard_config(&key);
            let Some(guard) = self.guards.get_mut(&key) else {
                continue;
            };
            let warned = guard.contested() || guard.fighting();
            let check = guard.poll(now.mono, &cfg);
            if warned && !(guard.contested() || guard.fighting()) {
                self.warnings.remove(&key);
                self.dirty = true;
            }
            if check {
                self.check(&key);
            }
        }
    }

    pub fn next_deadline(&self) -> Option<u64> {
        let mut due = Vec::new();
        if let Some(Pause::Until { mono, .. }) = self.pause {
            due.push(mono);
        }
        due.extend(self.mic_snooze);
        match self.health {
            Health::Rebuilding { next, .. } | Health::Failed { next } => due.push(next),
            Health::Ready => {}
        }
        if self.active() {
            due.extend(self.resume_apply);
            due.extend(self.flows.values().filter_map(FlowRuntime::deadline));
            due.extend(self.ducked.values());
            for (key, guard) in &self.guards {
                due.extend(guard.next_deadline(&self.guard_config(key)));
            }
        }
        due.into_iter().min()
    }

    // ---- shared by the rules ------------------------------------------

    /// Locks act only while audio works, nothing is paused and the session is
    /// not a remote desktop.
    pub(crate) fn active(&self) -> bool {
        self.health == Health::Ready && self.pause.is_none() && !self.remote
    }

    pub(crate) fn guard_config(&self, key: &LockKey) -> GuardConfig {
        let mode = match key {
            LockKey::Mic(_) => self.settings.mic.mode,
            LockKey::App(app) => self.app_mode(app),
            // Each device switch can interrupt sound, and a fought master
            // volume is a user pressing keys. Neither is worth a tug-of-war.
            LockKey::Master | LockKey::Device(_) => LockMode::Normal,
        };
        self.settings.advanced.guard(mode)
    }

    pub(crate) fn guard(&mut self, key: &LockKey) -> &mut RevertGuard {
        self.guards.entry(key.clone()).or_default()
    }

    pub(crate) fn changed(&mut self, key: LockKey) {
        let (now, cfg) = (self.now.mono, self.guard_config(&key));
        self.guard(&key).on_change(now, &cfg);
    }

    pub(crate) fn reset_guard(&mut self, key: &LockKey) {
        self.guards.remove(key);
        self.warnings.remove(key);
    }

    /// Asks the guard for permission to put a value back. Handles the notices
    /// for backing off and for fighting. Returns true to go ahead.
    pub(crate) fn may_revert(
        &mut self,
        key: &LockKey,
        what: &str,
        culprits: &[String],
        kind: LogKind,
    ) -> bool {
        let (now, cfg) = (self.now.mono, self.guard_config(key));
        let verdict = self.guard(key).verdict(now, &cfg);
        let (go, fighting) = match verdict {
            Verdict::Revert | Verdict::RevertFighting { started: false } => return true,
            Verdict::RevertFighting { started: true } => (true, true),
            Verdict::BackOff => (false, false),
        };
        let who = match culprits {
            [] => "Something keeps".into(),
            [one] => format!("{one} keeps"),
            many => format!("{} keep", join_names(many)),
        };
        self.warnings
            .insert(key.clone(), format!("{who} changing {what}"));
        self.dirty = true;
        let action = if fighting {
            LogAction::Fighting
        } else {
            LogAction::BackedOff
        };
        self.log(LogEntry {
            time: self.now.wall,
            kind,
            what: format!("{who} changing {what}"),
            from: String::new(),
            to: String::new(),
            action,
            device_id: None,
            process: (!culprits.is_empty()).then(|| join_names(culprits)),
        });
        self.out.push(Output::Notice(Notice::Contested {
            lock: key.clone(),
            what: what.into(),
            culprits: culprits.to_vec(),
            fighting,
        }));
        go
    }

    /// Permission to set a value without a notice, after a device change. At
    /// the limit, the normal check decides instead, and may back off.
    pub(crate) fn may_apply(&mut self, key: &LockKey) -> bool {
        let (now, cfg) = (self.now.mono, self.guard_config(key));
        let room = self.guard(key).count_quiet(now, &cfg);
        if !room {
            self.changed(key.clone());
        }
        room
    }

    pub(crate) fn dirty_now(&mut self) {
        self.dirty = true;
    }

    pub(crate) fn warning(&self, key: &LockKey) -> Option<String> {
        self.warnings.get(key).cloned()
    }

    /// Unwraps a backend result. Errors are logged, and lost audio starts a
    /// rebuild.
    pub(crate) fn ok<T>(&mut self, what: &str, result: backend::Result<T>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(BackendError::Superseded) => None,
            Err(BackendError::Lost(why)) => {
                self.lose_audio(&format!("{what}: {why}"));
                None
            }
            Err(e) => {
                self.diag(format!("{what}: {e}"));
                None
            }
        }
    }

    pub(crate) fn diag(&mut self, line: String) {
        if line != self.last_diag {
            self.last_diag.clone_from(&line);
            self.out.push(Output::Diag(line));
        }
    }

    pub(crate) fn log(&mut self, entry: LogEntry) {
        self.out.push(Output::Log(entry));
    }

    pub(crate) fn notice(&mut self, notice: Notice) {
        self.out.push(Output::Notice(notice));
    }

    pub(crate) fn save(&mut self) {
        self.dirty = true;
        if !self.out.contains(&Output::Save) {
            self.out.push(Output::Save);
        }
    }

    // ---- health, pause and settings -----------------------------------

    fn lose_audio(&mut self, why: &str) {
        self.diag(format!("rebuilding audio: {why}"));
        self.backend.release();
        self.forget_pending();
        self.known_sessions.clear();
        self.dirty = true;
        let since = match self.health {
            Health::Rebuilding { since, .. } => since,
            _ => self.now.mono,
        };
        self.health = Health::Rebuilding {
            since,
            next: self.now.mono + REBUILD_WAIT_MS,
        };
    }

    fn try_rebuild(&mut self) {
        let now = self.now.mono;
        self.dirty = true;
        match self.backend.rebuild() {
            Ok(()) => {
                self.health = Health::Ready;
                self.last_diag.clear();
                if self.active() {
                    self.apply_all();
                }
            }
            Err(BackendError::Superseded) => {}
            Err(e) => {
                self.diag(format!("rebuild failed: {e}"));
                self.backend.release();
                self.health = match self.health {
                    Health::Rebuilding { since, .. } if now < since + REBUILD_GIVE_UP_MS => {
                        Health::Rebuilding {
                            since,
                            next: now + REBUILD_RETRY_MS,
                        }
                    }
                    _ => Health::Failed {
                        next: now + FAILED_RETRY_MS,
                    },
                };
            }
        }
    }

    /// Puts every locked value in place without notifications.
    fn apply_all(&mut self) {
        self.resume_apply = None;
        self.forget_pending();
        for flow in Flow::ALL {
            self.evaluate_flow(flow, true);
        }
        self.apply_mics();
        self.apply_master();
        self.apply_apps();
    }

    fn end_pause(&mut self) {
        if self.pause.take().is_some() {
            self.dirty = true;
            self.resume_apply = Some(self.now.mono + RESUME_APPLY_MS);
        }
    }

    fn forget_pending(&mut self) {
        self.guards.clear();
        self.warnings.clear();
        self.ducked.clear();
        for flow in self.flows.values_mut() {
            flow.cancel_settling();
        }
    }

    fn replace_settings(&mut self, settings: Settings) {
        self.settings = settings;
        self.flows = Flow::ALL.map(|f| (f, FlowRuntime::default())).into();
        self.mic_snooze = None;
        self.forget_pending();
        self.save();
        if self.active() {
            self.apply_all();
        }
    }

    fn keep_fighting(&mut self, lock: LockKey) {
        match &lock {
            LockKey::Mic(_) => self.settings.mic.mode = LockMode::Aggressive,
            LockKey::App(app) => {
                if let Some(rule) = self.rule_mut(app) {
                    rule.mode = LockMode::Aggressive;
                }
            }
            LockKey::Master | LockKey::Device(_) => return,
        }
        self.save();
        self.reset_guard(&lock);
        if self.active() {
            self.check(&lock);
        }
    }

    /// Compares one lock with reality and corrects it if needed.
    fn check(&mut self, key: &LockKey) {
        match key {
            LockKey::Mic(device) => self.check_mic(device, false),
            LockKey::Master => self.check_master(false),
            LockKey::Device(flow) => self.evaluate_flow(*flow, false),
            LockKey::App(app) => self.check_app(app, false),
        }
    }

    // ---- what the UI shows --------------------------------------------

    pub fn tray_state(&self) -> TrayState {
        let mut parts = Vec::new();
        if self.mic_lock_on() {
            parts.push("mic".to_string());
        }
        if Flow::ALL
            .iter()
            .any(|f| self.settings.device_lock(*f).locked)
        {
            parts.push("devices".into());
        }
        if !self.settings.apps.is_empty() {
            parts.push(count(self.settings.apps.len(), "app", "apps"));
        }
        let (status, tooltip) = if matches!(self.health, Health::Failed { .. }) {
            (
                Status::NotResponding,
                "Audio service isn't responding".to_string(),
            )
        } else if let Some(pause) = self.pause {
            let until = match pause {
                Pause::Until { wall, .. } => clock_time(wall, &self.now),
                Pause::UntilRestart => "restart".into(),
            };
            (Status::Paused, format!("Paused until {until}"))
        } else if self.remote && !parts.is_empty() {
            (Status::Paused, "Paused during Remote Desktop".into())
        } else if let Some(warning) = self.first_warning() {
            (Status::Attention, warning)
        } else if parts.is_empty() {
            (Status::NothingLocked, "Audio Lock: nothing locked".into())
        } else {
            let what = join_names(&parts);
            (Status::Protecting, format!("Audio Lock: protecting {what}"))
        };
        TrayState {
            status,
            tooltip,
            hide_when_unlocked: self.settings.general.hide_icon_when_unlocked,
            start_with_windows: self.settings.general.start_with_windows,
        }
    }

    fn first_warning(&self) -> Option<String> {
        // Mic first: it is what other people hear.
        let key = self.warnings.keys().min()?;
        self.warnings.get(key).cloned()
    }

    /// Everything the windows show. Reads devices and sessions, so build it
    /// only while a window is open.
    pub fn snapshot(&mut self, now: Now, blocked_today: usize, read_only: bool) -> Snapshot {
        self.now = now;
        let tray = self.tray_state();
        let headline = match (tray.status, self.pause) {
            (Status::Paused, Some(Pause::Until { wall, .. })) => {
                format!("Paused, resumes at {}", clock_time(wall, &now))
            }
            (Status::Paused, _) => tray.tooltip.clone(),
            (Status::Protecting, _) => "Protecting".into(),
            (Status::Attention, _)
                if self.warnings.keys().any(|k| matches!(k, LockKey::Mic(_))) =>
            {
                "Check mic".into()
            }
            (Status::Attention, _) => "Check devices".into(),
            (Status::NothingLocked, _) => "Nothing locked".into(),
            (Status::NotResponding, _) => "Not working".into(),
        };
        let mut messages = Vec::new();
        messages.extend(self.import_error.clone());
        if matches!(self.health, Health::Failed { .. }) {
            messages.push("Audio service isn't responding.".into());
        }
        if self.switcher_broken {
            messages.push("Default device lock isn't working on this Windows version.".into());
        }
        if let Some(until) = self.mic_snooze {
            let wall = now.wall + until.saturating_sub(now.mono) as i64;
            messages.push(format!(
                "Mic level lock is paused until {}.",
                clock_time(wall, &now)
            ));
        }
        if read_only {
            messages.push(
                "Your settings are from a newer version of Audio Lock. Update it to make changes."
                    .into(),
            );
        }
        let ready = self.health == Health::Ready;
        Snapshot {
            headline,
            messages,
            output: if ready {
                self.flow_view(Flow::Output)
            } else {
                Default::default()
            },
            mic: if ready {
                self.flow_view(Flow::Mic)
            } else {
                Default::default()
            },
            mic_level: if ready { self.mic_view() } else { None },
            apps: if ready { self.app_views() } else { Vec::new() },
            rules: self.rule_views(),
            blocked_today,
            read_only,
            settings: self.settings.clone(),
            tray,
        }
    }

    /// Live input level of the default mic, for the flyout's meter.
    pub fn mic_peak(&mut self) -> f32 {
        if self.health != Health::Ready {
            return 0.0;
        }
        let mic = self.backend.default_device(Flow::Mic, Role::Console);
        let Ok(Some(mic)) = mic else { return 0.0 };
        self.backend.peak(&mic).unwrap_or(0.0)
    }
}
