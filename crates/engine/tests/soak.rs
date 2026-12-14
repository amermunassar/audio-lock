//! Ten thousand random events. The engine must keep its limits, never get
//! stuck, and end up with every lock in place.

mod common;

use std::collections::VecDeque;

use audiolock_engine::fake::exe;
use audiolock_engine::*;
use common::*;

const MIC: &str = "mic-headset";
const OUT: &str = "out-headset";
const SPEAKERS: &str = "out-speakers";

const STEP_MS: u64 = 10;

/// A small fixed generator, so a failure repeats.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }

    fn level(&mut self) -> f32 {
        self.below(101) as f32 / 100.0
    }
}

fn everything_locked() -> Sim {
    let mut sim = Sim::start(desk(), Settings::default());
    sim.audio.open_session("d", OUT, exe("Discord"), 0.7);
    sim.settle();
    sim.command(Command::FirstRun {
        output: true,
        mic: true,
        mic_level: true,
    });
    sim.command(Command::SetAppLock {
        app: r"c:\apps\discord\discord.exe".into(),
        on: true,
    });
    sim
}

/// Checks "at most `max` writes in any 10 seconds".
struct Limit {
    max: usize,
    writes: VecDeque<u64>,
    seen: usize,
}

impl Limit {
    fn new(max: usize, seen: usize) -> Self {
        Self {
            max,
            writes: VecDeque::new(),
            seen,
        }
    }

    fn check(&mut self, now: u64, total: usize, what: &str) {
        for _ in self.seen..total {
            self.writes.push_back(now);
        }
        self.seen = total;
        while self
            .writes
            .front()
            .is_some_and(|t| now - t >= 10_000 - STEP_MS)
        {
            self.writes.pop_front();
        }
        let count = self.writes.len();
        assert!(count <= self.max, "{count} writes to {what} in 10 seconds");
    }
}

#[test]
fn limits_hold_against_constant_interference() {
    let mut sim = everything_locked();
    let mut random = Random(0x5EED);
    let seen = |sim: &Sim| {
        let s = sim.audio.state();
        (s.level_writes, s.session_writes, s.default_writes)
    };
    let (level, session, default) = seen(&sim);
    let mut mic = Limit::new(5, level);
    let mut app = Limit::new(5, session);
    // Each switch sets three roles.
    let mut device = Limit::new(15, default);
    for _ in 0..10_000 {
        match random.below(5) {
            0 | 1 => sim.audio.app_sets_level(MIC, random.level()),
            2 | 3 => sim.audio.app_sets_volume("d", random.level()),
            _ => sim.audio.steal_default(Flow::Output, SPEAKERS),
        }
        // Small steps, so each write is seen close to when it happened.
        for _ in 0..random.below(600) / STEP_MS {
            sim.run(STEP_MS);
            let (level, session, default) = seen(&sim);
            mic.check(sim.now.mono, level, "the mic");
            app.check(sim.now.mono, session, "the app");
            device.check(sim.now.mono, default, "the default device");
        }
    }
    assert!(seen(&sim).0 > level, "the lock did act");
}

#[test]
fn survives_chaos_and_ends_up_right() {
    let mut sim = everything_locked();
    let mut random = Random(0xC0FFEE);
    let mut sessions = 0;
    for _ in 0..10_000 {
        match random.below(16) {
            0 | 1 => sim.audio.app_sets_level(MIC, random.level()),
            2 => sim.audio.app_sets_level("mic-webcam", random.level()),
            3 => sim.audio.steal_default(Flow::Output, SPEAKERS),
            4 => sim.audio.steal_default(Flow::Mic, "mic-webcam"),
            5 => sim.audio.unplug(OUT),
            6 => sim.audio.unplug(MIC),
            7 => sim.audio.plug(OUT),
            8 => sim.audio.plug(MIC),
            9 => {
                sessions += 1;
                let id = format!("s{sessions}");
                sim.audio
                    .open_session(&id, SPEAKERS, exe("Discord"), random.level());
                if sessions > 5 {
                    sim.audio.close_session(&format!("s{}", sessions - 5));
                }
            }
            10 => sim.audio.app_sets_volume("d", random.level()),
            11 => sim.audio.set_mic_users(MIC, &["Zoom"]),
            12 => sim.audio.set_mic_users(MIC, &[]),
            13 => sim.system(SystemEvent::Resumed),
            14 => sim.command(Command::Pause { minutes: Some(1) }),
            _ => {
                sim.system(SystemEvent::RemoteSession(random.below(2) == 0));
                sim.snapshot();
            }
        }
        sim.run(random.below(4_000));
    }
    sim.system(SystemEvent::RemoteSession(false));
    sim.command(Command::Resume);
    sim.audio.plug(OUT);
    sim.audio.plug(MIC);
    sim.audio.set_mic_users(MIC, &[]);
    sim.system(SystemEvent::Resumed);
    sim.run(120_000);
    assert!(close(sim.audio.level_of(MIC), 0.8));
    assert!(close(sim.audio.volume_of("d"), 0.7));
    for flow in Flow::ALL {
        let wanted = if flow == Flow::Mic { MIC } else { OUT };
        for role in Role::ALL {
            let now = sim.audio.default_of(flow, role);
            assert_eq!(now.as_deref(), Some(wanted), "{flow:?} {role:?}");
        }
    }
    assert_eq!(sim.engine.next_deadline(), None, "idle means no timers");
}
