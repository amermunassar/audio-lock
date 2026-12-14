mod common;

use audiolock_engine::activity::LogAction;
use audiolock_engine::fake::exe;
use audiolock_engine::notify::Notice;
use audiolock_engine::settings::{AppMatch, DeviceScope};
use audiolock_engine::*;
use common::*;

const OUT: &str = "out-headset";
const OTHER: &str = "out-speakers";
const MIC: &str = "mic-headset";
const DISCORD: &str = r"c:\apps\discord\discord.exe";

fn lock(app: &str) -> Command {
    Command::SetAppLock {
        app: app.into(),
        on: true,
    }
}

/// Discord playing on the headset, locked at 70%.
fn locked() -> Sim {
    let mut sim = Sim::start(desk(), Settings::default());
    sim.audio.open_session("d1", OUT, exe("Discord"), 0.7);
    sim.settle();
    sim.command(lock(DISCORD));
    assert_eq!(sim.engine.settings().apps.len(), 1);
    sim
}

fn at(path: &str) -> AppIdentity {
    AppIdentity {
        exe_path: Some(path.into()),
        ..Default::default()
    }
}

#[test]
fn puts_an_apps_volume_back() {
    let mut sim = locked();
    sim.audio.app_sets_volume("d1", 1.0);
    sim.run(200);
    assert!(close(sim.audio.volume_of("d1"), 0.7));
    assert_eq!(
        sim.notices,
        [Notice::AppReverted {
            app: DISCORD.into(),
            name: "Discord".into(),
            saved: 0.7,
            found: 1.0,
        }]
    );
    assert_eq!(sim.log[0].what, "Discord volume");
    sim.run(60_000);
    assert_eq!(sim.audio.state().session_writes, 1);
    assert_eq!(sim.engine.next_deadline(), None);
}

#[test]
fn other_apps_are_left_alone() {
    let mut sim = locked();
    sim.audio.open_session("z1", OUT, exe("Zoom"), 0.5);
    sim.audio.app_sets_volume("z1", 0.1);
    sim.run(5_000);
    assert!(close(sim.audio.volume_of("z1"), 0.1));
    assert_eq!(sim.audio.state().session_writes, 0);
}

#[test]
fn every_session_of_an_app_shares_its_rule() {
    let mut sim = locked();
    sim.audio.open_session("d2", OTHER, exe("Discord"), 1.0);
    sim.audio.open_session("d3", OUT, exe("Discord"), 0.2);
    sim.settle();
    assert!(close(sim.audio.volume_of("d2"), 0.7), "other device");
    assert!(close(sim.audio.volume_of("d3"), 0.7));
    assert!(sim.notices.is_empty(), "opening an app is quiet");
    sim.audio.app_sets_volume("d1", 1.0);
    sim.audio.app_sets_volume("d3", 1.0);
    sim.run(200);
    assert!(close(sim.audio.volume_of("d1"), 0.7));
    assert!(close(sim.audio.volume_of("d3"), 0.7));
    assert_eq!(sim.notices.len(), 1);
}

#[test]
fn a_locked_app_gets_its_volume_when_it_opens_again() {
    let mut sim = locked();
    sim.audio.close_session("d1");
    sim.settle();
    let apps = sim.snapshot().apps;
    assert_eq!(apps.len(), 1);
    assert!(apps[0].locked && !apps[0].running);
    assert!(close(apps[0].volume, 0.7));

    sim.audio.open_session("d9", OUT, exe("Discord"), 1.0);
    sim.settle();
    assert!(close(sim.audio.volume_of("d9"), 0.7));
    assert_eq!(sim.actions(), [LogAction::Applied]);
}

#[test]
fn an_update_that_moves_the_exe_keeps_the_lock() {
    let old = r"C:\Discord\app-1.0.9001\Discord.exe";
    let new = r"C:\Discord\app-1.0.9002\Discord.exe";
    let mut sim = Sim::start(desk(), Settings::default());
    sim.audio.open_session("a", OUT, at(old), 0.7);
    sim.settle();
    sim.command(lock(&old.to_lowercase()));
    // Another app that happens to share the name, while ours is running.
    sim.audio
        .open_session("b", OUT, at(r"D:\Other\Discord.exe"), 1.0);
    sim.settle();
    assert!(close(sim.audio.volume_of("b"), 1.0));
    sim.audio.close_session("a");
    sim.audio.close_session("b");
    sim.settle();
    sim.audio.open_session("c", OUT, at(new), 1.0);
    sim.settle();
    assert!(close(sim.audio.volume_of("c"), 0.7));
    let apps = sim.snapshot().apps;
    assert_eq!(apps.len(), 1, "one row, not an old and a new one");
    assert_eq!(apps[0].exe_path.as_deref(), Some(new));
}

