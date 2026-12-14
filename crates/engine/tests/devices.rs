mod common;

use audiolock_engine::activity::LogAction;
use audiolock_engine::notify::Notice;
use audiolock_engine::state::Status;
use audiolock_engine::*;
use common::*;

const HEADSET: &str = "out-headset";
const SPEAKERS: &str = "out-speakers";

fn output(sim: &Sim) -> Option<String> {
    let of = |role| sim.audio.default_of(Flow::Output, role);
    assert_eq!(of(Role::Console), of(Role::Multimedia));
    of(Role::Console)
}

/// Output locked: headset first, then speakers.
fn locked() -> Sim {
    let mut sim = Sim::start(desk(), Settings::default());
    sim.command(Command::SetPriority {
        flow: Flow::Output,
        communications: false,
        ids: vec![HEADSET.into(), SPEAKERS.into()],
    });
    sim.command(Command::SetDeviceLock {
        flow: Flow::Output,
        on: true,
    });
    sim.log.clear();
    sim.audio.state().default_writes = 0;
    sim
}

#[test]
fn locking_saves_the_current_device_and_changes_nothing() {
    let mut sim = Sim::start(desk(), Settings::default());
    sim.command(Command::SetDeviceLock {
        flow: Flow::Output,
        on: true,
    });
    sim.run(10_000);
    assert_eq!(sim.audio.state().default_writes, 0);
    assert_eq!(sim.engine.settings().output.priority[0].id, HEADSET);
    assert_eq!(
        sim.engine.tray_state().tooltip,
        "Audio Lock: protecting devices"
    );
}

#[test]
fn switches_back_all_three_roles() {
    let mut sim = locked();
    sim.audio.steal_default(Flow::Output, SPEAKERS);
    sim.run(1_499);
    assert_eq!(output(&sim).as_deref(), Some(SPEAKERS));
    sim.run(1);
    assert_eq!(output(&sim).as_deref(), Some(HEADSET));
    let calls = sim.audio.default_of(Flow::Output, Role::Communications);
    assert_eq!(calls.as_deref(), Some(HEADSET));
    assert_eq!(sim.actions(), [LogAction::SwitchedBack]);
    let [Notice::DeviceReverted { other_id, .. }] = &sim.notices[..] else {
        panic!("{:?}", sim.notices);
    };
    assert_eq!(other_id, SPEAKERS);
    sim.run(10_000);
    assert_eq!(sim.audio.state().default_writes, 3);
    assert_eq!(sim.engine.next_deadline(), None);
}

#[test]
fn unplug_falls_back_and_replug_returns() {
    let mut sim = locked();
    sim.audio.unplug(HEADSET);
    sim.run(2_000);
    assert_eq!(output(&sim).as_deref(), Some(SPEAKERS));
    let [Notice::PreferredMissing { wanted, using, .. }] = &sim.notices[..] else {
        panic!("{:?}", sim.notices);
    };
    assert!(wanted.contains("HyperX") && using.contains("Realtek"));
    assert!(sim
        .snapshot()
        .output
        .waiting_for
        .unwrap()
        .contains("HyperX"));
    // Other device events don't repeat the notice.
    sim.engine.handle(AudioEvent::DevicesChanged, sim.now);
    sim.run(2_000);
    assert_eq!(sim.notices.len(), 1);

    sim.audio.plug(HEADSET);
    sim.run(2_000);
    assert_eq!(output(&sim).as_deref(), Some(HEADSET));
    assert_eq!(sim.notices.len(), 1, "coming back needs no toast");
}

#[test]
fn does_nothing_when_no_listed_device_is_connected() {
    let mut sim = locked();
    sim.audio.add(Flow::Output, "out-tv", "TV (HDMI)");
    sim.run(2_000);
    sim.audio.unplug(HEADSET);
    sim.audio.unplug(SPEAKERS);
    sim.run(2_000);
    assert_eq!(output(&sim).as_deref(), Some("out-tv"));
    assert_eq!(sim.audio.state().default_writes, 0);
}

#[test]
fn a_disabled_device_counts_as_not_connected() {
    let mut sim = locked();
    sim.audio.set_state(HEADSET, DeviceState::Disabled);
    sim.run(2_000);
    assert_eq!(output(&sim).as_deref(), Some(SPEAKERS));
}

#[test]
fn a_new_screen_cannot_take_over() {
    let mut sim = locked();
    sim.audio.add(Flow::Output, "out-tv", "TV (HDMI)");
    sim.audio.steal_default(Flow::Output, "out-tv");
    sim.run(2_000);
    assert_eq!(output(&sim).as_deref(), Some(HEADSET));
    assert!(matches!(sim.notices[..], [Notice::DeviceReverted { .. }]));
}

#[test]
fn wake_with_the_wrong_default_is_fixed_quietly() {
    let mut sim = locked();
    sim.system(SystemEvent::Resumed);
    sim.audio.steal_default(Flow::Output, SPEAKERS);
    sim.run(5_000);
    assert_eq!(output(&sim).as_deref(), Some(HEADSET));
    assert!(sim.notices.is_empty());
}

#[test]
fn use_for_now_rests_until_a_device_changes() {
    let mut sim = locked();
    sim.audio.steal_default(Flow::Output, SPEAKERS);
    sim.run(2_000);
    sim.command(Command::UseForNow {
        flow: Flow::Output,
        id: SPEAKERS.into(),
    });
    sim.run(60_000);
    assert_eq!(output(&sim).as_deref(), Some(SPEAKERS));
    sim.audio.unplug("mic-webcam");
    sim.run(2_000);
    assert_eq!(output(&sim).as_deref(), Some(HEADSET));
}

