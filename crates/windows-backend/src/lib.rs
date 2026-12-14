//! The real audio layer: Windows Core Audio through COM.
//!
//! Everything here runs on the engine's worker thread, except the callbacks in
//! `callbacks.rs`, which Windows calls on its own threads and which only post
//! an event.

#![cfg(windows)]

mod backend;
mod callbacks;
pub mod clock;
pub mod device_switcher;
mod process;
mod util;

use std::sync::Arc;

use audiolock_engine::worker::{Factory, Parts};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

pub use backend::WindowsAudio;
pub use device_switcher::PolicyConfigSwitcher;

/// Builds the audio layer on the thread that will use it.
pub fn factory() -> Factory {
    Arc::new(|sink| {
        init_com()?;
        Ok(Parts {
            backend: Box::new(WindowsAudio::new(sink)),
            switcher: Box::new(PolicyConfigSwitcher::default()),
        })
    })
}

/// Joins this thread to the multithreaded COM apartment, where Core Audio
/// objects can be used from any callback thread.
pub fn init_com() -> audiolock_engine::backend::Result<()> {
    let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    result.ok().map_err(util::to_backend)
}
