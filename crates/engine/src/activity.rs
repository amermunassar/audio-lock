//! The activity log: one JSON line per event, kept for 30 days or 5,000 lines.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::types::{DeviceId, Now};

const KEEP_MS: i64 = 30 * 86_400_000;
const KEEP_LINES: usize = 5_000;
const TRIM_EVERY: usize = 500;
/// Log lines are written in batches, at most this often.
const BATCH_MS: u64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LogKind {
    Mic,
    Device,
    App,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LogAction {
    PutBack,
    SwitchedBack,
    /// Applied at start, after sleep, or when an app or device appeared.
    Applied,
    /// The user chose the new value.
    Kept,
    /// The lock stopped correcting because an app kept fighting it.
    BackedOff,
    Fighting,
    Failed,
}

impl LogAction {
    pub fn counts_as_blocked(self) -> bool {
        matches!(self, Self::PutBack | Self::SwitchedBack)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    /// Unix time in milliseconds.
    pub time: i64,
    pub kind: LogKind,
    pub what: String,
    pub from: String,
    pub to: String,
    pub action: LogAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<DeviceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
}

pub struct ActivityLog {
    path: PathBuf,
    buffer: String,
    due: Option<u64>,
    since_trim: usize,
    day: i64,
    blocked_today: usize,
}

impl ActivityLog {
    /// Trims the file and counts today's blocked changes.
    pub fn open(dir: &Path, now: &Now) -> Self {
        let mut log = Self {
            path: dir.join("activity.log"),
            buffer: String::new(),
            due: None,
            since_trim: 0,
            day: now.local_day(),
            blocked_today: 0,
        };
        let _ = log.trim(now);
        log.blocked_today = log
            .read()
            .iter()
            .filter(|e| e.action.counts_as_blocked())
            .filter(|e| (e.time + now.local_offset).div_euclid(86_400_000) == log.day)
            .count();
        log
    }

    pub fn append(&mut self, entry: &LogEntry, now: &Now) {
        self.roll_day(now);
        if entry.action.counts_as_blocked() {
            self.blocked_today += 1;
        }
        self.buffer += &serde_json::to_string(entry).expect("log entries always serialize");
        self.buffer.push('\n');
        self.since_trim += 1;
        self.due.get_or_insert(now.mono + BATCH_MS);
    }

    pub fn blocked_today(&mut self, now: &Now) -> usize {
        self.roll_day(now);
        self.blocked_today
    }

    fn roll_day(&mut self, now: &Now) {
        if self.day != now.local_day() {
            self.day = now.local_day();
            self.blocked_today = 0;
        }
    }

    pub fn next_deadline(&self) -> Option<u64> {
        self.due
    }

    pub fn flush(&mut self, now: &Now) -> io::Result<()> {
        self.due = None;
        if self.buffer.is_empty() {
            return Ok(());
        }
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?
            .write_all(self.buffer.as_bytes())?;
        self.buffer.clear();
        if self.since_trim >= TRIM_EVERY {
            self.trim(now)?;
        }
        Ok(())
    }

    /// Oldest first. Lines that don't parse are skipped.
    pub fn read(&self) -> Vec<LogEntry> {
        let text = fs::read_to_string(&self.path).unwrap_or_default();
        text.lines()
            .chain(self.buffer.lines())
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    pub fn clear(&mut self) -> io::Result<()> {
        self.buffer.clear();
        self.due = None;
        self.blocked_today = 0;
        match fs::remove_file(&self.path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    fn trim(&mut self, now: &Now) -> io::Result<()> {
        self.since_trim = 0;
        let Ok(text) = fs::read_to_string(&self.path) else {
            return Ok(());
        };
        let total = text.lines().count();
        let recent = |line: &&str| {
            serde_json::from_str::<LogEntry>(line).is_ok_and(|e| e.time >= now.wall - KEEP_MS)
        };
        let keep: Vec<&str> = text
            .lines()
            .skip(total.saturating_sub(KEEP_LINES))
            .filter(recent)
            .collect();
        if keep.len() == total {
            return Ok(());
        }
        let mut out = keep.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        let temp = self.path.with_extension("log.tmp");
        fs::write(&temp, out)?;
        fs::rename(&temp, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(time: i64, action: LogAction) -> LogEntry {
        LogEntry {
            time,
            kind: LogKind::Mic,
            what: "Mic level".into(),
            from: "80%".into(),
            to: "43%".into(),
            action,
            device_id: Some("m".into()),
            process: None,
        }
    }

    #[test]
    fn batches_trims_and_counts_today() {
        let dir = std::env::temp_dir().join(format!("audiolock-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let day = 86_400_000;
        let now = Now {
            mono: 1_000,
            wall: 40 * day,
            local_offset: 0,
        };
        let mut log = ActivityLog::open(&dir, &now);
        log.append(&entry(now.wall - 35 * day, LogAction::Applied), &now);
        log.append(&entry(now.wall, LogAction::PutBack), &now);
        log.append(&entry(now.wall, LogAction::Kept), &now);
        assert_eq!(log.next_deadline(), Some(6_000));
        assert!(!dir.join("activity.log").exists());
        log.flush(&now).unwrap();
        assert_eq!(log.read().len(), 3);

        let mut log = ActivityLog::open(&dir, &now);
        assert_eq!(log.read().len(), 2);
        assert_eq!(log.blocked_today(&now), 1);
        let tomorrow = Now {
            wall: now.wall + day,
            ..now
        };
        assert_eq!(log.blocked_today(&tomorrow), 0);

        let line = serde_json::to_string(&entry(now.wall, LogAction::PutBack)).unwrap() + "\n";
        let many = "x\n".repeat(10) + &line.repeat(KEEP_LINES + 50);
        fs::write(dir.join("activity.log"), many).unwrap();
        assert_eq!(ActivityLog::open(&dir, &now).read().len(), KEEP_LINES);
        log.clear().unwrap();
        assert!(log.read().is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
