mod common;

use audiolock_engine::activity::LogAction;
use audiolock_engine::notify::Notice;
use audiolock_engine::settings::Advanced;
use audiolock_engine::state::Status;
use audiolock_engine::*;
use common::*;

const MIC: &str = "mic-headset";

/// The headset mic locked at 80%.
fn locked() -> Sim {
    let mut sim = Sim::start(desk(), Settings::default());
    sim.command(Command::SetMicLock {
        device: None,
        on: true,
    });
    sim
}

fn fight(sim: &mut Sim, every_ms: u64, for_ms: u64) {
    for _ in 0..for_ms / every_ms {
        sim.audio.app_sets_level(MIC, 0.43);
        sim.run(every_ms);
    }
}

#[test]
fn puts_the_level_back_after_the_ramp() {
    let mut sim = locked();
    sim.audio.set_mic_users(MIC, &["Zoom"]);
    for level in [0.7, 0.6, 0.5, 0.43] {
        sim.audio.app_sets_level(MIC, level);
        sim.run(50);
    }
    assert!(close(sim.audio.level_of(MIC), 0.43));
    sim.run(100);
    assert!(close(sim.audio.level_of(MIC), 0.8));
    assert_eq!(sim.audio.state().level_writes, 1);
    assert_eq!(
        sim.notices,
        [Notice::MicReverted {
            device: MIC.into(),
            saved: 0.8,
            found: 0.43,
            users: vec!["Zoom".into()],
        }]
    );
    assert_eq!(sim.log[0].process.as_deref(), Some("Zoom"));
    sim.run(60_000);
    assert_eq!(sim.audio.state().level_writes, 1, "reacted to itself");
    assert_eq!(sim.engine.next_deadline(), None);
}

#[test]
fn ignores_one_point_and_values_that_return() {
    let mut sim = locked();
    sim.audio.app_sets_level(MIC, 0.79);
    sim.run(1_000);
    sim.audio.app_sets_level(MIC, 0.2);
    sim.run(50);
    sim.audio.app_sets_level(MIC, 0.8);
    sim.run(1_000);
    assert_eq!(sim.audio.state().level_writes, 0);
}

#[test]
fn moving_the_flyout_slider_moves_the_lock() {
    let mut sim = locked();
    sim.command(Command::SetMicLevel {
        device: None,
        level: 0.6,
    });
    sim.run(10_000);
    assert!(close(sim.audio.level_of(MIC), 0.6));
    assert!(sim.notices.is_empty());
    sim.audio.app_sets_level(MIC, 1.0);
    sim.run(200);
    assert!(close(sim.audio.level_of(MIC), 0.6));
}

#[test]
fn an_unlocked_mic_is_left_alone() {
    let mut sim = locked();
    sim.command(Command::SetMicLock {
        device: None,
        on: false,
    });
    sim.audio.app_sets_level(MIC, 0.1);
    sim.command(Command::SetMicLevel {
        device: None,
        level: 0.5,
    });
    sim.audio.app_sets_level(MIC, 0.3);
    sim.run(5_000);
    assert!(close(sim.audio.level_of(MIC), 0.3));
}

#[test]
fn keep_updates_the_lock_and_the_log() {
    let mut sim = locked();
    sim.audio.app_sets_level(MIC, 0.43);
    sim.run(200);
    sim.command(Command::KeepMicLevel {
        device: MIC.into(),
        level: 0.43,
    });
    sim.run(5_000);
    assert!(close(sim.audio.level_of(MIC), 0.43));
    assert_eq!(sim.actions(), [LogAction::PutBack, LogAction::Kept]);
}

