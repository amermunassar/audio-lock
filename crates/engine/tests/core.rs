//! Health, pause and settings behaviour that no single lock owns.

mod common;

use audiolock_engine::state::Status;
use audiolock_engine::*;
use common::*;

#[test]
fn idle_means_no_timers() {
    let sim = Sim::start(desk(), Settings::default());
    assert_eq!(sim.engine.next_deadline(), None);
    assert_eq!(sim.engine.tray_state().status, Status::NothingLocked);
}

#[test]
fn wake_rebuilds_after_two_seconds() {
    let mut sim = Sim::start(desk(), Settings::default());
    sim.system(SystemEvent::Resumed);
    sim.run(1_999);
    assert_eq!(sim.audio.state().rebuilds, 1);
    sim.run(1);
    assert_eq!(sim.audio.state().rebuilds, 2);
    assert_eq!(sim.engine.next_deadline(), None);
}

#[test]
fn a_dead_audio_service_is_retried_then_reported() {
    let mut sim = Sim::start(desk(), Settings::default());
    sim.audio.state().fail = Some(BackendError::Lost("service stopped".into()));
    sim.engine.handle(AudioEvent::AudioLost, sim.now);
    sim.run(55_000);
    assert_ne!(sim.engine.tray_state().status, Status::NotResponding);
    sim.run(15_000);
    assert_eq!(sim.engine.tray_state().status, Status::NotResponding);
    let snapshot = sim.snapshot();
    assert_eq!(snapshot.messages, ["Audio service isn't responding."]);

    sim.audio.state().fail = None;
    sim.run(10 * 60_000);
    assert_eq!(sim.engine.tray_state().status, Status::NothingLocked);
    assert_eq!(sim.engine.next_deadline(), None);
}

#[test]
fn pause_ends_on_its_own_or_on_request() {
    let mut sim = Sim::start(desk(), Settings::default());
    sim.command(Command::Pause { minutes: Some(5) });
    assert_eq!(sim.engine.tray_state().status, Status::Paused);
    assert!(sim.snapshot().headline.starts_with("Paused, resumes at "));
    sim.run(5 * 60_000);
    assert_eq!(sim.engine.tray_state().status, Status::NothingLocked);

    sim.command(Command::Pause { minutes: None });
    sim.run(48 * 3_600_000);
    assert_eq!(sim.engine.tray_state().tooltip, "Paused until restart");
    sim.command(Command::Resume);
    assert_eq!(sim.engine.tray_state().status, Status::NothingLocked);
}

#[test]
fn a_bad_import_changes_nothing() {
    let mut sim = Sim::start(desk(), Settings::default());
    let before = sim.engine.settings().clone();
    sim.command(Command::ImportSettings {
        json: "nope".into(),
    });
    assert_eq!(*sim.engine.settings(), before);
    assert_eq!(sim.saves, 0);
    assert!(sim.snapshot().messages[0].contains("valid settings file"));
}

#[test]
fn commands_round_trip_as_json() {
    let text = r#"{"cmd":"keepMicLevel","device":"m","level":0.43}"#;
    let command: Command = serde_json::from_str(text).unwrap();
    assert_eq!(serde_json::to_string(&command).unwrap(), text);
    let fight = Command::KeepFighting {
        lock: LockKey::Device(Flow::Mic),
    };
    let json = serde_json::to_string(&fight).unwrap();
    assert_eq!(
        json,
        r#"{"cmd":"keepFighting","lock":{"kind":"device","id":"mic"}}"#
    );
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), fight);
}
