//! Per-app volume locks.
//!
//! Windows keeps a volume per audio session. One app can have many sessions,
//! on several devices, so a rule names an app and the devices it covers, and
//! every matching session is held at the rule's volume.

use crate::activity::{LogAction, LogEntry, LogKind};
use crate::command::Command;
use crate::engine::Engine;
use crate::mic::percent_text;
use crate::notify::Notice;
use crate::settings::{AllDevices, AppMatch, AppRule, DeviceScope};
use crate::state::{AppView, RuleView};
use crate::types::*;

/// How long a drop in volume is left alone while another app uses the mic.
const DUCKING_MS: u64 = 30_000;
const SYSTEM_KEY: &str = "system";

/// Identifies an app in commands. The same for all its processes.
pub(crate) fn app_key(app: &AppIdentity) -> Option<String> {
    if app.system_sounds {
        return Some(SYSTEM_KEY.into());
    }
    if let Some(family) = &app.package_family {
        return Some(format!("pkg:{}", family.to_lowercase()));
    }
    app.exe_path.as_ref().map(|path| path.to_lowercase())
}

fn match_for(app: &AppIdentity) -> AppMatch {
    if app.system_sounds {
        return AppMatch {
            system_sounds: true,
            ..Default::default()
        };
    }
    AppMatch {
        exe_path: app.exe_path.clone(),
        exe_name: app.exe_name().map(String::from),
        package_family: app.package_family.clone(),
        system_sounds: false,
    }
}

/// An app can have one rule for all devices and one for each single device,
/// so the key says which.
pub(crate) fn rule_key(rule: &AppRule) -> String {
    let m = &rule.matches;
    let base = if m.system_sounds {
        SYSTEM_KEY.into()
    } else if let Some(family) = &m.package_family {
        format!("pkg:{}", family.to_lowercase())
    } else {
        let name = m.exe_path.as_ref().or(m.exe_name.as_ref());
        name.map(|n| n.to_lowercase()).unwrap_or_default()
    };
    match &rule.devices {
        DeviceScope::All(_) => base,
        DeviceScope::Only(ids) => format!("{base}|{}", ids.join("|")),
    }
}

fn same(a: Option<&str>, b: Option<&str>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b))
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    /// Same exe name in another folder: an update may have moved it.
    Name,
    Exact,
}

fn fit(rule: &AppMatch, app: &AppIdentity) -> Option<Fit> {
    if rule.system_sounds || app.system_sounds {
        return (rule.system_sounds && app.system_sounds).then_some(Fit::Exact);
    }
    if rule.package_family.is_some() || app.package_family.is_some() {
        let packages = (
            rule.package_family.as_deref(),
            app.package_family.as_deref(),
        );
        return same(packages.0, packages.1).then_some(Fit::Exact);
    }
    if same(rule.exe_path.as_deref(), app.exe_path.as_deref()) {
        return Some(Fit::Exact);
    }
    let name = rule.exe_name.as_deref();
    let name = name.or(rule.exe_path.as_deref().map(file_name));
    same(name, app.exe_name()).then_some(Fit::Name)
}

impl Engine {
    fn ignored(&self, app: &AppIdentity) -> bool {
        let key = app_key(app);
        self.settings.ignored_apps.iter().any(|i| {
            let ignored = Some(i.as_str());
            same(ignored, app.exe_name()) || same(ignored, key.as_deref())
        })
    }

    /// The rule that decides a session's volume.
    fn rule_for(&self, app: &AppIdentity, device: &str, all: &[SessionInfo]) -> Option<&AppRule> {
        if self.settings.apps.is_empty() || self.ignored(app) {
            return None;
        }
        let rules = self.settings.apps.iter();
        let fitting = rules.filter_map(|r| Some((fit(&r.matches, app)?, r)));
        // Two different apps can share an exe name. If the one the rule was
        // made for is running, it is not this one.
        let fitting = fitting.filter(|(how, rule)| {
            *how == Fit::Exact
                || !all
                    .iter()
                    .any(|s| fit(&rule.matches, &s.app) == Some(Fit::Exact))
        });
        fitting
            .filter(|(_, rule)| rule.devices.includes(device))
            // A rule for this one device beats the rule for all of them.
            .max_by_key(|(how, r)| (*how, matches!(r.devices, DeviceScope::Only(_))))
            .map(|(_, rule)| rule)
    }

    fn all_sessions(&mut self) -> Option<Vec<SessionInfo>> {
        let sessions = self.backend.sessions();
        self.ok("list app sessions", sessions)
    }

