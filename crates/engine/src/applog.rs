//! The diagnostic log for bug reports: 1 MB per file, three files kept.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_BYTES: u64 = 1_000_000;

struct Log {
    path: PathBuf,
    file: Option<File>,
    size: u64,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

pub fn init(dir: &Path) {
    let _ = fs::create_dir_all(dir);
    let path = dir.join("app.log");
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(open(path));
}

fn open(path: PathBuf) -> Log {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok();
    let size = file
        .as_ref()
        .and_then(|f| f.metadata().ok())
        .map_or(0, |m| m.len());
    Log { path, file, size }
}

/// Writes one line. Does nothing before `init`, so tests leave no files.
pub fn write(wall: i64, message: &str) {
    let mut guard = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let Some(log) = guard.as_mut() else { return };
    let line = format!("{wall} {message}\n");
    if log.size + line.len() as u64 > MAX_BYTES {
        log.file = None;
        let older = |n: u8| log.path.with_extension(format!("{n}.log"));
        let _ = fs::rename(older(1), older(2));
        let _ = fs::rename(&log.path, older(1));
        *log = open(log.path.clone());
    }
    if let Some(file) = &mut log.file {
        if file.write_all(line.as_bytes()).is_ok() {
            log.size += line.len() as u64;
        }
    }
}
