//! A blocking call (`git`, `gh`, a CLI, disk) moved off the UI thread: it runs on its own thread
//! and the UI checks it every frame with [`Job::poll`], the way `checkpoints` already works. When the
//! call ends it asks for a frame, so the result shows up right away even with no other activity.

use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui;

/// Where a [`Job`] is.
#[derive(Debug, PartialEq, Eq)]
pub enum Poll<T> {
    Running,
    Done(T),
    /// The thread could not start or died without an answer (a panic).
    Lost,
}

pub struct Job<T> {
    rx: Receiver<T>,
}

impl<T: Send + 'static> Job<T> {
    /// Runs `work` on a thread called `name`.
    pub fn spawn(name: &str, ctx: &egui::Context, work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new().name(name.to_string()).spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
        Self { rx }
    }

    /// The result once it is there; after `Done` the job is spent (later polls say `Lost`).
    pub fn poll(&self) -> Poll<T> {
        match self.rx.try_recv() {
            Ok(v) => Poll::Done(v),
            Err(TryRecvError::Empty) => Poll::Running,
            Err(TryRecvError::Disconnected) => Poll::Lost,
        }
    }
}

/// Polls the job in `slot` and empties the slot when it finished (or was lost).
pub fn take<T: Send + 'static>(slot: &mut Option<Job<T>>) -> Option<T> {
    let polled = slot.as_ref()?.poll();
    match polled {
        Poll::Running => None,
        Poll::Done(v) => {
            *slot = None;
            Some(v)
        }
        Poll::Lost => {
            *slot = None;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait<T: Send + 'static>(slot: &mut Option<Job<T>>) -> Option<T> {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if let Some(v) = take(slot) {
                return Some(v);
            }
            if slot.is_none() {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn runs_off_the_calling_thread_and_hands_the_result_once() {
        let ctx = egui::Context::default();
        let caller = std::thread::current().id();
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let mut slot = Some(Job::spawn("test-job", &ctx, move || {
            let _ = gate_rx.recv();
            std::thread::current().id()
        }));
        assert!(take(&mut slot).is_none() && slot.is_some(), "still running");
        gate_tx.send(()).unwrap();
        let ran_on = wait(&mut slot).expect("finished");
        assert_ne!(ran_on, caller);
        assert!(slot.is_none(), "spent after the result");
    }

    #[test]
    fn a_panicking_job_is_lost_not_stuck() {
        let ctx = egui::Context::default();
        let mut slot: Option<Job<u8>> = Some(Job::spawn("test-job-panic", &ctx, || panic!("boom")));
        assert_eq!(wait(&mut slot), None);
        assert!(slot.is_none());
    }
}
