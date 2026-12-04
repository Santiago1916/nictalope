//! Features that own their state and reach the rest of the window through a narrow context.
//!
//! A feature implements [`Feature`] and is a field of [`Features`], listed once in
//! [`Features::all`]. The frame loop ticks it, draws its overlays, asks whether it owns the
//! keyboard and shuts it down on exit, so a new feature does not touch the `App` struct, `new()`,
//! the tick list, the overlay list, the keyboard chain or `on_exit`. Instead of `&mut App` it gets
//! [`Services`]: the config, a waker for the workers it starts, toasts, a read-only view of the
//! panes and [`Request`]s for what only the window can do.

use super::ui_kit_view::kit_for;
use super::*;
use crate::ui_kit::Kit;
use crate::waker::Waker;

/// One self-contained part of the window. Every method has a default, so a feature implements
/// only what it uses.
pub(super) trait Feature {
    /// Every frame, before drawing.
    fn tick(&mut self, _cx: &mut Services) {}
    /// Its windows over everything else (after the main view and the docked panels).
    fn overlay(&mut self, _ui: &mut egui::Ui, _cx: &mut Services) {}
    /// Whether it takes the keyboard: global shortcuts still run, nothing reaches the terminal.
    fn owns_keyboard(&self) -> bool {
        false
    }
    /// When the window closes.
    fn shutdown(&mut self) {}
}

/// Every feature of the window. Adding one is a field here and a line in `all`.
#[derive(Default)]
pub(super) struct Features {
    /// System, RAM, disk and session metrics (docked panel).
    pub(super) sysmetrics: system_metrics_view::SystemMetrics,
}

impl Features {
    /// In tick and overlay order.
    fn all(&mut self) -> [&mut dyn Feature; 1] {
        [&mut self.sysmetrics]
    }
}

/// What a feature may use of the window.
pub(super) struct Services<'a> {
    pub(super) cfg: &'a Config,
    /// For workers to ask for a frame when they have news.
    pub(super) wake: &'a Waker,
    /// The window's colors.
    pub(super) look: &'a Ui,
    theme: &'a Theme,
    pub(super) panes: Panes<'a>,
    toast: &'a mut Option<(String, Instant)>,
    requests: &'a mut Vec<Request>,
}

/// Something only the window can do; it runs right after the feature returns.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Request {
    /// Focus that pane (and its tab).
    FocusPane(PaneId),
    /// Open or close the usage and cost view (`⌘⇧U`).
    ToggleUsageMetrics,
}

impl Services<'_> {
    pub(super) fn toast(&mut self, msg: impl Into<String>) {
        *self.toast = Some((msg.into(), Instant::now()));
    }

    pub(super) fn request(&mut self, r: Request) {
        self.requests.push(r);
    }

    /// The UI kit with the window's colors (the same one `App::kit` gives).
    pub(super) fn kit(&self) -> Kit {
        kit_for(self.look, self.theme, self.cfg)
    }
}

/// A read-only view of the open panes.
#[derive(Clone, Copy)]
pub(super) struct Panes<'a> {
    tabs: &'a [Tab],
    panes: &'a HashMap<PaneId, Pane>,
    procs: &'a HashMap<PaneId, PaneProc>,
}

impl<'a> Panes<'a> {
    pub(super) fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    /// Pane ids in tab order, then layout order.
    pub(super) fn ordered(&self) -> Vec<PaneId> {
        self.tabs.iter().flat_map(|t| leaves(&t.root)).collect()
    }

    pub(super) fn get(&self, id: PaneId) -> Option<&'a Pane> {
        self.panes.get(&id)
    }

    pub(super) fn proc(&self, id: PaneId) -> Option<&'a PaneProc> {
        self.procs.get(&id)
    }

    pub(super) fn any_working(&self) -> bool {
        self.panes.values().any(|p| p.status == Status::Working)
    }
}

impl App {
    /// Runs `f` with the features and the services they may use, then carries out their requests.
    pub(super) fn with_features<R>(&mut self, f: impl FnOnce(&mut Features, &mut Services) -> R) -> R {
        let mut requests = Vec::new();
        let out = {
            let App { cfg, wake, ui, theme, tabs, panes, procs, toast, features, .. } = self;
            let mut cx =
                Services { cfg, wake, look: ui, theme, panes: Panes { tabs, panes, procs }, toast, requests: &mut requests };
            f(features, &mut cx)
        };
        for r in requests {
            match r {
                Request::FocusPane(id) => self.focus_pane(id),
                Request::ToggleUsageMetrics => self.toggle_metrics(),
            }
        }
        out
    }

    pub(super) fn features_tick(&mut self) {
        self.with_features(|fs, cx| fs.all().into_iter().for_each(|f| f.tick(cx)));
    }

    pub(super) fn features_overlay(&mut self, ui: &mut egui::Ui) {
        self.with_features(|fs, cx| fs.all().into_iter().for_each(|f| f.overlay(ui, cx)));
    }

    pub(super) fn features_own_keyboard(&mut self) -> bool {
        self.features.all().iter().any(|f| f.owns_keyboard())
    }

    pub(super) fn features_shutdown(&mut self) {
        self.features.all().into_iter().for_each(|f| f.shutdown());
    }
}