#[test]
fn picking_a_device_ranks_it_first() {
    let mut sim = locked();
    sim.command(Command::SelectDevice {
        flow: Flow::Output,
        id: SPEAKERS.into(),
    });
    sim.run(10_000);
    assert_eq!(output(&sim).as_deref(), Some(SPEAKERS));
    let list = &sim.engine.settings().output.priority;
    assert_eq!((&*list[0].id, &*list[1].id), (SPEAKERS, HEADSET));
    assert!(sim.notices.is_empty());
}

#[test]
fn a_tug_of_war_backs_off() {
    let mut sim = locked();
    for _ in 0..8 {
        sim.audio.steal_default(Flow::Output, SPEAKERS);
        sim.run(1_600);
    }
    assert_eq!(sim.audio.state().default_writes, 15);
    assert_eq!(output(&sim).as_deref(), Some(SPEAKERS));
    assert_eq!(sim.engine.tray_state().status, Status::Attention);
    sim.run(61_000);
    assert_eq!(output(&sim).as_deref(), Some(HEADSET));
}

#[test]
fn a_broken_switcher_only_stops_the_device_lock() {
    let mut sim = locked();
    sim.command(Command::SetMicLock {
        device: None,
        on: true,
    });
    sim.audio.state().switcher_broken = true;
    sim.audio.steal_default(Flow::Output, SPEAKERS);
    sim.run(2_000);
    assert_eq!(
        sim.snapshot().messages,
        ["Default device lock isn't working on this Windows version."]
    );
    sim.audio.app_sets_level("mic-headset", 0.1);
    sim.run(1_000);
    assert!(close(sim.audio.level_of("mic-headset"), 0.8));
    assert!(sim.engine.settings().output.locked, "settings are kept");
}

#[test]
fn calls_can_use_their_own_list() {
    let mut sim = locked();
    sim.command(Command::SetCommunicationsFollows {
        flow: Flow::Output,
        on: false,
    });
    sim.command(Command::SetPriority {
        flow: Flow::Output,
        communications: true,
        ids: vec![SPEAKERS.into()],
    });
    sim.run(2_000);
    let calls = |s: &Sim| s.audio.default_of(Flow::Output, Role::Communications);
    assert_eq!(output(&sim).as_deref(), Some(HEADSET));
    assert_eq!(calls(&sim).as_deref(), Some(SPEAKERS));
    sim.audio.steal_default(Flow::Output, HEADSET);
    sim.run(2_000);
    assert_eq!(calls(&sim).as_deref(), Some(SPEAKERS));
}

#[test]
fn another_usb_port_is_the_same_headset() {
    let mut sim = locked();
    sim.audio.set_state(HEADSET, DeviceState::NotPresent);
    sim.run(5_000);
    let name = "Headphones (2- HyperX Cloud II)";
    sim.audio.add(Flow::Output, "out-new", name);
    sim.run(2_000);
    assert_eq!(output(&sim).as_deref(), Some("out-new"));
    assert_eq!(sim.engine.settings().output.priority[0].id, "out-new");
}

#[test]
fn two_new_devices_with_the_saved_name_are_not_guessed_between() {
    let mut sim = locked();
    sim.audio.set_state(HEADSET, DeviceState::NotPresent);
    for (id, name) in [
        ("a", "Headphones (HyperX Cloud II)"),
        ("b", "Headphones (2- HyperX Cloud II)"),
    ] {
        sim.audio.add(Flow::Output, id, name);
    }
    sim.run(5_000);
    assert_eq!(output(&sim).as_deref(), Some(SPEAKERS));
    assert!(sim.snapshot().output.devices.iter().any(|d| d.ambiguous));
}

#[test]
fn a_second_identical_headset_is_not_mistaken_for_the_first() {
    let mut sim = locked();
    let name = "Headphones (2- HyperX Cloud II)";
    sim.audio.add(Flow::Output, "b", name);
    sim.run(5_000);
    sim.audio.set_state(HEADSET, DeviceState::NotPresent);
    sim.run(5_000);
    assert_eq!(output(&sim).as_deref(), Some(SPEAKERS));
}

#[test]
fn first_run_locks_the_current_setup() {
    let mut sim = Sim::start(desk(), Settings::default());
    sim.command(Command::FirstRun {
        output: true,
        mic: true,
        mic_level: true,
    });
    sim.run(10_000);
    assert_eq!(sim.audio.state().default_writes, 0);
    assert_eq!(sim.audio.state().level_writes, 0);
    let s = sim.engine.settings();
    assert!(s.output.locked && s.mic.device.locked);
    assert_eq!(s.mic.device.priority[0].level, Some(0.8));
    assert_eq!(
        sim.engine.tray_state().tooltip,
        "Audio Lock: protecting mic and devices"
    );
}

#[test]
fn a_mic_that_becomes_default_gets_its_level() {
    let mut sim = Sim::start(desk(), Settings::default());
    sim.command(Command::SetMicLock {
        device: Some("mic-webcam".into()),
        on: true,
    });
    sim.audio.app_sets_level("mic-webcam", 0.2);
    sim.run(2_000);
    assert!(close(sim.audio.level_of("mic-webcam"), 0.2));
    sim.audio.steal_default(Flow::Mic, "mic-webcam");
    sim.run(2_000);
    assert!(close(sim.audio.level_of("mic-webcam"), 0.8));
    assert!(sim.notices.is_empty());
}
