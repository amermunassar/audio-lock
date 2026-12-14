//! Microphone level lock, and the opt-in master volume lock that works the
//! same way.

use crate::activity::{LogAction, LogEntry, LogKind};
use crate::command::Command;
use crate::engine::Engine;
use crate::notify::Notice;
use crate::settings::DeviceEntry;
use crate::state::MicLevelView;
use crate::types::*;

const WHAT_MIC: &str = "your mic level";
const WHAT_MASTER: &str = "your master volume";

fn mute_word(muted: bool) -> String {
    if muted { "muted" } else { "unmuted" }.into()
}

pub(crate) fn percent_text(level: f32) -> String {
    format!("{}%", percent(level))
}

impl Engine {
    /// The mics the level lock applies to right now.
    fn mic_targets(&mut self) -> Vec<DeviceId> {
        if !self.settings.mic.follow_default {
            return self.settings.mic.fixed_device.iter().cloned().collect();
        }
        let mut targets = Vec::new();
        for role in [Role::Console, Role::Communications] {
            let found = self.backend.default_device(Flow::Mic, role);
            if let Some(Some(id)) = self.ok("read default mic", found) {
                if !targets.contains(&id) {
                    targets.push(id);
                }
            }
        }
        targets
    }

    fn current_mic(&mut self) -> Option<DeviceId> {
        self.mic_targets().into_iter().next()
    }

    /// The locked level for a mic, if its lock is on.
    fn saved_mic_level(&self, device: &str) -> Option<f32> {
        let mic = &self.settings.mic;
        if !mic.level_per_device {
            return mic.shared_level;
        }
        let entry = mic.device.priority.iter().find(|e| e.id == device)?;
        entry.level.filter(|_| entry.lock_level)
    }

    fn save_mic_level(&mut self, device: &str, level: f32, lock: bool) {
        let level = level.clamp(0.0, 1.0);
        if !self.settings.mic.level_per_device {
            self.settings.mic.shared_level = lock.then_some(level);
        } else if let Some(entry) = self.mic_entry(device) {
            entry.level = Some(level);
            entry.lock_level = lock;
        }
        self.save();
    }

    /// Finds the mic's entry, adding it at the end of the list if needed.
    fn mic_entry(&mut self, device: &str) -> Option<&mut DeviceEntry> {
        let known = |list: &[DeviceEntry]| list.iter().position(|e| e.id == device);
        if known(&self.settings.mic.device.priority).is_none() {
            let devices = self.backend.devices(Flow::Mic);
            let devices = self.ok("list mics", devices)?;
            let name = devices.into_iter().find(|d| d.id == device)?.name;
            self.settings.mic.device.priority.push(DeviceEntry {
                id: device.into(),
                name,
                ..Default::default()
            });
        }
        let list = &mut self.settings.mic.device.priority;
        known(list).map(|at| &mut list[at])
    }

    pub(crate) fn mic_lock_on(&self) -> bool {
        let mic = &self.settings.mic;
        if mic.level_per_device {
            mic.device.priority.iter().any(|e| e.lock_level)
        } else {
            mic.shared_level.is_some()
        }
    }

    /// Someone else moved a device's level or mute.
    pub(crate) fn level_changed(&mut self, device: &str) {
        let locked = self.saved_mic_level(device).is_some() || self.settings.mic.lock_mute;
        if locked && self.mic_snooze.is_none() && self.mic_targets().iter().any(|d| d == device) {
            self.changed(LockKey::Mic(device.into()));
        }
        if self.settings.advanced.master_device.as_deref() == Some(device) {
            self.changed(LockKey::Master);
        }
    }

    /// A lock that gave up tries again once different apps use the mic.
    pub(crate) fn mic_users_changed(&mut self, device: &str) {
        let key = LockKey::Mic(device.into());
        if !self.guards.get(&key).is_some_and(|g| g.parked()) {
            return;
        }
        let users = self.mic_user_names(device);
        if self.parked_users.get(device) != Some(&users) {
            self.reset_guard(&key);
            self.changed(key);
        }
    }

    fn mic_user_names(&mut self, device: &str) -> Vec<String> {
        let users = self.backend.mic_users(device);
        let mut names: Vec<String> = self
            .ok("list mic users", users)
            .unwrap_or_default()
            .into_iter()
            .map(|u| u.name)
            .collect();
        names.sort();
        names.dedup();
        names
    }

