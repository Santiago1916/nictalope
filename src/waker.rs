//! How a background thread tells the window it has news, without depending on egui.
//!
//! Workers take a [`Waker`] and call it after publishing a result (on a channel or behind a
//! mutex); the window builds one from its egui context with [`repaint`] and draws a frame.

use std::sync::Arc;

/// Wakes the window so it draws a frame and picks up what a worker published.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// A waker that asks egui for a new frame.
pub fn repaint(ctx: &eframe::egui::Context) -> Waker {
    let ctx = ctx.clone();
    Arc::new(move || ctx.request_repaint())
}

/// A waker that does nothing, for tests.
#[cfg(test)]
pub fn noop() -> Waker {
    Arc::new(|| {})
}