#[test]
fn backs_off_when_fought_then_tries_again() {
    let mut sim = locked();
    sim.audio.set_mic_users(MIC, &["Zoom"]);
    fight(&mut sim, 1_000, 6_000);
    assert_eq!(sim.audio.state().level_writes, 5);
    assert_eq!(sim.engine.tray_state().status, Status::Attention);
    assert_eq!(
        sim.engine.tray_state().tooltip,
        "Zoom keeps changing your mic level"
    );
    assert_eq!(sim.snapshot().headline, "Check mic");
    let contested = |n: &&Notice| matches!(n, Notice::Contested { .. });
    assert_eq!(sim.notices.iter().filter(contested).count(), 1);
    fight(&mut sim, 1_000, 50_000);
    assert_eq!(sim.audio.state().level_writes, 5);
    sim.run(11_000);
    assert_eq!(sim.audio.state().level_writes, 6);
    assert_eq!(sim.engine.tray_state().status, Status::Protecting);
}

#[test]
fn gives_up_after_three_rounds_until_the_mic_users_change() {
    let mut sim = locked();
    sim.audio.set_mic_users(MIC, &["Zoom"]);
    fight(&mut sim, 1_000, 10 * 60_000);
    let writes = sim.audio.state().level_writes;
    assert!(writes <= 18, "{writes}");
    assert_eq!(sim.engine.next_deadline(), None);
    sim.audio.set_mic_users(MIC, &["Zoom"]);
    sim.run(1_000);
    assert_eq!(sim.audio.state().level_writes, writes, "same users");
    sim.audio.set_mic_users(MIC, &[]);
    sim.run(1_000);
    assert!(close(sim.audio.level_of(MIC), 0.8));
    assert_eq!(sim.engine.tray_state().status, Status::Protecting);
}

#[test]
fn keep_fighting_holds_the_line_at_a_capped_rate() {
    let mut sim = locked();
    sim.audio.set_mic_users(MIC, &["Zoom"]);
    fight(&mut sim, 1_000, 8_000);
    assert!(close(sim.audio.level_of(MIC), 0.43));
    sim.command(Command::KeepFighting {
        lock: LockKey::Mic(MIC.into()),
    });
    assert!(close(sim.audio.level_of(MIC), 0.8));
    let (writes, lines) = (sim.audio.state().level_writes, sim.log.len());
    fight(&mut sim, 100, 60_000);
    sim.run(600);
    assert!(close(sim.audio.level_of(MIC), 0.8));
    let spent = sim.audio.state().level_writes - writes;
    assert!((50..=125).contains(&spent), "{spent} writes in a minute");
    assert!(sim.log.len() - lines <= 7, "the log filled up");
    sim.run(20_000);
    assert_eq!(sim.engine.tray_state().status, Status::Protecting);
    assert_eq!(sim.engine.next_deadline(), None);
}

#[test]
fn the_lock_can_be_snoozed() {
    let mut sim = locked();
    sim.command(Command::PauseMicLock { minutes: 60 });
    sim.audio.app_sets_level(MIC, 0.3);
    sim.run(59 * 60_000);
    assert!(close(sim.audio.level_of(MIC), 0.3));
    assert!(sim.snapshot().messages[0].starts_with("Mic level lock is paused"));
    sim.run(61_000 + 3_000);
    assert!(close(sim.audio.level_of(MIC), 0.8));
    assert!(sim.notices.is_empty());
}

#[test]
fn pause_leaves_changes_alone_then_applies_without_a_toast() {
    let mut sim = locked();
    sim.command(Command::Pause { minutes: Some(5) });
    sim.audio.app_sets_level(MIC, 0.3);
    sim.run(5 * 60_000 + 2_999);
    assert!(close(sim.audio.level_of(MIC), 0.3));
    sim.run(1);
    assert!(close(sim.audio.level_of(MIC), 0.8));
    assert!(sim.notices.is_empty());
    assert_eq!(sim.actions(), [LogAction::Applied]);
}

#[test]
fn waking_applies_once_without_a_toast() {
    let mut sim = locked();
    sim.system(SystemEvent::Resumed);
    sim.audio.state().levels.get_mut(MIC).unwrap().level = 0.2;
    sim.run(2_000);
    assert!(close(sim.audio.level_of(MIC), 0.8));
    assert!(sim.notices.is_empty());
}

