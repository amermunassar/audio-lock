//! Default device priority lock: the highest-ranked connected device is always
//! the default, separately for output and mic.

use std::collections::{BTreeSet, HashSet};

use crate::activity::{LogAction, LogEntry, LogKind};
use crate::backend::BackendError;
use crate::command::Command;
use crate::engine::Engine;
use crate::notify::Notice;
use crate::settings::{DeviceEntry, DeviceScope};
use crate::state::{DeviceView, FlowView};
use crate::types::*;

#[derive(Default)]
pub struct FlowRuntime {
    /// (first event, when to look). Windows fires several in a row.
    settling: Option<(u64, u64)>,
    /// The device the lock last wanted. If it is still wanted and no longer
    /// the default, something took the default away.
    last_best: Option<DeviceId>,
    connected: BTreeSet<DeviceId>,
    /// "Use Speakers for now": everything connected at that moment. The lock
    /// rests until that changes.
    hold: Option<BTreeSet<DeviceId>>,
    /// Devices seen connected next to a saved device of the same name, so
    /// known not to be that device on another USB port.
    twins: HashSet<DeviceId>,
}

impl FlowRuntime {
    pub(crate) fn deadline(&self) -> Option<u64> {
        self.settling.map(|(_, due)| due)
    }

    pub(crate) fn cancel_settling(&mut self) {
        self.settling = None;
    }
}

/// For "Zoom keeps changing ...".
fn yours(flow: Flow) -> &'static str {
    match flow {
        Flow::Output => "your default output",
        Flow::Mic => "your default mic",
    }
}

/// For the activity log.
fn title(flow: Flow) -> &'static str {
    match flow {
        Flow::Output => "Default output",
        Flow::Mic => "Default mic",
    }
}

/// Windows renames a device moved to another USB port from
/// `Headphones (Cloud II)` to `Headphones (2- Cloud II)`.
fn plain_name(name: &str) -> String {
    let Some((before, inside)) = name.split_once('(') else {
        return name.into();
    };
    let rest = inside.trim_start_matches(|c: char| c.is_ascii_digit());
    match rest.strip_prefix("- ") {
        Some(plain) if rest.len() < inside.len() => format!("{before}({plain}"),
        _ => name.into(),
    }
}

/// Connected devices that could be `entry` under a new ID. Empty when Windows
/// still knows the saved device in a state other than "gone".
fn candidates<'a>(
    entry: &DeviceEntry,
    list: &[DeviceEntry],
    devices: &'a [DeviceInfo],
) -> Vec<&'a DeviceInfo> {
    let old = devices.iter().find(|d| d.id == entry.id);
    if old.is_some_and(|d| d.state != DeviceState::NotPresent) {
        return Vec::new();
    }
    let name = plain_name(&entry.name);
    devices
        .iter()
        .filter(|d| d.connected() && plain_name(&d.name) == name)
        .filter(|d| list.iter().all(|e| e.id != d.id))
        .collect()
}

impl Engine {
    fn flow(&mut self, flow: Flow) -> &mut FlowRuntime {
        self.flows.entry(flow).or_default()
    }

    pub(crate) fn devices_changed(&mut self) {
        let wait = self.settings.advanced.device_settle_ms;
        let now = self.now.mono;
        for flow in Flow::ALL {
            let settling = &mut self.flow(flow).settling;
            let first = settling.map_or(now, |(first, _)| first);
            *settling = Some((first, (now + wait).min(first + 4 * wait)));
        }
    }

    pub(crate) fn tick_devices(&mut self) {
        let now = self.now.mono;
        let mut any = false;
        for flow in Flow::ALL {
            if self.flow(flow).deadline().is_some_and(|due| now >= due) {
                self.flow(flow).settling = None;
                self.evaluate_flow(flow, false);
                any = true;
            }
        }
        if any && self.active() {
            // A different default brings its own saved levels.
            self.apply_mics();
            self.apply_master();
            // Apps on a device that just appeared are new sessions.
            self.sessions_changed();
        }
    }

    fn list_devices(&mut self, flow: Flow) -> Option<Vec<DeviceInfo>> {
        let devices = self.backend.devices(flow);
        self.ok("list devices", devices)
    }

    fn default_for(&mut self, flow: Flow, role: Role) -> Option<DeviceId> {
        let current = self.backend.default_device(flow, role);
        self.ok("read default device", current).flatten()
    }