    pub(crate) fn check_mic(&mut self, device: &str, quiet: bool) {
        let key = LockKey::Mic(device.into());
        let contested = self.guards.get(&key).is_some_and(|g| g.contested());
        if self.mic_snooze.is_some() || contested || !self.mic_targets().iter().any(|d| d == device)
        {
            return;
        }
        let state = self.backend.level(device);
        let Some(state) = self.ok("read mic level", state) else {
            return;
        };
        let level = self
            .saved_mic_level(device)
            .filter(|saved| differs(*saved, state.level));
        let mic = &self.settings.mic;
        let mute = (mic.lock_mute && mic.muted != state.muted).then_some(mic.muted);
        if level.is_none() && mute.is_none() {
            return;
        }
        let users = self.mic_user_names(device);
        if quiet {
            if !self.may_apply(&key) {
                return;
            }
        } else if !self.may_revert(&key, WHAT_MIC, &users, LogKind::Mic) {
            if self.guard(&key).parked() {
                self.parked_users.insert(device.into(), users);
            }
            return;
        }
        // While fighting, one log line and one toast already said so.
        let silent = self.guard(&key).fighting();
        let action = if quiet {
            LogAction::Applied
        } else {
            LogAction::PutBack
        };
        let entry = |what: &str, from: String, to: String, time| LogEntry {
            time,
            kind: LogKind::Mic,
            what: what.into(),
            from,
            to,
            action,
            device_id: Some(device.into()),
            process: (!users.is_empty()).then(|| users.join(", ")),
        };
        if let Some(saved) = level {
            let done = self.backend.set_level(device, saved);
            if self.ok("set mic level", done).is_some() && !silent {
                let (from, to) = (percent_text(saved), percent_text(state.level));
                self.log(entry("Mic level", from, to, self.now.wall));
                if !quiet {
                    self.notice(Notice::MicReverted {
                        device: device.into(),
                        saved,
                        found: state.level,
                        users: users.clone(),
                    });
                }
            }
        }
        if let Some(saved) = mute {
            let done = self.backend.set_mute(device, saved);
            if self.ok("set mic mute", done).is_some() && !silent {
                let (from, to) = (mute_word(saved), mute_word(state.muted));
                self.log(entry("Mic mute", from, to, self.now.wall));
                if !quiet {
                    self.notice(Notice::MuteReverted {
                        device: device.into(),
                        saved,
                    });
                }
            }
        }
    }

    pub(crate) fn apply_mics(&mut self) {
        for device in self.mic_targets() {
            self.check_mic(&device, true);
        }
    }

    /// Locks a mic at the level it has now.
    pub(crate) fn lock_current_mic_level(&mut self, device: Option<&str>) {
        let Some(device) = device.map(String::from).or_else(|| self.current_mic()) else {
            return;
        };
        let state = self.backend.level(&device);
        if let Some(state) = self.ok("read mic level", state) {
            self.reset_guard(&LockKey::Mic(device.clone()));
            self.save_mic_level(&device, state.level, true);
        }
    }

    pub(crate) fn mic_command(&mut self, command: &Command) -> bool {
        match command {
            Command::SetMicLevel { device, level } => {
                let Some(device) = device.clone().or_else(|| self.current_mic()) else {
                    return true;
                };
                self.reset_guard(&LockKey::Mic(device.clone()));
                if self.saved_mic_level(&device).is_some() {
                    self.save_mic_level(&device, *level, true);
                }
                let done = self.backend.set_level(&device, level.clamp(0.0, 1.0));
                self.ok("set mic level", done);
            }
            Command::SetMicLock { device, on: true } => {
                self.lock_current_mic_level(device.as_deref());
            }
            Command::SetMicLock { device, on: false } => {
                let device = device.clone().or_else(|| self.current_mic());
                if let Some(device) = device {
                    self.reset_guard(&LockKey::Mic(device.clone()));
                    if self.settings.mic.level_per_device {
                        let list = &mut self.settings.mic.device.priority;
                        for entry in list.iter_mut().filter(|e| e.id == device) {
                            entry.lock_level = false;
                        }
                    } else {
                        self.settings.mic.shared_level = None;
                    }
                    self.save();
                }
            }
            Command::SetMicMode { mode } => {
                self.settings.mic.mode = *mode;
                self.guards.retain(|k, _| !matches!(k, LockKey::Mic(_)));
                self.warnings.retain(|k, _| !matches!(k, LockKey::Mic(_)));
                self.save();
            }
            Command::KeepMicLevel { device, level } => {
                self.reset_guard(&LockKey::Mic(device.clone()));
                let old = self.saved_mic_level(device);
                self.save_mic_level(device, *level, true);
                let done = self.backend.set_level(device, *level);
                self.ok("set mic level", done);
                self.kept(
                    LogKind::Mic,
                    "Mic level",
                    old.map(percent_text),
                    percent_text(*level),
                );
            }
            Command::KeepMute { muted } => {
                self.settings.mic.muted = *muted;
                self.save();
                for device in self.mic_targets() {
                    let done = self.backend.set_mute(&device, *muted);
                    self.ok("set mic mute", done);
                }
                let old = Some(mute_word(!muted));
                self.kept(LogKind::Mic, "Mic mute", old, mute_word(*muted));
            }
            Command::PauseMicLock { minutes } => {
                self.mic_snooze = Some(self.now.mono + minutes * 60_000);
                self.guards.retain(|k, _| !matches!(k, LockKey::Mic(_)));
                self.warnings.retain(|k, _| !matches!(k, LockKey::Mic(_)));
            }
            Command::SetMicOptions {
                lock_mute,
                follow_default,
                level_per_device,
            } => self.set_mic_options(*lock_mute, *follow_default, *level_per_device),
            Command::KeepMaster { percent } => {
                let old = self.settings.advanced.master_percent;
                let percent = (*percent).min(100);
                self.settings.advanced.master_percent = Some(percent);
                self.reset_guard(&LockKey::Master);
                self.save();
                if let Some(device) = self.settings.advanced.master_device.clone() {
                    let done = self.backend.set_level(&device, percent as f32 / 100.0);
                    self.ok("set master volume", done);
                }
                let old = old.map(|p| format!("{p}%"));
                self.kept(LogKind::Other, "Master volume", old, format!("{percent}%"));
            }
            _ => return false,
        }
        true
    }

