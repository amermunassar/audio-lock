//! Loads, saves and migrates `settings.json`.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::settings::{Settings, VERSION};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadStatus {
    Loaded,
    /// No file: show the first-run window.
    FirstRun,
    /// The file could not be read. It is kept as `settings.broken.json`.
    Broken,
    Migrated,
    /// Written by a newer version. Left untouched; nothing is saved.
    Newer,
}

/// `MIGRATIONS[n]` turns a version n+1 document into version n+2.
pub type Migration = fn(&mut Value);
const MIGRATIONS: &[Migration] = &[];

pub struct SettingsStore {
    path: PathBuf,
    read_only: bool,
}

impl SettingsStore {
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join("settings.json"),
            read_only: false,
        }
    }

    pub fn read_only(&self) -> bool {
        self.read_only
    }

    pub fn load(&mut self) -> io::Result<(Settings, LoadStatus)> {
        self.load_with(MIGRATIONS, VERSION)
    }

    fn load_with(
        &mut self,
        migrations: &[Migration],
        current: u64,
    ) -> io::Result<(Settings, LoadStatus)> {
        let text = match fs::read(&self.path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok((Settings::default(), LoadStatus::FirstRun));
            }
            Err(e) => return Err(e),
        };
        match parse(&text, migrations, current) {
            Parsed::Good { settings, from } if from == current => {
                Ok((*settings, LoadStatus::Loaded))
            }
            Parsed::Good { settings, from } => {
                fs::write(
                    self.path.with_file_name(format!("settings.v{from}.bak")),
                    &text,
                )?;
                self.save(&settings)?;
                Ok((*settings, LoadStatus::Migrated))
            }
            Parsed::Newer => {
                self.read_only = true;
                Ok((Settings::default(), LoadStatus::Newer))
            }
            Parsed::Bad(_) => {
                fs::rename(&self.path, self.path.with_file_name("settings.broken.json"))?;
                Ok((Settings::default(), LoadStatus::Broken))
            }
        }
    }

    /// Writes to a temporary file and renames it into place.
    pub fn save(&self, settings: &Settings) -> io::Result<()> {
        if self.read_only {
            return Ok(());
        }
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let temp = self.path.with_file_name("settings.json.tmp");
        let mut file = fs::File::create(&temp)?;
        file.write_all(export(settings).as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, &self.path)
    }
}

pub fn export(settings: &Settings) -> String {
    serde_json::to_string_pretty(settings).expect("settings always serialize")
}

/// Reads an exported file. Errors are shown to the user.
pub fn import(text: &str) -> Result<Settings, String> {
    match parse(text, MIGRATIONS, VERSION) {
        Parsed::Good { settings, .. } => Ok(*settings),
        Parsed::Newer => Err("This file is from a newer version of Audio Lock.".into()),
        Parsed::Bad(why) => Err(format!("This isn't a valid settings file: {why}")),
    }
}

enum Parsed {
    Good { settings: Box<Settings>, from: u64 },
    Newer,
    Bad(String),
}