    /// Makes the highest-ranked connected device the default if it isn't.
    pub(crate) fn evaluate_flow(&mut self, flow: Flow, quiet: bool) {
        let Some(devices) = self.list_devices(flow) else {
            return;
        };
        self.follow_moved_devices(flow, &devices);
        let connected: BTreeSet<DeviceId> = devices
            .iter()
            .filter(|d| d.connected())
            .map(|d| d.id.clone())
            .collect();
        let key = LockKey::Device(flow);
        if self.flow(flow).connected != connected {
            self.flow(flow).connected = connected.clone();
            self.reset_guard(&key);
        }
        let lock = self.settings.device_lock(flow).clone();
        if !lock.locked || self.switcher_broken || self.holding(flow) {
            return;
        }
        let first_connected =
            |list: &[DeviceEntry]| list.iter().find(|e| connected.contains(&e.id)).cloned();
        let last_best = self.flow(flow).last_best.take();
        let Some(best) = first_connected(&lock.priority) else {
            return;
        };
        self.flow(flow).last_best = Some(best.id.clone());

        let lost = last_best.as_ref().filter(|id| !connected.contains(*id));
        let lost = lost.and_then(|id| lock.priority.iter().find(|e| e.id == *id));
        if let (Some(lost), false) = (lost, quiet) {
            self.notice(Notice::PreferredMissing {
                flow,
                wanted: lost.name.clone(),
                using: best.name.clone(),
            });
        }

        let calls = if lock.communications_follows_default {
            Some(best.clone())
        } else {
            first_connected(&lock.communications_priority)
        };
        let mut wrong: Vec<(Role, DeviceEntry)> = Vec::new();
        let mut other = None;
        for role in Role::ALL {
            let want = match role {
                Role::Communications => calls.clone(),
                _ => Some(best.clone()),
            };
            let Some(want) = want else { continue };
            let current = self.backend.default_device(flow, role);
            let Some(current) = self.ok("read default device", current) else {
                return;
            };
            if current.as_ref() != Some(&want.id) {
                other = other.or(current);
                wrong.push((role, want));
            }
        }
        let Some((_, wanted)) = wrong.first().cloned() else {
            return;
        };
        let taken = !quiet && last_best.as_ref() == Some(&best.id);
        if taken {
            let contested = self.guard(&key).contested();
            if contested || !self.may_revert(&key, yours(flow), &[], LogKind::Device) {
                return;
            }
        }
        for (role, want) in &wrong {
            if !self.switch_to(&want.id, *role) {
                return;
            }
        }
        let other = other.and_then(|id| devices.iter().find(|d| d.id == id));
        self.log(LogEntry {
            time: self.now.wall,
            kind: LogKind::Device,
            what: title(flow).into(),
            from: wanted.name.clone(),
            to: other.map(|d| d.name.clone()).unwrap_or_default(),
            action: if taken {
                LogAction::SwitchedBack
            } else {
                LogAction::Applied
            },
            device_id: Some(wanted.id),
            process: None,
        });
        if let (true, Some(other)) = (taken, other) {
            self.notice(Notice::DeviceReverted {
                flow,
                name: wanted.name,
                other_id: other.id.clone(),
                other_name: other.name.clone(),
            });
        }
    }

    /// Sets one role. An unexpected failure means Windows no longer accepts
    /// the undocumented call, so the device lock turns itself off.
    fn switch_to(&mut self, device: &str, role: Role) -> bool {
        match self.switcher.set_default(device, role) {
            Ok(()) => return true,
            Err(BackendError::Other(why)) => {
                self.switcher_broken = true;
                self.dirty_now();
                self.diag(format!("device lock turned off: {why}"));
                self.log(LogEntry {
                    time: self.now.wall,
                    kind: LogKind::Device,
                    what: "Default device lock".into(),
                    from: String::new(),
                    to: String::new(),
                    action: LogAction::Failed,
                    device_id: Some(device.into()),
                    process: None,
                });
            }
            Err(e) => {
                self.ok::<()>("set default device", Err(e));
            }
        }
        false
    }

    fn holding(&mut self, flow: Flow) -> bool {
        let Some(held) = self.flow(flow).hold.clone() else {
            return false;
        };
        let same = self.all_connected() == Some(held);
        if !same {
            self.flow(flow).hold = None;
        }
        same
    }

    fn all_connected(&mut self) -> Option<BTreeSet<DeviceId>> {
        let mut all = BTreeSet::new();
        for flow in Flow::ALL {
            let devices = self.list_devices(flow)?;
            all.extend(devices.into_iter().filter(|d| d.connected()).map(|d| d.id));
        }
        Some(all)
    }

