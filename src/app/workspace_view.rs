//! The workspace beside the sidebar: the main view in the center and the docked panels around it.
//!
//! What goes where is decided in `crate::dock` (tested without egui); this file only collects
//! what is open and draws it. A new docked panel adds a line to `docked` and its body to
//! `dock_body`; a new main view adds a `MainView` variant.

use super::*;
use crate::browser::Dock;
use crate::dock::{self, Edge, Panel, Slot};

/// What fills the terminal area. Only one at a time: the first open one, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MainView {
    IdeDiff,
    Review,
    Compare,
    Reader,
    Metrics,
    Flight,
    Schedule,
    Terminals,
}

impl App {
    pub(super) fn main_view(&self) -> MainView {
        if self.ide_diff_visible() {
            MainView::IdeDiff
        } else if self.review.is_some() {
            MainView::Review
        } else if self.comparing() {
            MainView::Compare
        } else if self.reader.is_some() {
            MainView::Reader
        } else if self.metrics.is_some() {
            MainView::Metrics
        } else if self.flight.is_some() {
            MainView::Flight
        } else if self.schedule_open() {
            MainView::Schedule
        } else {
            MainView::Terminals
        }
    }

    pub(super) fn main_view_ui(&mut self, ui: &mut egui::Ui) {
        match self.main_view() {
            MainView::IdeDiff => self.ide_diff_ui(ui),
            MainView::Review => self.review_ui(ui),
            MainView::Compare => self.compare_ui(ui),
            MainView::Reader => self.reader_ui(ui),
            MainView::Metrics => self.metrics_ui(ui),
            MainView::Flight => self.flight_ui(ui),
            MainView::Schedule => self.schedule_ui(ui),
            MainView::Terminals => self.terminals(ui),
        }
    }

    /// The open docked panels, outermost first: system metrics, then the browser, then notes.
    fn docked(&self) -> Vec<dock::Open> {
        let mut open = Vec::new();
        let sysmetrics = &self.features.sysmetrics;
        if sysmetrics.shown(&self.cfg) {
            let edge = if sysmetrics.dock_left { Edge::Left } else { Edge::Right };
            open.push(dock::Open { panel: Panel::SystemMetrics, edge, size: self.cfg.system_metrics.width });
        }
        if self.browser_open() {
            let (edge, size) = match self.browser_dock() {
                Dock::Right => (Edge::Right, self.cfg.browser.size),
                Dock::Bottom => (Edge::Bottom, self.cfg.browser.size * 0.65),
            };
            open.push(dock::Open { panel: Panel::Browser, edge, size });
        }
        if self.features.notes.shown(&self.cfg) {
            open.push(dock::Open { panel: Panel::Notes, edge: Edge::Right, size: self.cfg.notes.width });
        }
        open
    }

    /// Whether `panel` is a tab next to other open panels (toggling it then brings it to the front).
    pub(super) fn dock_shared(&self, panel: Panel) -> bool {
        dock::plan(&self.docked()).iter().any(|s| s.shared_with_others(panel))
    }

    /// Toggles notes; when they are a tab behind another docked panel, brings them to the front
    /// instead of closing them.
    pub(super) fn toggle_notes(&mut self) {
        if self.features.notes.shown(&self.cfg) && self.dock_shared(Panel::Notes) && self.inspector_tab != Panel::Notes {
            self.inspector_tab = Panel::Notes;
            return;
        }
        self.with_features(|fs, cx| fs.notes.toggle(cx));
    }

    /// Draws the docked panels, sharing the room so they never squash the terminals.
    pub(super) fn side_panels(&mut self, ui: &mut egui::Ui) {
        for slot in dock::plan(&self.docked()) {
            self.dock_slot(ui, &slot);
        }
    }

    fn dock_slot(&mut self, ui: &mut egui::Ui, slot: &Slot) {
        let active = slot.active(self.inspector_tab);
        if slot.shared() {
            self.inspector_tab = active;
        }
        let room = if slot.edge == Edge::Bottom { ui.available_height() } else { ui.available_width() };
        let size = slot.sizing(active, room);
        let panel = match slot.edge {
            Edge::Left => egui::Panel::left(slot.id),
            Edge::Right => egui::Panel::right(slot.id),
            Edge::Bottom => egui::Panel::bottom(slot.id),
        };
        panel
            .resizable(true)
            .default_size(size.default)
            .size_range(size.min..=size.max)
            .show_separator_line(true)
            .frame(egui::Frame::new().fill(self.ui.chrome).inner_margin(Margin::same(0)))
            .show(ui, |ui| {
                if slot.tabs.len() > 1 {
                    self.dock_tabs(ui, slot, active);
                }
                // A tab clicked this frame shows right away.
                let shown = if slot.shared() { slot.active(self.inspector_tab) } else { active };
                self.dock_body(ui, shown, slot.edge);
            });
    }

    /// Tabs on top when several panels share a slot, to switch without squashing the terminals.
    fn dock_tabs(&mut self, ui: &mut egui::Ui, slot: &Slot, active: Panel) {
        let (text_col, muted, surface) = (self.ui.text, self.ui.muted, self.ui.surface);
        egui::Frame::new().fill(self.ui.chrome).inner_margin(Margin::symmetric(8, 4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                for panel in slot.panels() {
                    let selected = panel == active;
                    let btn = egui::Button::new(RichText::new(dock_label(panel)).size(ui_kit::TEXT_BODY).color(if selected {
                        text_col
                    } else {
                        muted
                    }))
                    .fill(if selected { surface } else { Color32::TRANSPARENT });
                    if ui.add(btn).clicked() {
                        self.inspector_tab = panel;
                    }
                }
            });
        });
        ui.separator();
    }

    fn dock_body(&mut self, ui: &mut egui::Ui, panel: Panel, edge: Edge) {
        match panel {
            Panel::SystemMetrics => self.with_features(|fs, cx| fs.sysmetrics.body(ui, cx)),
            Panel::Browser => self.browser_body(ui, if edge == Edge::Bottom { Dock::Bottom } else { Dock::Right }),
            Panel::Notes => self.with_features(|fs, cx| fs.notes.body(ui, cx)),
        }
    }
}

fn dock_label(panel: Panel) -> String {
    match panel {
        Panel::SystemMetrics => format!("📊 {}", t("sysmetrics.tab")),
        Panel::Browser => format!("🌐 {}", t("browser.tab")),
        Panel::Notes => format!("✎ {}", t("notes.title")),
    }
}
