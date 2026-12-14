//! Tests against this PC's real audio devices. All are ignored, so a plain
//! `cargo test` never opens a device. See docs/LIVE_TESTING.md before running
//! them with `--ignored`.

use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use audiolock_engine::{AudioBackend, AudioEvent, DeviceSwitcher, Flow, Role};
use audiolock_windows::{init_com, PolicyConfigSwitcher, WindowsAudio};

fn open() -> (WindowsAudio, mpsc::Receiver<AudioEvent>) {
    init_com().unwrap();
    let (tx, rx) = mpsc::sync_channel(1_000);
    let mut audio = WindowsAudio::new(Arc::new(move |event| {
        let _ = tx.try_send(event);
    }));
    audio.rebuild().unwrap();
    (audio, rx)
}

#[test]
#[ignore = "reads real devices; changes nothing"]
fn reads_devices_levels_and_sessions() {
    let (audio, _events) = open();
    for flow in Flow::ALL {
        let devices = audio.devices(flow).unwrap();
        for d in devices.iter().filter(|d| d.connected()) {
            let level = audio.level(&d.id).unwrap().level;
            assert!((0.0..=1.0).contains(&level), "{}", d.name);
        }
        if let Some(id) = audio.default_device(flow, Role::Console).unwrap() {
            assert!(devices.iter().any(|d| d.id == id && d.connected()));
        }
    }
    audio.sessions().unwrap();
}

#[test]
#[ignore = "moves the default mic's level by 5 points and back"]
fn our_own_level_change_is_recognised() {
    let (mut audio, events) = open();
    let mic = audio.default_device(Flow::Mic, Role::Console).unwrap();
    let mic = mic.expect("a microphone");
    let before = audio.level(&mic).unwrap().level;
    let other = if before > 0.5 {
        before - 0.05
    } else {
        before + 0.05
    };
    audio.set_level(&mic, other).unwrap();
    let event = events.recv_timeout(Duration::from_secs(2));
    audio.set_level(&mic, before).unwrap();
    let expected = AudioEvent::LevelChanged {
        device: mic.clone(),
        own: true,
    };
    assert_eq!(event, Ok(expected));
    assert!((audio.level(&mic).unwrap().level - before).abs() < 0.011);
}

#[test]
#[ignore = "sets the default output to the device that is already the default"]
fn the_undocumented_switch_call_still_works() {
    let (audio, _events) = open();
    let mut switcher = PolicyConfigSwitcher::default();
    for role in Role::ALL {
        let Some(id) = audio.default_device(Flow::Output, role).unwrap() else {
            continue;
        };
        switcher.set_default(&id, role).unwrap();
        assert_eq!(audio.default_device(Flow::Output, role).unwrap(), Some(id));
    }
}