#[test]
fn store_apps_and_system_sounds() {
    let store = |path: &str| AppIdentity {
        exe_path: Some(path.into()),
        package_family: Some("Spotify_abc".into()),
        system_sounds: false,
    };
    let system = AppIdentity {
        system_sounds: true,
        ..Default::default()
    };
    let mut sim = Sim::start(desk(), Settings::default());
    sim.audio
        .open_session("s", OUT, store(r"C:\v1\Spotify.exe"), 0.4);
    sim.audio.open_session("n", OUT, system, 0.3);
    sim.settle();
    sim.command(lock("pkg:spotify_abc"));
    sim.command(lock("system"));
    sim.audio.close_session("s");
    sim.audio
        .open_session("s2", OUT, store(r"C:\v2\Spotify.exe"), 1.0);
    sim.audio
        .open_session("s3", OUT, at(r"C:\desktop\Spotify.exe"), 1.0);
    sim.audio.app_sets_volume("n", 1.0);
    sim.run(200);
    assert!(close(sim.audio.volume_of("s2"), 0.4));
    assert!(close(sim.audio.volume_of("s3"), 1.0), "a different app");
    assert!(close(sim.audio.volume_of("n"), 0.3));
}

#[test]
fn one_app_at_two_volumes_on_two_devices() {
    let mut sim = locked();
    sim.command(Command::SetAppDevices {
        app: DISCORD.into(),
        devices: DeviceScope::Only(vec![OUT.into()]),
    });
    sim.audio.open_session("d2", OTHER, exe("Discord"), 0.3);
    sim.settle();
    assert!(close(sim.audio.volume_of("d2"), 0.3), "out of scope");

    sim.audio.steal_default(Flow::Output, OTHER);
    sim.settle();
    let apps = sim.snapshot().apps;
    assert_eq!(apps.len(), 1);
    assert!(!apps[0].locked);
    sim.command(lock(&apps[0].app));
    assert_eq!(sim.snapshot().rules.len(), 2);

    sim.audio.app_sets_volume("d1", 1.0);
    sim.audio.app_sets_volume("d2", 1.0);
    sim.run(200);
    assert!(close(sim.audio.volume_of("d1"), 0.7));
    assert!(close(sim.audio.volume_of("d2"), 0.3));
}

#[test]
fn the_slider_moves_the_lock_and_is_never_fought() {
    let mut sim = locked();
    for volume in [0.6, 0.5, 0.45] {
        let app = DISCORD.into();
        sim.command(Command::SetAppVolume { app, volume });
        sim.run(50);
    }
    sim.run(10_000);
    assert!(close(sim.audio.volume_of("d1"), 0.45));
    assert!(close(sim.engine.settings().apps[0].volume, 0.45));
    assert!(sim.notices.is_empty());

    // Without a lock the slider only moves the app.
    sim.audio.open_session("z", OUT, exe("Zoom"), 1.0);
    sim.settle();
    let app = r"c:\apps\zoom\zoom.exe".to_string();
    sim.command(Command::SetAppVolume { app, volume: 0.2 });
    assert!(close(sim.audio.volume_of("z"), 0.2));
    assert_eq!(sim.engine.settings().apps.len(), 1);
}

#[test]
fn keep_updates_the_lock() {
    let mut sim = locked();
    sim.audio.app_sets_volume("d1", 1.0);
    sim.run(200);
    let toast = sim.notices[0].toast();
    assert_eq!(toast.text, "Discord put back to 70%.");
    sim.command(toast.buttons[0].command.clone().unwrap());
    assert!(close(sim.audio.volume_of("d1"), 1.0));
    sim.run(10_000);
    assert!(close(sim.audio.volume_of("d1"), 1.0));
    assert_eq!(sim.actions(), [LogAction::PutBack, LogAction::Kept]);
}