    /// Some USB devices get a new ID in another port. If exactly one device
    /// matches by name, update the saved ID. Two matches: don't guess.
    fn follow_moved_devices(&mut self, flow: Flow, devices: &[DeviceInfo]) {
        let lock = self.settings.device_lock(flow);
        let mut moved = Vec::new();
        let mut twins = Vec::new();
        for list in [&lock.priority, &lock.communications_priority] {
            for entry in list {
                let here = devices.iter().any(|d| d.id == entry.id && d.connected());
                if here {
                    let name = plain_name(&entry.name);
                    let same = devices
                        .iter()
                        .filter(|d| d.connected() && d.id != entry.id)
                        .filter(|d| plain_name(&d.name) == name);
                    twins.extend(same.map(|d| d.id.clone()));
                } else if let [only] = candidates(entry, list, devices)[..] {
                    moved.push((entry.id.clone(), only.id.clone(), only.name.clone()));
                }
            }
        }
        self.flow(flow).twins.extend(twins);
        for (old, new, name) in moved {
            if !self.flow(flow).twins.contains(&new) {
                self.diag(format!("{name} moved: {old} is now {new}"));
                self.rename_device(flow, &old, &new, &name);
                self.save();
            }
        }
    }

    /// Updates every place a device ID is saved. `last_best` is left alone: a
    /// moved device was unplugged in between, so it counts as newly connected.
    fn rename_device(&mut self, flow: Flow, old: &str, new: &str, name: &str) {
        let lock = self.settings.device_lock_mut(flow);
        let lists = [&mut lock.priority, &mut lock.communications_priority];
        for entry in lists.into_iter().flatten().filter(|e| e.id == old) {
            entry.id = new.into();
            entry.name = name.into();
        }
        let single = [
            &mut self.settings.mic.fixed_device,
            &mut self.settings.advanced.master_device,
        ];
        for id in single.into_iter().flatten().filter(|id| *id == old) {
            *id = new.into();
        }
        for rule in &mut self.settings.apps {
            if let DeviceScope::Only(ids) = &mut rule.devices {
                for id in ids.iter_mut().filter(|id| *id == old) {
                    *id = new.into();
                }
            }
        }
    }

    /// Puts a device first in the list, keeping any saved mic level.
    fn rank_first(&mut self, flow: Flow, id: &str) -> bool {
        let Some(devices) = self.list_devices(flow) else {
            return false;
        };
        let list = &mut self.settings.device_lock_mut(flow).priority;
        let entry = match list.iter().position(|e| e.id == id) {
            Some(at) => list.remove(at),
            None => match devices.into_iter().find(|d| d.id == id) {
                Some(d) => DeviceEntry {
                    id: d.id,
                    name: d.name,
                    ..Default::default()
                },
                None => return false,
            },
        };
        list.insert(0, entry);
        true
    }

    /// Locks the device that is the default now.
    pub(crate) fn lock_current_device(&mut self, flow: Flow) {
        let current = self.default_for(flow, Role::Console);
        let devices = self.list_devices(flow);
        if let (Some(id), Some(devices)) = (current, devices) {
            let here = |e: &&DeviceEntry| devices.iter().any(|d| d.id == e.id && d.connected());
            let top = self.settings.device_lock(flow).priority.iter().find(here);
            if top.map(|e| &e.id) != Some(&id) {
                self.rank_first(flow, &id);
            }
        }
        self.switcher_broken = false;
        self.settings.device_lock_mut(flow).locked = true;
        self.start_over(flow);
    }

    /// Saves a change the user made to a list and applies it without a toast.
    fn start_over(&mut self, flow: Flow) {
        let rt = self.flow(flow);
        rt.hold = None;
        rt.last_best = None;
        self.reset_guard(&LockKey::Device(flow));
        self.save();
        if self.active() {
            self.evaluate_flow(flow, true);
        }
    }

    /// The user picked this device, so set it now whatever the lock says.
    fn switch_by_hand(&mut self, flow: Flow, id: &str) -> bool {
        let lock = self.settings.device_lock(flow);
        let follows = lock.communications_follows_default;
        Role::ALL
            .into_iter()
            .filter(|role| follows || *role != Role::Communications)
            .all(|role| self.switch_to(id, role))
    }