fn parse(text: &str, migrations: &[Migration], current: u64) -> Parsed {
    let text = text.trim_start_matches('\u{feff}');
    let mut value: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return Parsed::Bad(e.to_string()),
    };
    let Some(from) = value.get("version").and_then(Value::as_u64) else {
        return Parsed::Bad("no version number".into());
    };
    if from > current {
        return Parsed::Newer;
    }
    if from == 0 {
        return Parsed::Bad("unknown version".into());
    }
    for version in from..current {
        migrations[version as usize - 1](&mut value);
        value["version"] = (version + 1).into();
    }
    match serde_json::from_value::<Settings>(value) {
        Ok(mut settings) => {
            settings.sanitize();
            Parsed::Good {
                settings: Box::new(settings),
                from,
            }
        }
        Err(e) => Parsed::Bad(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("audiolock-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const SPEC_EXAMPLE: &str = r#"{
      "version": 1, "paused": false,
      "output": { "locked": true, "priority": [
          { "id": "{0.0.0.00000000}.{a1b2}", "name": "HyperX Cloud II" },
          { "id": "{0.0.0.00000000}.{c3d4}", "name": "Speakers (Realtek)" } ],
        "communicationsFollowsDefault": true },
      "mic": { "locked": true, "priority": [
          { "id": "{0.0.1.00000000}.{e5f6}", "name": "HyperX Cloud II mic", "level": 0.80, "lockLevel": true } ],
        "lockMute": false },
      "apps": [
        { "match": { "exeName": "Discord.exe" }, "volume": 0.70, "devices": "all" },
        { "match": { "packageFamily": "SpotifyAB.SpotifyMusic_zpdnekdrzrea0" }, "volume": 0.35, "devices": ["x"] } ],
      "ignoredApps": [ "obs64.exe" ],
      "notifications": "every",
      "advanced": { "revertWaitMs": 150, "deviceSettleMs": 1500, "maxReverts": 5,
        "revertWindowSeconds": 10, "backOffSeconds": 60, "allowDucking": true, "lockMasterVolume": false }
    }"#;

    #[test]
    fn reads_the_example_from_the_spec() {
        let s = import(SPEC_EXAMPLE).unwrap();
        assert!(s.output.locked && s.output.communications_follows_default);
        assert_eq!(s.output.priority.len(), 2);
        assert_eq!(s.mic.device.priority[0].level, Some(0.8));
        assert!(s.mic.device.priority[0].lock_level && s.mic.follow_default);
        assert_eq!(s.apps[0].devices, DeviceScope::default());
        assert_eq!(s.apps[1].devices, DeviceScope::Only(vec!["x".into()]));
        assert_eq!(import(&export(&s)).unwrap(), s);
        assert!(export(&s).contains("\"devices\": \"all\""));
    }

    #[test]
    fn saves_and_loads() {
        let dir = TempDir::new("save");
        let mut store = SettingsStore::new(&dir.0.join("new"));
        let (mut s, status) = store.load().unwrap();
        assert_eq!(status, LoadStatus::FirstRun);
        s.mic.shared_level = Some(0.5);
        store.save(&s).unwrap();
        store.save(&s).unwrap();
        assert_eq!(store.load().unwrap(), (s, LoadStatus::Loaded));
        assert!(!dir.0.join("new/settings.json.tmp").exists());
    }

    #[test]
    fn a_corrupt_file_is_set_aside() {
        let dir = TempDir::new("broken");
        fs::write(dir.0.join("settings.json"), "{ not json").unwrap();
        let mut store = SettingsStore::new(&dir.0);
        assert_eq!(store.load().unwrap().1, LoadStatus::Broken);
        let kept = fs::read_to_string(dir.0.join("settings.broken.json")).unwrap();
        assert_eq!(kept, "{ not json");
        assert_eq!(store.load().unwrap().1, LoadStatus::FirstRun);
    }

    #[test]
    fn a_newer_file_is_never_touched() {
        let dir = TempDir::new("newer");
        let text = r#"{"version": 99, "future": true}"#;
        fs::write(dir.0.join("settings.json"), text).unwrap();
        let mut store = SettingsStore::new(&dir.0);
        assert_eq!(store.load().unwrap().1, LoadStatus::Newer);
        assert!(store.read_only());
        store.save(&Settings::default()).unwrap();
        assert_eq!(
            fs::read_to_string(dir.0.join("settings.json")).unwrap(),
            text
        );
    }

    /// There are no real migrations yet, so this drives the mechanism with two
    /// invented ones.
    #[test]
    fn migrations_run_in_order_and_keep_a_backup() {
        fn one_to_two(v: &mut Value) {
            v["notifications"] = "daily".into();
        }
        fn two_to_three(v: &mut Value) {
            assert_eq!(v["version"], 2);
            assert_eq!(v["notifications"], "daily");
            v["ignoredApps"] = serde_json::json!(["a.exe"]);
        }
        let dir = TempDir::new("migrate");
        fs::write(dir.0.join("settings.json"), r#"{"version": 1}"#).unwrap();
        let mut store = SettingsStore::new(&dir.0);
        let (s, status) = store.load_with(&[one_to_two, two_to_three], 3).unwrap();
        assert_eq!(status, LoadStatus::Migrated);
        assert_eq!((s.version, s.notifications), (3, NotifyLevel::Daily));
        assert_eq!(s.ignored_apps, ["a.exe"]);
        assert!(dir.0.join("settings.v1.bak").exists());
    }

    #[test]
    fn dangerous_values_are_clamped() {
        let s = import(
            r#"{"version":1,"mic":{"sharedLevel":7.5},
               "advanced":{"revertWaitMs":0,"maxReverts":100000,"backOffSeconds":0},
               "apps":[{"match":{},"volume":0.5}]}"#,
        )
        .unwrap();
        assert_eq!(s.mic.shared_level, Some(1.0));
        assert_eq!(s.advanced.revert_wait_ms, 50);
        assert_eq!(s.advanced.max_reverts, 20);
        assert_eq!(s.advanced.back_off_seconds, 5);
        assert!(s.apps.is_empty());
    }
}
