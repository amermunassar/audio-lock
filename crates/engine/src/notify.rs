//! Decides which changes become toasts, and what they say.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::command::Command;
use crate::settings::NotifyLevel;
use crate::text::{count, join_names};
use crate::types::*;

const RATE_LIMIT_MS: u64 = 5 * 60_000;
/// While toasts are held back, how often to look whether the game has closed.
/// This timer only exists while something is held.
const HELD_RECHECK_MS: u64 = 30_000;
/// Local hour of the daily summary.
const SUMMARY_HOUR: i64 = 18;

#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    MicReverted {
        device: DeviceId,
        saved: f32,
        found: f32,
        users: Vec<String>,
    },
    MuteReverted {
        device: DeviceId,
        saved: bool,
    },
    DeviceReverted {
        flow: Flow,
        name: String,
        other_id: DeviceId,
        other_name: String,
    },
    AppReverted {
        app: String,
        name: String,
        saved: f32,
        found: f32,
    },
    MasterReverted {
        saved: f32,
        found: f32,
    },
    Contested {
        lock: LockKey,
        /// What is being moved, such as "your mic level".
        what: String,
        culprits: Vec<String>,
        fighting: bool,
    },
    PreferredMissing {
        flow: Flow,
        wanted: String,
        using: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToastButton {
    pub label: String,
    /// `None` only closes the toast.
    pub command: Option<Command>,
}

impl ToastButton {
    fn new(label: impl Into<String>, command: Command) -> Self {
        Self {
            label: label.into(),
            command: Some(command),
        }
    }

    fn ok() -> Self {
        Self {
            label: "OK".into(),
            command: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Toast {
    pub text: String,
    pub buttons: Vec<ToastButton>,
}

impl Notice {
    fn lock(&self) -> LockKey {
        match self {
            Self::MicReverted { device, .. } | Self::MuteReverted { device, .. } => {
                LockKey::Mic(device.clone())
            }
            Self::DeviceReverted { flow, .. } | Self::PreferredMissing { flow, .. } => {
                LockKey::Device(*flow)
            }
            Self::AppReverted { app, .. } => LockKey::App(app.clone()),
            Self::MasterReverted { .. } => LockKey::Master,
            Self::Contested { lock, .. } => lock.clone(),
        }
    }

    /// Reverts are rate limited together. A contested or missing-device notice
    /// says something new, so an earlier revert toast must not swallow it.
    fn kind(&self) -> u8 {
        match self {
            Self::Contested { .. } => 1,
            Self::PreferredMissing { .. } => 2,
            _ => 0,
        }
    }

    pub fn toast(&self) -> Toast {
        let keep = |found: f32| format!("Keep {}% instead", percent(found));
        let (text, action) = match self {
            Self::MicReverted {
                device,
                saved,
                found,
                users,
            } => {
                let cause = match users.as_slice() {
                    [] => String::new(),
                    [one] => format!(" while {one} was using the mic"),
                    many => format!(" while {} were using the mic", join_names(many)),
                };
                let text = format!(
                    "Mic level put back to {}%. It was changed to {}%{cause}.",
                    percent(*saved),
                    percent(*found)
                );
                let command = Command::KeepMicLevel {
                    device: device.clone(),
                    level: *found,
                };
                (text, ToastButton::new(keep(*found), command))
            }
            Self::MuteReverted { saved, .. } => {
                let (now, other) = if *saved {
                    ("muted", "Keep it unmuted")
                } else {
                    ("unmuted", "Keep it muted")
                };
                let command = Command::KeepMute { muted: !saved };
                (
                    format!("Your mic was {now} again."),
                    ToastButton::new(other, command),
                )
            }
            Self::DeviceReverted {
                flow,
                name,
                other_id,
                other_name,
            } => {
                let command = Command::UseForNow {
                    flow: *flow,
                    id: other_id.clone(),
                };
                (
                    format!("Switched back to {name}."),
                    ToastButton::new(format!("Use {other_name} for now"), command),
                )
            }
            Self::AppReverted {
                app,
                name,
                saved,
                found,
            } => {
                let command = Command::KeepAppVolume {
                    app: app.clone(),
                    volume: *found,
                };
                (
                    format!("{name} put back to {}%.", percent(*saved)),
                    ToastButton::new(keep(*found), command),
                )
            }
            Self::MasterReverted { saved, found } => {
                let command = Command::KeepMaster {
                    percent: percent(*found),
                };
                (
                    format!("Master volume put back to {}%.", percent(*saved)),
                    ToastButton::new(keep(*found), command),
                )
            }
            Self::Contested {
                lock,
                what,
                culprits,
                fighting,
            } => return contested_toast(lock, what, culprits, *fighting),
            Self::PreferredMissing { wanted, using, .. } => {
                return plain(format!(
                    "{wanted} isn't connected. Using {using} until it's back."
                ))
            }
        };
        Toast {
            text,
            buttons: vec![action, ToastButton::ok()],
        }
    }
}

fn contested_toast(lock: &LockKey, what: &str, culprits: &[String], fighting: bool) -> Toast {
    let mut text = match culprits {
        [] => format!("Something keeps changing {what}."),
        [app] => format!("{app} keeps changing {what}."),
        many => format!("{} keep changing {what}.", join_names(many)),
    };
    let mut buttons = Vec::new();
    if let LockKey::Mic(_) = lock {
        let whose = match culprits {
            [app] => format!("{app}'s"),
            _ => "the app's".into(),
        };
        text += &format!(" Turn off automatic mic adjustment in {whose} audio settings.");
        buttons.push(ToastButton::new(
            "Pause mic lock for 1 hour",
            Command::PauseMicLock { minutes: 60 },
        ));
    }
    if matches!(lock, LockKey::Mic(_) | LockKey::App(_)) && !fighting {
        let command = Command::KeepFighting { lock: lock.clone() };
        buttons.push(ToastButton::new("Keep fighting", command));
    }
    buttons.push(ToastButton::ok());
    Toast { text, buttons }
}

fn plain(text: String) -> Toast {
    Toast {
        text,
        buttons: Vec::new(),
    }
}

#[derive(Default)]
pub struct Notifier {
    last_shown: HashMap<(LockKey, u8), u64>,
    held: usize,
    recheck: Option<u64>,
    daily: usize,
    daily_due: Option<u64>,
}

impl Notifier {
    /// `quiet` is true while a full-screen app is in front.
    pub fn push(
        &mut self,
        notice: &Notice,
        now: &Now,
        level: NotifyLevel,
        quiet: bool,
    ) -> Option<Toast> {
        match level {
            NotifyLevel::Silent => None,
            NotifyLevel::Daily => {
                self.daily += 1;
                self.daily_due.get_or_insert(now.mono + until_summary(now));
                None
            }
            NotifyLevel::Every if quiet => {
                self.held += 1;
                self.recheck.get_or_insert(now.mono + HELD_RECHECK_MS);
                None
            }
            NotifyLevel::Every => {
                let key = (notice.lock(), notice.kind());
                let last = self.last_shown.get(&key);
                if last.is_some_and(|last| now.mono < last + RATE_LIMIT_MS) {
                    return None;
                }
                self.last_shown.insert(key, now.mono);
                Some(notice.toast())
            }
        }
    }

    pub fn next_deadline(&self) -> Option<u64> {
        [self.recheck, self.daily_due].into_iter().flatten().min()
    }

    pub fn tick(&mut self, now: &Now, quiet: impl FnOnce() -> bool) -> Vec<Toast> {
        let mut toasts = Vec::new();
        if self.recheck.is_some_and(|due| now.mono >= due) {
            if quiet() {
                self.recheck = Some(now.mono + HELD_RECHECK_MS);
            } else {
                self.recheck = None;
                let changes = count(std::mem::take(&mut self.held), "change", "changes");
                toasts.push(plain(format!("{changes} blocked while you were playing.")));
            }
        }
        if self.daily_due.is_some_and(|due| now.mono >= due) {
            self.daily_due = None;
            let changes = count(std::mem::take(&mut self.daily), "change", "changes");
            toasts.push(plain(format!("Audio Lock blocked {changes} today.")));
        }
        toasts
    }
}

fn until_summary(now: &Now) -> u64 {
    const DAY: i64 = 86_400_000;
    let time_of_day = (now.wall + now.local_offset).rem_euclid(DAY);
    (SUMMARY_HOUR * 3_600_000 - time_of_day).rem_euclid(DAY) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(mono: u64) -> Now {
        Now {
            mono,
            wall: mono as i64,
            local_offset: 0,
        }
    }

    fn mic(device: &str, users: &[&str]) -> Notice {
        Notice::MicReverted {
            device: device.into(),
            saved: 0.8,
            found: 0.43,
            users: users.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn text_matches_the_spec() {
        let t = mic("m", &["Zoom"]).toast();
        assert_eq!(
            t.text,
            "Mic level put back to 80%. It was changed to 43% while Zoom was using the mic."
        );
        assert_eq!(t.buttons[0].label, "Keep 43% instead");
        assert_eq!(t.buttons[1].label, "OK");

        let t = Notice::Contested {
            lock: LockKey::Mic("m".into()),
            what: "your mic level".into(),
            culprits: vec!["Zoom".into()],
            fighting: false,
        }
        .toast();
        assert_eq!(
            t.text,
            "Zoom keeps changing your mic level. Turn off automatic mic adjustment in Zoom's audio settings."
        );
        let labels: Vec<_> = t.buttons.iter().map(|b| b.label.as_str()).collect();
        assert_eq!(labels, ["Pause mic lock for 1 hour", "Keep fighting", "OK"]);

        let t = Notice::PreferredMissing {
            flow: Flow::Output,
            wanted: "HyperX Cloud II".into(),
            using: "Speakers".into(),
        }
        .toast();
        assert_eq!(
            t.text,
            "HyperX Cloud II isn't connected. Using Speakers until it's back."
        );
        assert!(t.buttons.is_empty());
    }

    #[test]
    fn one_toast_per_lock_per_five_minutes() {
        let mut n = Notifier::default();
        let mut push = |device, t| {
            n.push(&mic(device, &[]), &at(t), NotifyLevel::Every, false)
                .is_some()
        };
        assert!(push("a", 0));
        assert!(!push("a", 299_999));
        assert!(push("b", 1_000));
        assert!(push("a", 300_000));
    }

    #[test]
    fn games_hold_toasts_and_get_one_summary() {
        let mut n = Notifier::default();
        for t in 0..3 {
            let shown = n.push(&mic("a", &[]), &at(t), NotifyLevel::Every, true);
            assert!(shown.is_none());
        }
        assert_eq!(n.next_deadline(), Some(30_000));
        assert!(n.tick(&at(30_000), || true).is_empty());
        let toasts = n.tick(&at(60_000), || false);
        assert_eq!(toasts.len(), 1);
        assert_eq!(toasts[0].text, "3 changes blocked while you were playing.");
        assert_eq!(n.next_deadline(), None);
    }

    #[test]
    fn daily_and_silent_levels() {
        let mut n = Notifier::default();
        n.push(&mic("a", &[]), &at(5), NotifyLevel::Silent, false);
        assert_eq!(n.next_deadline(), None);
        n.push(&mic("a", &[]), &at(0), NotifyLevel::Daily, false);
        let six_pm = 18 * 3_600_000;
        assert_eq!(n.next_deadline(), Some(six_pm));
        let toasts = n.tick(&at(six_pm), || false);
        assert_eq!(toasts[0].text, "Audio Lock blocked 1 change today.");
    }
}
