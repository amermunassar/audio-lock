//! Windows toast notifications with working buttons.
//!
//! An app without a Store package needs a registered identity before Windows
//! shows its toasts. That is one per-user registry key; no admin rights.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use audiolock_engine::notify::Toast;
use audiolock_engine::Command;
use windows::core::{IInspectable, Interface, Result, HSTRING};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::UI::Notifications::{
    ToastActivatedEventArgs, ToastNotification, ToastNotificationManager,
};

use crate::registry;

const APP_ID: &str = "AudioLock.App";
/// Windows drops a button click if the toast object behind it is gone, so
/// keep the recent ones. They can still be clicked in the notification center.
const KEEP: usize = 12;

pub struct Toasts {
    recent: Mutex<VecDeque<ToastNotification>>,
    on_click: Arc<dyn Fn(Command) + Send + Sync>,
}

impl Toasts {
    pub fn new(on_click: impl Fn(Command) + Send + Sync + 'static) -> Self {
        Self {
            recent: Mutex::default(),
            on_click: Arc::new(on_click),
        }
    }

    /// Registers the name Windows shows on our toasts.
    pub fn register() -> Result<()> {
        let key = format!(r"Software\Classes\AppUserModelId\{APP_ID}");
        registry::set_string(&key, "DisplayName", "Audio Lock")?;
        unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(APP_ID)) }
    }

    pub fn show(&self, toast: &Toast) -> Result<()> {
        let document = XmlDocument::new()?;
        document.LoadXml(&HSTRING::from(xml(toast)))?;
        let notification = ToastNotification::CreateToastNotification(&document)?;
        let on_click = self.on_click.clone();
        notification.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |_, args| {
                let args = args.ok()?.cast::<ToastActivatedEventArgs>()?;
                // Empty for "OK" and for a click on the toast itself.
                let command = serde_json::from_str(&args.Arguments()?.to_string());
                if let Ok(command) = command {
                    on_click(command);
                }
                Ok(())
            },
        ))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?
            .Show(&notification)?;
        let mut recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        recent.push_back(notification);
        if recent.len() > KEEP {
            recent.pop_front();
        }
        Ok(())
    }
}

fn xml(toast: &Toast) -> String {
    let mut actions = String::new();
    for button in &toast.buttons {
        let label = escape(&button.label);
        actions += &match &button.command {
            Some(command) => {
                let json = serde_json::to_string(command).expect("commands always serialize");
                let arguments = escape(&json);
                format!(r#"<action content="{label}" arguments="{arguments}"/>"#)
            }
            None => format!(
                r#"<action content="{label}" arguments="dismiss" activationType="system"/>"#
            ),
        };
    }
    format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>Audio Lock</text><text>{}</text></binding></visual><actions>{actions}</actions><audio silent="true"/></toast>"#,
        escape(&toast.text)
    )
}

/// Device and app names come from other software, so nothing goes in raw.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '"' => out += "&quot;",
            '\'' => out += "&apos;",
            // Not allowed in XML at all.
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiolock_engine::notify::ToastButton;

    #[test]
    fn names_cannot_break_out_of_the_markup() {
        let toast = Toast {
            text: "\"A\" <b> & 'C'\u{7} keeps changing".into(),
            buttons: vec![ToastButton {
                label: "Keep 43% instead".into(),
                command: Some(Command::KeepMicLevel {
                    device: "{0.0.1}.{a}".into(),
                    level: 0.43,
                }),
            }],
        };
        let xml = xml(&toast);
        assert!(xml.contains("&quot;A&quot; &lt;b&gt; &amp; &apos;C&apos;  keeps"));
        assert!(xml.contains("{&quot;cmd&quot;:&quot;keepMicLevel&quot;"));
        assert!(!xml.contains("<b>"));
    }
}
