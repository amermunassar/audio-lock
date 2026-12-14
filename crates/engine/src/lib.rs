//! The Audio Lock engine: rules, settings and history, with no Windows calls.
//!
//! `Engine` is a plain state machine. It is told what happened (`handle`,
//! `command`, `tick`) and when, and talks to audio only through the
//! `AudioBackend` and `DeviceSwitcher` traits. `Worker` runs it on one thread.

pub mod activity;
pub mod applog;
mod apps;
pub mod backend;
pub mod command;
mod devices;
pub mod engine;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod guard;
mod mic;
pub mod notify;
pub mod settings;
pub mod state;
pub mod store;
pub mod text;
pub mod types;
pub mod worker;

pub use backend::{AudioBackend, BackendError, DeviceSwitcher, EventSink};
pub use command::Command;
pub use engine::{Engine, Output};
pub use settings::Settings;
pub use types::*;