    /// Sessions whose volume this rule decides.
    fn sessions_of<'a>(&self, key: &str, all: &'a [SessionInfo]) -> Vec<&'a SessionInfo> {
        all.iter()
            .filter(|s| {
                let rule = self.rule_for(&s.app, &s.device, all);
                rule.is_some_and(|r| rule_key(r) == key)
            })
            .collect()
    }

    // ---- events -------------------------------------------------------

    /// A session appeared or ended. New ones get their saved volume at once.
    pub(crate) fn sessions_changed(&mut self) {
        // While paused nothing is marked as seen, so `apply_apps` does the
        // work when the pause ends.
        if !self.active() || self.settings.apps.is_empty() {
            return;
        }
        let Some(all) = self.all_sessions() else {
            return;
        };
        let mut keys = Vec::new();
        for session in &all {
            if self.known_sessions.contains(&session.id) {
                continue;
            }
            if let Some(rule) = self.rule_for(&session.app, &session.device, &all) {
                let key = rule_key(rule);
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        let known = std::mem::take(&mut self.known_sessions);
        for key in keys {
            self.apply_rule(&key, &all, |s| !known.contains(&s.id));
        }
        self.known_sessions = all.into_iter().map(|s| s.id).collect();
    }

    /// Someone else moved an app's volume.
    pub(crate) fn session_volume_changed(&mut self, session: &str) {
        if self.settings.apps.is_empty() {
            return;
        }
        let Some(all) = self.all_sessions() else {
            return;
        };
        let Some(found) = all.iter().find(|s| s.id == session) else {
            return;
        };
        if let Some(rule) = self.rule_for(&found.app, &found.device, &all) {
            let key = rule_key(rule);
            self.changed(LockKey::App(key));
        }
    }

    /// Restores apps that were still turned down when their time ran out.
    pub(crate) fn tick_ducking(&mut self) {
        let now = self.now.mono;
        let over = self.ducked.iter().filter(|(_, until)| now >= **until);
        for key in over.map(|(key, _)| key.clone()).collect::<Vec<_>>() {
            self.ducked.remove(&key);
            self.correct_app(&key, false);
        }
    }

    // ---- corrections --------------------------------------------------

    /// Quietly sets the sessions of one rule that `pick` selects.
    fn apply_rule(&mut self, key: &str, all: &[SessionInfo], pick: impl Fn(&SessionInfo) -> bool) {
        let Some(rule) = self.rule_mut(key) else {
            return;
        };
        let (name, volume) = (rule.name.clone(), rule.volume);
        let mut first = None;
        for session in self.sessions_of(key, all) {
            if pick(session) && differs(volume, session.volume) {
                let done = self.backend.set_session_volume(&session.id, volume);
                if self.ok("set app volume", done).is_some() {
                    first.get_or_insert(session);
                }
            }
        }
        if let Some(session) = first {
            self.log_app(&name, volume, session, LogAction::Applied);
        }
    }

    fn log_app(&mut self, name: &str, volume: f32, session: &SessionInfo, action: LogAction) {
        self.log(LogEntry {
            time: self.now.wall,
            kind: LogKind::App,
            what: format!("{name} volume"),
            from: percent_text(volume),
            to: percent_text(session.volume),
            action,
            device_id: Some(session.device.clone()),
            process: session.app.exe_name().map(String::from),
        });
    }

    pub(crate) fn check_app(&mut self, key: &str, quiet: bool) {
        if quiet {
            if let Some(all) = self.all_sessions() {
                self.apply_rule(key, &all, |_| true);
            }
        } else {
            self.correct_app(key, self.settings.advanced.allow_ducking);
        }
    }

    fn correct_app(&mut self, key: &str, allow_ducking: bool) {
        let lock = LockKey::App(key.into());
        if self.guards.get(&lock).is_some_and(|g| g.contested()) {
            return;
        }
        let Some(rule) = self.rule_mut(key) else {
            return;
        };
        let (name, volume) = (rule.name.clone(), rule.volume);
        let Some(all) = self.all_sessions() else {
            return;
        };
        let moved: Vec<&SessionInfo> = self
            .sessions_of(key, &all)
            .into_iter()
            .filter(|s| differs(volume, s.volume))
            .collect();
        let Some(first) = moved.first() else {
            // It came back on its own.
            self.ducked.remove(key);
            return;
        };
        let turned_down = moved.iter().all(|s| s.volume < volume);
        if allow_ducking && turned_down && self.mic_used_by_another(&first.app) {
            let until = self.now.mono + DUCKING_MS;
            self.ducked.entry(key.into()).or_insert(until);
            return;
        }
        self.ducked.remove(key);
        let what = format!("{name}'s volume");
        if !self.may_revert(&lock, &what, &[], LogKind::App) {
            return;
        }
        let mut done = false;
        for session in &moved {
            let result = self.backend.set_session_volume(&session.id, volume);
            done |= self.ok("set app volume", result).is_some();
        }
        // While fighting, one log line and one toast already said so.
        if done && !self.guard(&lock).fighting() {
            self.log_app(&name, volume, first, LogAction::PutBack);
            self.notice(Notice::AppReverted {
                app: key.into(),
                name,
                saved: volume,
                found: first.volume,
            });
        }
    }

    fn mic_used_by_another(&mut self, app: &AppIdentity) -> bool {
        let own = app_key(app);
        let mut seen = Vec::new();
        for role in [Role::Console, Role::Communications] {
            let mic = self.backend.default_device(Flow::Mic, role);
            let Some(Some(mic)) = self.ok("read default mic", mic) else {
                continue;
            };
            if seen.contains(&mic) {
                continue;
            }
            let users = self.backend.mic_users(&mic);
            let users = self.ok("list mic users", users).unwrap_or_default();
            if users.iter().any(|u| app_key(&u.app) != own) {
                return true;
            }
            seen.push(mic);
        }
        false
    }

    /// Puts every locked app at its volume, without notifications.
    pub(crate) fn apply_apps(&mut self) {
        if self.settings.apps.is_empty() {
            return;
        }
        let Some(all) = self.all_sessions() else {
            return;
        };
        for key in self.settings.apps.iter().map(rule_key).collect::<Vec<_>>() {
            self.apply_rule(&key, &all, |_| true);
        }
        self.known_sessions = all.into_iter().map(|s| s.id).collect();
    }

    // ---- rules and commands -------------------------------------------

    pub(crate) fn rule_mut(&mut self, key: &str) -> Option<&mut AppRule> {
        self.settings.apps.iter_mut().find(|r| rule_key(r) == key)
    }

    pub(crate) fn app_mode(&self, key: &str) -> LockMode {
        let rule = self.settings.apps.iter().find(|r| rule_key(r) == key);
        rule.map(|r| r.mode).unwrap_or_default()
    }

    fn forget_app(&mut self, key: &str) {
        self.reset_guard(&LockKey::App(key.into()));
        self.ducked.remove(key);
    }

    fn default_output(&mut self) -> Option<DeviceId> {
        let device = self.backend.default_device(Flow::Output, Role::Console);
        self.ok("read default output", device).flatten()
    }

    /// The sessions on the default output behind a row in the flyout. `key`
    /// is a rule's key, or the app's own key when it has no rule.
    fn row_sessions(&self, key: &str, output: &str, all: &[SessionInfo]) -> Vec<SessionInfo> {
        let here = all.iter().filter(|s| s.device == output);
        here.filter(|s| self.row_key(s, all).as_deref() == Some(key))
            .cloned()
            .collect()
    }

    fn row_key(&self, session: &SessionInfo, all: &[SessionInfo]) -> Option<String> {
        match self.rule_for(&session.app, &session.device, all) {
            Some(rule) => Some(rule_key(rule)),
            None => app_key(&session.app),
        }
    }

    pub(crate) fn app_command(&mut self, command: &Command) -> bool {
        match command {
            Command::SetAppVolume { app, volume } => self.set_app_volume(app, *volume),
            Command::SetAppLock { app, on: true } => self.lock_app(app),
            Command::SetAppLock { app, on: false } => {
                self.forget_app(app);
                self.settings.apps.retain(|r| rule_key(r) != *app);
                self.save();
            }
            Command::SetAppMode { app, mode } => {
                self.forget_app(app);
                if let Some(rule) = self.rule_mut(app) {
                    rule.mode = *mode;
                    self.save();
                }
            }
            Command::SetAppDevices { app, devices } => {
                if *devices == DeviceScope::Only(vec![]) {
                    return true;
                }
                self.forget_app(app);
                let Some(rule) = self.rule_mut(app) else {
                    return true;
                };
                let mut rule = rule.clone();
                self.settings.apps.retain(|r| rule_key(r) != *app);
                rule.devices = devices.clone();
                self.add_rule(rule);
            }
            Command::KeepAppVolume { app, volume } => {
                let Some(rule) = self.rule_mut(app) else {
                    return true;
                };
                let (old, what) = (rule.volume, format!("{} volume", rule.name));
                self.set_app_volume(app, *volume);
                let (old, new) = (Some(percent_text(old)), percent_text(*volume));
                self.kept(LogKind::App, &what, old, new);
            }
            Command::AddAppRule {
                matches,
                name,
                volume,
            } => {
                if *matches != AppMatch::default() {
                    self.add_rule(AppRule {
                        matches: matches.clone(),
                        name: name.clone(),
                        volume: volume.clamp(0.0, 1.0),
                        devices: DeviceScope::default(),
                        mode: LockMode::Normal,
                    });
                }
            }
            Command::SetIgnoredApps { apps } => {
                self.settings.ignored_apps.clone_from(apps);
                self.guards.retain(|k, _| !matches!(k, LockKey::App(_)));
                self.warnings.retain(|k, _| !matches!(k, LockKey::App(_)));
                self.ducked.clear();
                self.save();
            }
            _ => return false,
        }
        true
    }

    /// Adds a rule, replacing one for the same app and devices, and applies it.
    fn add_rule(&mut self, rule: AppRule) {
        let key = rule_key(&rule);
        self.forget_app(&key);
        self.settings.apps.retain(|r| rule_key(r) != key);
        self.settings.apps.push(rule);
        self.save();
        if self.active() {
            self.check_app(&key, true);
        }
    }

    /// The flyout's slider. Moves the app and its lock together.
    fn set_app_volume(&mut self, key: &str, volume: f32) {
        let volume = volume.clamp(0.0, 1.0);
        self.forget_app(key);
        let Some(all) = self.all_sessions() else {
            return;
        };
        if let Some(rule) = self.rule_mut(key) {
            rule.volume = volume;
            self.save();
            for session in self.sessions_of(key, &all) {
                let done = self.backend.set_session_volume(&session.id, volume);
                self.ok("set app volume", done);
            }
            return;
        }
        let Some(output) = self.default_output() else {
            return;
        };
        for session in self.row_sessions(key, &output, &all) {
            let done = self.backend.set_session_volume(&session.id, volume);
            self.ok("set app volume", done);
        }
    }

    /// Saves the volume an app has now.
    fn lock_app(&mut self, key: &str) {
        let Some(output) = self.default_output() else {
            return;
        };
        let Some(all) = self.all_sessions() else {
            return;
        };
        let Some(session) = self.row_sessions(key, &output, &all).into_iter().next() else {
            return;
        };
        if self.ignored(&session.app) {
            return;
        }
        if let Some(rule) = self.rule_mut(key) {
            rule.volume = session.volume;
            self.save();
            return;
        }
        // A rule for another device means the user wants this app at different
        // volumes, so a new one covers only this device.
        let rules = &self.settings.apps;
        let elsewhere = rules
            .iter()
            .any(|r| fit(&r.matches, &session.app) == Some(Fit::Exact));
        self.add_rule(AppRule {
            matches: match_for(&session.app),
            name: session.name,
            volume: session.volume,
            devices: if elsewhere {
                DeviceScope::Only(vec![output])
            } else {
                DeviceScope::All(AllDevices::All)
            },
            mode: LockMode::Normal,
        });
    }

    // ---- what the UI shows --------------------------------------------

    /// Apps on the default output, then locked apps that aren't running.
    pub(crate) fn app_views(&mut self) -> Vec<AppView> {
        let Some(output) = self.default_output() else {
            return Vec::new();
        };
        let all = self.all_sessions().unwrap_or_default();
        let mut views: Vec<AppView> = Vec::new();
        for session in all.iter().filter(|s| s.device == output) {
            if self.ignored(&session.app) {
                continue;
            }
            let Some(key) = self.row_key(session, &all) else {
                continue;
            };
            if views.iter().any(|v| v.app == key) {
                continue;
            }
            let rule = self.rule_for(&session.app, &output, &all);
            views.push(AppView {
                name: rule.map_or(&session.name, |r| &r.name).clone(),
                exe_path: session.app.exe_path.clone(),
                volume: session.volume,
                locked: rule.is_some(),
                running: true,
                mode: rule.map(|r| r.mode).unwrap_or_default(),
                warning: self.warning(&LockKey::App(key.clone())),
                app: key,
            });
        }
        views.sort_by_key(|v| v.name.to_lowercase());
        let mut closed = Vec::new();
        for rule in self
            .settings
            .apps
            .iter()
            .filter(|r| r.devices.includes(&output))
        {
            let key = rule_key(rule);
            if !views.iter().any(|v| v.app == key) {
                closed.push(AppView {
                    app: key,
                    name: rule.name.clone(),
                    exe_path: rule.matches.exe_path.clone(),
                    volume: rule.volume,
                    locked: true,
                    running: false,
                    mode: rule.mode,
                    warning: None,
                });
            }
        }
        closed.sort_by_key(|v| v.name.to_lowercase());
        views.extend(closed);
        views
    }

    pub(crate) fn rule_views(&self) -> Vec<RuleView> {
        let rules = self.settings.apps.iter();
        rules
            .map(|r| RuleView {
                app: rule_key(r),
                name: r.name.clone(),
                exe_path: r.matches.exe_path.clone(),
                volume: r.volume,
                devices: r.devices.clone(),
                mode: r.mode,
            })
            .collect()
    }
}
