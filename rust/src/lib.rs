mod account;
mod installer;
#[cfg(all(any(windows, target_os = "macos"), feature = "gui"))]
mod microsoft;
#[cfg(all(any(windows, target_os = "macos"), feature = "gui"))]
mod microsoft_webview;
mod minecraft;
mod release;
mod settings;

#[cfg(all(any(windows, target_os = "macos"), feature = "gui"))]
mod ui;
#[cfg(all(any(windows, target_os = "macos"), feature = "gui"))]
pub use microsoft_webview::microsoft_window_if_requested;
#[cfg(all(any(windows, target_os = "macos"), feature = "gui"))]
pub use ui::run;

use anyhow::{Result, ensure};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Default)]
struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    fn check(&self) -> Result<()> {
        ensure!(!self.is_cancelled(), "Setup was cancelled.");
        Ok(())
    }

    fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}