    fn set_mic_options(
        &mut self,
        lock_mute: Option<bool>,
        follow_default: Option<bool>,
        level_per_device: Option<bool>,
    ) {
        let current = self.current_mic();
        if let Some(on) = lock_mute {
            if let (true, Some(device)) = (on, &current) {
                let state = self.backend.level(device);
                if let Some(state) = self.ok("read mic mute", state) {
                    self.settings.mic.muted = state.muted;
                }
            }
            self.settings.mic.lock_mute = on;
        }
        if let Some(on) = follow_default {
            self.settings.mic.follow_default = on;
            self.settings.mic.fixed_device = if on { None } else { current.clone() };
        }
        if let Some(on) = level_per_device {
            // Carry the level that is locked now across to the other way of
            // storing it, so switching never unlocks the mic.
            let saved = current.as_deref().and_then(|d| self.saved_mic_level(d));
            self.settings.mic.level_per_device = on;
            self.settings.mic.shared_level = if on { None } else { saved };
            if let (true, Some(device), Some(level)) = (on, &current, saved) {
                self.save_mic_level(device, level, true);
            }
        }
        self.save();
    }

    pub(crate) fn kept(&mut self, kind: LogKind, what: &str, from: Option<String>, to: String) {
        self.log(LogEntry {
            time: self.now.wall,
            kind,
            what: what.into(),
            from: from.unwrap_or_default(),
            to,
            action: LogAction::Kept,
            device_id: None,
            process: None,
        });
    }

    pub(crate) fn mic_view(&mut self) -> Option<MicLevelView> {
        let device = self.current_mic()?;
        let state = self.backend.level(&device);
        let state = self.ok("read mic level", state)?;
        Some(MicLevelView {
            level: state.level,
            muted: state.muted,
            locked: self.saved_mic_level(&device).is_some(),
            mode: self.settings.mic.mode,
            warning: self.warning(&LockKey::Mic(device.clone())),
            device,
        })
    }

    // ---- master volume ------------------------------------------------

    /// Called after the advanced settings change.
    pub(crate) fn remember_master_level(&mut self) {
        self.reset_guard(&LockKey::Master);
        let advanced = &mut self.settings.advanced;
        if !advanced.lock_master_volume {
            advanced.master_percent = None;
            advanced.master_device = None;
            return;
        }
        if advanced.master_percent.is_some() && advanced.master_device.is_some() {
            return;
        }
        let device = self.backend.default_device(Flow::Output, Role::Console);
        let Some(Some(device)) = self.ok("read default output", device) else {
            return;
        };
        let state = self.backend.level(&device);
        if let Some(state) = self.ok("read master volume", state) {
            self.settings.advanced.master_percent = Some(percent(state.level));
            self.settings.advanced.master_device = Some(device);
        }
    }

    pub(crate) fn check_master(&mut self, quiet: bool) {
        let guard = self.guards.get(&LockKey::Master);
        if guard.is_some_and(|g| g.contested()) {
            return;
        }
        let advanced = &self.settings.advanced;
        let (Some(saved), Some(device)) = (advanced.master_percent, advanced.master_device.clone())
        else {
            return;
        };
        let current = self.backend.default_device(Flow::Output, Role::Console);
        if self.ok("read default output", current).flatten().as_ref() != Some(&device) {
            return;
        }
        let state = self.backend.level(&device);
        let Some(state) = self.ok("read master volume", state) else {
            return;
        };
        let saved = saved as f32 / 100.0;
        if !differs(saved, state.level) {
            return;
        }
        let allowed = if quiet {
            self.may_apply(&LockKey::Master)
        } else {
            self.may_revert(&LockKey::Master, WHAT_MASTER, &[], LogKind::Other)
        };
        if !allowed {
            return;
        }
        let done = self.backend.set_level(&device, saved);
        if self.ok("set master volume", done).is_none() {
            return;
        }
        self.log(LogEntry {
            time: self.now.wall,
            kind: LogKind::Other,
            what: "Master volume".into(),
            from: percent_text(saved),
            to: percent_text(state.level),
            action: if quiet {
                LogAction::Applied
            } else {
                LogAction::PutBack
            },
            device_id: Some(device),
            process: None,
        });
        if !quiet {
            self.notice(Notice::MasterReverted {
                saved,
                found: state.level,
            });
        }
    }

    pub(crate) fn apply_master(&mut self) {
        self.check_master(true);
    }
}