#[test]
fn ducking_is_left_alone_for_thirty_seconds() {
    let mut sim = locked();
    sim.audio.set_mic_users(MIC, &["Zoom"]);
    // Turned down, then back up by itself: nothing happens.
    sim.audio.app_sets_volume("d1", 0.2);
    sim.run(10_000);
    assert!(close(sim.audio.volume_of("d1"), 0.2));
    sim.audio.app_sets_volume("d1", 0.7);
    sim.run(60_000);
    assert_eq!(sim.audio.state().session_writes, 0);
    assert_eq!(sim.engine.next_deadline(), None);

    // Turned down and left there: restored after 30 seconds.
    sim.audio.app_sets_volume("d1", 0.2);
    sim.run(29_000);
    assert!(close(sim.audio.volume_of("d1"), 0.2));
    sim.run(2_000);
    assert!(close(sim.audio.volume_of("d1"), 0.7));

    // Turned up is not ducking, and neither is an app with its own mic.
    sim.audio.app_sets_volume("d1", 1.0);
    sim.run(200);
    assert!(close(sim.audio.volume_of("d1"), 0.7));
    sim.audio.set_mic_users(MIC, &["Discord"]);
    sim.audio.app_sets_volume("d1", 0.2);
    sim.run(200);
    assert!(close(sim.audio.volume_of("d1"), 0.7));
}

#[test]
fn ducking_can_be_turned_off() {
    let mut sim = locked();
    let mut advanced = sim.engine.settings().advanced.clone();
    advanced.allow_ducking = false;
    sim.command(Command::SetAdvanced { advanced });
    sim.audio.set_mic_users(MIC, &["Zoom"]);
    sim.audio.app_sets_volume("d1", 0.2);
    sim.run(200);
    assert!(close(sim.audio.volume_of("d1"), 0.7));
}

#[test]
fn a_fighting_app_wins_unless_the_lock_is_aggressive() {
    let fight = |sim: &mut Sim| {
        for _ in 0..40 {
            sim.audio.app_sets_volume("d1", 1.0);
            sim.run(250);
        }
    };
    let mut sim = locked();
    fight(&mut sim);
    assert_eq!(sim.audio.state().session_writes, 5);
    assert!(close(sim.audio.volume_of("d1"), 1.0));
    let warning = sim.snapshot().apps[0].warning.clone();
    assert_eq!(
        warning.as_deref(),
        Some("Something keeps changing Discord's volume")
    );

    sim.command(Command::SetAppMode {
        app: DISCORD.into(),
        mode: LockMode::Aggressive,
    });
    let before = sim.audio.state().session_writes;
    fight(&mut sim);
    let writes = sim.audio.state().session_writes - before;
    // Five at the normal pace, then at most two a second.
    assert!((10..=25).contains(&writes), "{writes} in 10 seconds");
    sim.run(1_000);
    assert!(close(sim.audio.volume_of("d1"), 0.7));
}

#[test]
fn ignored_apps_are_never_touched() {
    let mut sim = locked();
    let apps = vec!["discord.EXE".to_string()];
    sim.command(Command::SetIgnoredApps { apps });
    sim.audio.app_sets_volume("d1", 0.1);
    sim.audio.open_session("d2", OUT, exe("Discord"), 1.0);
    sim.system(SystemEvent::Resumed);
    sim.run(10_000);
    assert!(close(sim.audio.volume_of("d1"), 0.1));
    assert!(close(sim.audio.volume_of("d2"), 1.0));
}

#[test]
fn a_browsed_app_waits_until_it_opens() {
    let mut sim = Sim::start(desk(), Settings::default());
    sim.command(Command::AddAppRule {
        matches: AppMatch {
            exe_path: Some(r"C:\Apps\Game\Game.exe".into()),
            exe_name: Some("Game.exe".into()),
            ..Default::default()
        },
        name: "Game".into(),
        volume: 0.5,
    });
    sim.audio.open_session("g", OUT, exe("Game"), 1.0);
    sim.settle();
    assert!(close(sim.audio.volume_of("g"), 0.5));
}

#[test]
fn nothing_moves_while_paused() {
    let mut sim = locked();
    sim.command(Command::Pause { minutes: Some(5) });
    sim.audio.app_sets_volume("d1", 1.0);
    sim.audio.open_session("d2", OUT, exe("Discord"), 1.0);
    sim.run(60_000);
    assert_eq!(sim.audio.state().session_writes, 0);
    sim.command(Command::Resume);
    sim.run(3_100);
    assert!(close(sim.audio.volume_of("d1"), 0.7));
    assert!(close(sim.audio.volume_of("d2"), 0.7));
    assert!(sim.notices.is_empty());
}
