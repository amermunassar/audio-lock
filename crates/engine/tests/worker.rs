//! The worker thread, driven with real threads but the fake audio layer.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use audiolock_engine::activity::LogEntry;
use audiolock_engine::notify::Toast;
use audiolock_engine::state::{Snapshot, TrayState};
use audiolock_engine::store::SettingsStore;
use audiolock_engine::worker::{Factory, Host, Parts, Worker};
use audiolock_engine::*;
use common::desk;

struct TestHost {
    start: Instant,
    tray: Mutex<Option<TrayState>>,
    snapshots: Mutex<Vec<Snapshot>>,
    meters: AtomicUsize,
    diags: Mutex<Vec<String>>,
}

impl Host for TestHost {
    fn now(&self) -> Now {
        let mono = self.start.elapsed().as_millis() as u64;
        Now {
            mono,
            wall: 1_700_000_000_000 + mono as i64,
            local_offset: 0,
        }
    }
    fn tray(&self, state: &TrayState) {
        *self.tray.lock().unwrap() = Some(state.clone());
    }
    fn snapshot(&self, snapshot: &Snapshot) {
        self.snapshots.lock().unwrap().push(snapshot.clone());
    }
    fn meter(&self, _peak: f32) {
        self.meters.fetch_add(1, Ordering::SeqCst);
    }
    fn toast(&self, _toast: &Toast) {}
    fn blocked(&self, _summary: &str) {}
    fn activity(&self, _entries: &[LogEntry]) {}
    fn is_quiet(&self) -> bool {
        false
    }
    fn diag(&self, line: &str) {
        self.diags.lock().unwrap().push(line.into());
    }
}

struct Rig {
    worker: Worker,
    host: Arc<TestHost>,
    audio: fake::FakeAudio,
    dir: std::path::PathBuf,
    starts: Arc<AtomicUsize>,
}

fn rig(name: &str) -> Rig {
    let dir = std::env::temp_dir().join(format!("audiolock-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let audio = desk();
    let starts = Arc::new(AtomicUsize::new(0));
    let host = Arc::new(TestHost {
        start: Instant::now(),
        tray: Mutex::default(),
        snapshots: Mutex::default(),
        meters: AtomicUsize::new(0),
        diags: Mutex::default(),
    });
    let factory: Factory = {
        let (audio, starts) = (audio.clone(), starts.clone());
        Arc::new(move |sink| {
            starts.fetch_add(1, Ordering::SeqCst);
            audio.state().sink = Some(sink);
            Ok(Parts {
                backend: Box::new(audio.clone()),
                switcher: Box::new(audio.clone()),
            })
        })
    };
    let store = SettingsStore::new(&dir);
    let worker = Worker::spawn(
        factory,
        host.clone(),
        Settings::default(),
        store,
        dir.clone(),
    );
    Rig {
        worker,
        host,
        audio,
        dir,
        starts,
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.worker.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn eventually(what: &str, limit: Duration, mut test: impl FnMut() -> bool) {
    let start = Instant::now();
    while !test() {
        assert!(start.elapsed() < limit, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

const SOON: Duration = Duration::from_secs(5);

#[test]
fn saves_on_stop_and_sends_snapshots_only_while_watched() {
    let rig = rig("worker-save");
    rig.worker.command(Command::SetIgnoredApps {
        apps: vec!["obs64.exe".into()],
    });
    rig.worker.command(Command::SetNotifications {
        level: settings::NotifyLevel::Silent,
    });
    eventually("tray state", SOON, || {
        rig.host.tray.lock().unwrap().is_some()
    });
    assert!(rig.host.snapshots.lock().unwrap().is_empty());
    rig.worker.set_watching(true);
    eventually("a snapshot", SOON, || {
        !rig.host.snapshots.lock().unwrap().is_empty()
    });
    rig.worker.set_meter(true);
    eventually("meter", SOON, || rig.host.meters.load(Ordering::SeqCst) > 2);
    rig.worker.stop();
    let text = std::fs::read_to_string(rig.dir.join("settings.json")).unwrap();
    assert!(text.contains("\"silent\""));
}

#[test]
fn a_hung_audio_call_gets_a_fresh_worker() {
    let rig = rig("worker-hang");
    eventually("start", SOON, || rig.audio.state().rebuilds == 1);
    rig.worker.command(Command::Pause { minutes: None });
    // A rebuild is an audio call the engine makes on demand.
    rig.audio.state().hang_next_rebuild = Some(Duration::from_secs(4));
    rig.worker.system(SystemEvent::Resumed);
    eventually("replacement worker", Duration::from_secs(10), || {
        rig.starts.load(Ordering::SeqCst) == 2
    });
    let tray = || rig.host.tray.lock().unwrap().clone().unwrap().tooltip;
    eventually("pause carried over", SOON, || {
        tray() == "Paused until restart"
    });
    rig.worker.command(Command::Resume);
    eventually("new worker obeys", SOON, || {
        tray() == "Audio Lock: nothing locked"
    });
    let diags = rig.host.diags.lock().unwrap();
    assert!(diags.iter().any(|d| d.contains("hung")));
}
