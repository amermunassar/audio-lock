//! Messages on the named pipe: one JSON object per line, UTF-8.

use audiolock_engine::activity::LogEntry;
use audiolock_engine::state::Snapshot;
use audiolock_engine::Command;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Page {
    Flyout,
    Settings,
    Activity,
    FirstRun,
}

impl Page {
    pub fn name(self) -> &'static str {
        match self {
            Self::Flyout => "flyout",
            Self::Settings => "settings",
            Self::Activity => "activity",
            Self::FirstRun => "firstRun",
        }
    }
}

/// The tray icon's place on screen, in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Anchor {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ToUi<'a> {
    Show { page: Page, anchor: Anchor },
    Snapshot { data: &'a Snapshot },
    Meter { peak: f32 },
    Activity { entries: &'a [LogEntry] },
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum FromUi {
    Command { command: Command },
    Meter { on: bool },
    Activity,
    ClearActivity,
}

impl ToUi<'_> {
    pub fn line(&self) -> String {
        let mut line = serde_json::to_string(self).expect("messages always serialize");
        line.push('\n');
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_windows_send() {
        let read = |text| serde_json::from_str::<FromUi>(text);
        let pause = r#"{"type":"command","command":{"cmd":"pause","minutes":5}}"#;
        let command = Command::Pause { minutes: Some(5) };
        assert_eq!(read(pause).unwrap(), FromUi::Command { command });
        let forever = r#"{"type":"command","command":{"cmd":"pause","minutes":null}}"#;
        let command = Command::Pause { minutes: None };
        assert_eq!(read(forever).unwrap(), FromUi::Command { command });
        assert_eq!(read(r#"{"type":"activity"}"#).unwrap(), FromUi::Activity);
        assert!(read(r#"{"type":"format disk"}"#).is_err());
    }

    #[test]
    fn writes_one_line_per_message() {
        let show = ToUi::Show {
            page: Page::FirstRun,
            anchor: Anchor::default(),
        };
        assert_eq!(
            show.line(),
            "{\"type\":\"show\",\"page\":\"firstRun\",\"anchor\":{\"left\":0,\"top\":0,\"right\":0,\"bottom\":0}}\n"
        );
    }
}