    pub(crate) fn device_command(&mut self, command: &Command) -> bool {
        match command {
            Command::SelectDevice { flow, id } => {
                if self.rank_first(*flow, id) {
                    self.switch_by_hand(*flow, id);
                    self.start_over(*flow);
                }
            }
            Command::SetDeviceLock { flow, on: true } => self.lock_current_device(*flow),
            Command::SetDeviceLock { flow, on: false } => {
                self.settings.device_lock_mut(*flow).locked = false;
                self.start_over(*flow);
            }
            Command::SetPriority {
                flow,
                communications,
                ids,
            } => {
                self.set_list(*flow, *communications, ids);
                self.start_over(*flow);
            }
            Command::SetCommunicationsFollows { flow, on } => {
                let lock = self.settings.device_lock(*flow);
                if !on && lock.communications_priority.is_empty() {
                    if let Some(id) = self.default_for(*flow, Role::Communications) {
                        self.set_list(*flow, true, &[id]);
                    }
                }
                let lock = self.settings.device_lock_mut(*flow);
                lock.communications_follows_default = *on;
                self.start_over(*flow);
            }
            Command::UseForNow { flow, id } => {
                if self.switch_by_hand(*flow, id) {
                    let held = self.all_connected();
                    let rt = self.flow(*flow);
                    rt.hold = held;
                    rt.last_best = None;
                    self.reset_guard(&LockKey::Device(*flow));
                    let devices = self.list_devices(*flow).unwrap_or_default();
                    let name = devices.into_iter().find(|d| d.id == *id).map(|d| d.name);
                    let name = name.unwrap_or_default();
                    self.kept(LogKind::Device, title(*flow), None, name);
                }
            }
            _ => return false,
        }
        true
    }

    fn set_list(&mut self, flow: Flow, communications: bool, ids: &[DeviceId]) {
        let Some(devices) = self.list_devices(flow) else {
            return;
        };
        let lock = self.settings.device_lock_mut(flow);
        let list = if communications {
            &mut lock.communications_priority
        } else {
            &mut lock.priority
        };
        let mut old = std::mem::take(list);
        for id in ids {
            if list.iter().any(|e| e.id == *id) {
                continue;
            }
            if let Some(at) = old.iter().position(|e| e.id == *id) {
                list.push(old.remove(at));
            } else if let Some(d) = devices.iter().find(|d| d.id == *id) {
                list.push(DeviceEntry {
                    id: d.id.clone(),
                    name: d.name.clone(),
                    ..Default::default()
                });
            }
        }
    }

    pub(crate) fn flow_view(&mut self, flow: Flow) -> FlowView {
        let devices = self.list_devices(flow).unwrap_or_default();
        let current = self.default_for(flow, Role::Console);
        let lock = self.settings.device_lock(flow);
        let saved: Vec<&DeviceEntry> = lock
            .priority
            .iter()
            .chain(&lock.communications_priority)
            .collect();
        let mut views: Vec<DeviceView> = devices
            .iter()
            .map(|d| DeviceView {
                id: d.id.clone(),
                name: d.name.clone(),
                connected: d.connected(),
                saved: saved.iter().any(|e| e.id == d.id),
                group: d.container.clone(),
                hands_free: d.hands_free,
                ambiguous: false,
            })
            .collect();
        for entry in &saved {
            let ambiguous = !candidates(entry, &lock.priority, &devices).is_empty();
            match views.iter_mut().find(|v| v.id == entry.id) {
                Some(view) => view.ambiguous = ambiguous,
                // Windows forgot it, for example after a driver update.
                None => views.push(DeviceView {
                    id: entry.id.clone(),
                    name: entry.name.clone(),
                    connected: false,
                    saved: true,
                    group: None,
                    hands_free: false,
                    ambiguous,
                }),
            }
        }
        views.sort_by_key(|v| (!v.connected, !v.saved));
        let first = lock.priority.first().filter(|_| lock.locked);
        let waiting = first.filter(|e| !views.iter().any(|v| v.id == e.id && v.connected));
        FlowView {
            locked: lock.locked,
            current,
            waiting_for: waiting.map(|e| e.name.clone()),
            devices: views,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::plain_name;

    #[test]
    fn port_numbers_are_ignored_in_names() {
        let plain = "Headphones (Cloud II)";
        assert_eq!(plain_name("Headphones (2- Cloud II)"), plain);
        assert_eq!(plain_name("Headphones (12- Cloud II)"), plain);
        for name in [plain, "Speakers (7.1 Surround)", "Odd (- x)", "Line"] {
            assert_eq!(plain_name(name), name);
        }
    }
}