#[test]
fn remote_desktop_pauses_everything() {
    let mut sim = locked();
    sim.system(SystemEvent::RemoteSession(true));
    sim.audio.app_sets_level(MIC, 0.2);
    sim.run(60_000);
    assert!(close(sim.audio.level_of(MIC), 0.2));
    sim.system(SystemEvent::RemoteSession(false));
    sim.run(2_000);
    assert!(close(sim.audio.level_of(MIC), 0.8));
}

#[test]
fn mute_is_locked_only_when_asked() {
    let mut sim = locked();
    sim.audio.app_sets_mute(MIC, true);
    sim.run(1_000);
    assert!(sim.audio.state().levels[MIC].muted);
    sim.audio.app_sets_mute(MIC, false);
    sim.command(Command::SetMicOptions {
        lock_mute: Some(true),
        follow_default: None,
        level_per_device: None,
    });
    sim.audio.app_sets_mute(MIC, true);
    sim.run(1_000);
    assert!(!sim.audio.state().levels[MIC].muted);
    sim.command(Command::KeepMute { muted: true });
    sim.run(1_000);
    assert!(sim.audio.state().levels[MIC].muted);
}

#[test]
fn each_mic_has_its_own_level() {
    let mut sim = locked();
    sim.audio.app_sets_level("mic-webcam", 0.5);
    sim.command(Command::SetMicLock {
        device: Some("mic-webcam".into()),
        on: true,
    });
    sim.audio.steal_default(Flow::Mic, "mic-webcam");
    sim.audio.app_sets_level("mic-webcam", 0.9);
    sim.audio.app_sets_level(MIC, 0.1);
    sim.run(300);
    assert!(close(sim.audio.level_of("mic-webcam"), 0.5));
    assert!(close(sim.audio.level_of(MIC), 0.1), "not the default mic");
}

#[test]
fn one_level_for_every_mic() {
    let mut sim = locked();
    sim.command(Command::SetMicOptions {
        lock_mute: None,
        follow_default: None,
        level_per_device: Some(false),
    });
    sim.audio.steal_default(Flow::Mic, "mic-webcam");
    sim.audio.app_sets_level("mic-webcam", 0.2);
    sim.run(300);
    assert!(close(sim.audio.level_of("mic-webcam"), 0.8));
}

#[test]
fn a_fixed_mic_stays_locked_when_it_is_not_the_default() {
    let mut sim = locked();
    sim.command(Command::SetMicOptions {
        lock_mute: None,
        follow_default: Some(false),
        level_per_device: None,
    });
    sim.audio.steal_default(Flow::Mic, "mic-webcam");
    sim.audio.app_sets_level(MIC, 0.1);
    sim.run(300);
    assert!(close(sim.audio.level_of(MIC), 0.8));
}

#[test]
fn master_volume_lock_is_opt_in_and_stays_on_its_device() {
    let mut sim = Sim::start(desk(), Settings::default());
    sim.audio.app_sets_level("out-headset", 0.3);
    sim.run(1_000);
    assert!(close(sim.audio.level_of("out-headset"), 0.3));
    sim.command(Command::SetAdvanced {
        advanced: Advanced {
            lock_master_volume: true,
            ..Default::default()
        },
    });
    sim.audio.app_sets_level("out-headset", 0.9);
    sim.run(1_000);
    assert!(close(sim.audio.level_of("out-headset"), 0.3));
    sim.audio.steal_default(Flow::Output, "out-speakers");
    sim.run(5_000);
    assert!(close(sim.audio.level_of("out-speakers"), 0.8));
}

#[test]
fn a_busy_device_is_logged_and_left() {
    let mut sim = locked();
    sim.audio.app_sets_level(MIC, 0.2);
    sim.audio.state().fail = Some(BackendError::Busy);
    sim.run(1_000);
    sim.audio.state().fail = None;
    assert!(sim.notices.is_empty() && sim.log.is_empty());
    assert_eq!(sim.engine.next_deadline(), None);
}
