//! Docked panel with live system, storage and session metrics (RAM, CPU, disk usage of Níctalope
//! and the open projects, and session timings). Toggled from the status bar next to Browser and
//! Notes.
//!
//! It is a [`Feature`]: it owns its state and reaches the window through [`Services`] (the config,
//! the panes, toasts and [`Request`]s) instead of `&mut App`.

use std::path::PathBuf;
use std::time::{Instant, SystemTime};

use eframe::egui::{self, Align, Color32, CornerRadius, CursorIcon, FontId, Layout, Margin, Rect, RichText, Sense, Stroke, vec2};

use crate::config::Config;
use crate::i18n::{t, tf};
use crate::pane::Status;
use crate::platform;
use crate::system_metrics::{self, Leftover, LeftoverKind, Monitor, PaneInput, SystemSnapshot};
use crate::ui_kit;

use super::feature::{Feature, Panes, Request, Services};
use super::helpers::truncate;

pub(super) struct SystemMetrics {
    visible: bool,
    pub(super) dock_left: bool,
    monitor: Option<Monitor>,
    started_at: Instant,
    last_tick: Instant,
    working_secs: f64,
    idle_secs: f64,
    /// What the user asked to clean, waiting for the confirmation.
    confirm_clean: Option<CleanTarget>,
}

/// Something the panel can clean, shown in the confirmation before anything is deleted.
#[derive(Clone, Debug)]
enum CleanTarget {
    /// A top-level entry of the data folder (see `system_metrics::CLEANABLE_DATA_ITEMS`).
    Data {
        name: String,
        path: PathBuf,
        bytes: u64,
    },
    Leftover(Leftover),
}

impl Default for SystemMetrics {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            visible: false,
            dock_left: false,
            monitor: None,
            started_at: now,
            last_tick: now,
            working_secs: 0.0,
            idle_secs: 0.0,
            confirm_clean: None,
        }
    }
}

impl Feature for SystemMetrics {
    /// Accumulates session working/idle time and feeds the open panes to the background sampler.
    fn tick(&mut self, cx: &mut Services) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64().min(5.0);
        self.last_tick = now;

        if cx.panes.any_working() {
            self.working_secs += dt;
        } else {
            self.idle_secs += dt;
        }

        if self.shown(cx.cfg) {
            let inputs = inputs(cx.panes);
            if let Some(m) = &self.monitor {
                m.update_inputs(inputs);
            } else {
                self.monitor = Some(Monitor::start(cx.wake.clone(), inputs));
            }
        }
    }

    fn shutdown(&mut self) {
        self.monitor = None;
    }
}

/// What the sampler measures: every open pane, in tab order.
fn inputs(panes: Panes) -> Vec<PaneInput> {
    let mut out = Vec::new();
    for id in panes.ordered() {
        let Some(pane) = panes.get(id) else { continue };
        let proc = panes.proc(id);
        let cwd = proc.and_then(|p| p.cwd.clone());
        let label = cwd
            .as_ref()
            .and_then(|c| c.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("#{id}"));
        out.push(PaneInput {
            pane_id: id,
            label,
            agent: proc.and_then(|p| p.agent).map(str::to_string),
            shell_pid: (pane.shell_pid > 0).then_some(pane.shell_pid),
            cwd,
            working: pane.status == Status::Working,
        });
    }
    out
}

impl SystemMetrics {
    /// Whether the panel is docked (it is off when the config disables it).
    pub(super) fn shown(&self, cfg: &Config) -> bool {
        cfg.system_metrics.enabled && self.visible
    }

    pub(super) fn toggle(&mut self, cx: &mut Services) {
        if !cx.cfg.system_metrics.enabled {
            return;
        }
        if self.visible {
            self.visible = false;
            self.monitor = None;
            return;
        }
        self.visible = true;
        self.monitor = Some(Monitor::start(cx.wake.clone(), inputs(cx.panes)));
    }

    /// Body of the System & Storage metrics panel.
    pub(super) fn body(&mut self, ui: &mut egui::Ui, cx: &mut Services) {
        let panel_w = ui.available_width().clamp(240.0, 720.0);
        ui.set_max_width(panel_w);
        let snap: SystemSnapshot = self.monitor.as_ref().map(Monitor::snapshot).unwrap_or_default();
        let kit = cx.kit();
        let c = cx.look;

        let mut close = false;
        let mut toggle_dock = false;
        let mut refresh_disk = false;
        let mut open_cost_view = false;
        let mut focus_pane_id = None;
        let mut open_path = None;
        let mut sweep_repo = None;
        let mut clean_target = None;

        // Header bar.
        egui::Frame::new().fill(c.chrome).inner_margin(Margin::symmetric(10, 7)).show(ui, |ui| {
            ui.set_max_width((panel_w - 20.0).max(200.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("📊 {}", t("sysmetrics.title"))).size(ui_kit::TEXT_TITLE).strong().color(c.text));
                if snap.scanning_disk {
                    ui.add(egui::Spinner::new().size(11.0).color(c.muted));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if kit.close_button(ui, t("a11y.close")) {
                        close = true;
                    }
                    let move_tip = if self.dock_left { t("sysmetrics.move_right") } else { t("sysmetrics.move_left") };
                    if kit.icon_button(ui, "⇄", move_tip).clicked() {
                        toggle_dock = true;
                    }
                    if kit.icon_button(ui, "↻", t("sysmetrics.refresh")).clicked() {
                        refresh_disk = true;
                    }
                    let cost_btn =
                        egui::Button::new(RichText::new(t("sysmetrics.open_costs")).size(ui_kit::TEXT_SMALL).color(c.accent))
                            .fill(c.accent.gamma_multiply(0.12))
                            .stroke(Stroke::new(1.0, c.accent.gamma_multiply(0.35)))
                            .corner_radius(CornerRadius::same(4));
                    if ui
                        .add(cost_btn)
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(t("sysmetrics.open_costs_tip"))
                        .clicked()
                    {
                        open_cost_view = true;
                    }
                });
            });
        });
        ui.separator();

        let inner_w = (panel_w - 28.0).max(200.0);
        let card_w = ((inner_w - 52.0) / 2.0).max(90.0);
        let bar_w_card = (inner_w - 20.0).max(120.0);

        egui::ScrollArea::vertical().id_salt("sysmetrics-scroll").max_width(panel_w).auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
                ui.set_max_width(inner_w);

                // ── 1. Summary cards (2x2 grid: RAM, Disk, Uptime, Activity) ──
                let total_ram = snap.app_mem_bytes.saturating_add(snap.panes_mem_bytes);
                let total_cpu = snap.app_cpu_pct + snap.panes_cpu_pct;
                let uptime = self.started_at.elapsed().as_secs();
                let work_s = self.working_secs as u64;
                let idle_s = self.idle_secs as u64;

                let ram_sub = if snap.sys_total_mem_bytes > 0 {
                    tf(
                        "sysmetrics.ram_sub_sys",
                        &[
                            ("app", &system_metrics::fmt_bytes(snap.app_mem_bytes)),
                            ("panes", &system_metrics::fmt_bytes(snap.panes_mem_bytes)),
                            ("used", &system_metrics::fmt_bytes(snap.sys_used_mem_bytes)),
                            ("total", &system_metrics::fmt_bytes(snap.sys_total_mem_bytes)),
                        ],
                    )
                } else {
                    tf(
                        "sysmetrics.ram_sub",
                        &[
                            ("app", &system_metrics::fmt_bytes(snap.app_mem_bytes)),
                            ("panes", &system_metrics::fmt_bytes(snap.panes_mem_bytes)),
                        ],
                    )
                };
                let disk_sub = match snap.volume {
                    Some(v) => tf(
                        "sysmetrics.disk_free",
                        &[(
                            "free",
                            &format!(
                                "{} / {}",
                                system_metrics::fmt_bytes(v.available_bytes),
                                system_metrics::fmt_bytes(v.total_bytes)
                            ),
                        )],
                    ),
                    None => t("sysmetrics.disk_sub").to_string(),
                };
                let time_sub = tf(
                    "sysmetrics.time_sub",
                    &[("work", &system_metrics::fmt_elapsed(work_s)), ("idle", &system_metrics::fmt_elapsed(idle_s))],
                );
                let pane_count = snap.panes.len();
                let tab_count = cx.panes.tab_count();
                let cpu_sub = tf("sysmetrics.cpu_sub", &[("tabs", &tab_count.to_string()), ("cpu", &format!("{total_cpu:.1}%"))]);

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    kit.stat_card(ui, card_w, None, t("sysmetrics.ram"), &system_metrics::fmt_bytes(total_ram), &ram_sub);
                    kit.stat_card(
                        ui,
                        card_w,
                        None,
                        t("sysmetrics.disk"),
                        &system_metrics::fmt_bytes(snap.data_total_bytes),
                        &disk_sub,
                    );
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    kit.stat_card(ui, card_w, None, t("sysmetrics.uptime"), &system_metrics::fmt_elapsed(uptime), &time_sub);
                    kit.stat_card(
                        ui,
                        card_w,
                        None,
                        t("sysmetrics.panes"),
                        &tf("sysmetrics.panes_val", &[("n", &pane_count.to_string())]),
                        &cpu_sub,
                    );
                });

                ui.add_space(14.0);

                // ── 2. Per-pane RAM & CPU ──
                kit.section_title(ui, t("sysmetrics.sec_panes"));
                if snap.panes.is_empty() {
                    kit.hint(ui, t("sysmetrics.none"));
                } else {
                    let max_mem = snap.panes.iter().map(|p| p.mem_bytes).max().unwrap_or(1).max(1);
                    for p in &snap.panes {
                        let row = egui::Frame::new()
                            .fill(c.surface.gamma_multiply(0.55))
                            .corner_radius(CornerRadius::same(5))
                            .inner_margin(Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.set_max_width(bar_w_card);
                                ui.horizontal(|ui| {
                                    let dot_col = if p.working { c.working } else { c.muted };
                                    let (dot_r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                                    ui.painter().circle_filled(dot_r.center(), 3.2, dot_col);

                                    let title = match &p.agent {
                                        Some(a) => format!("{} ({a})", truncate(&p.label, 18)),
                                        None => truncate(&p.label, 24),
                                    };
                                    ui.label(RichText::new(title).size(ui_kit::TEXT_SMALL).color(c.text));

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} · {:.0}%",
                                                system_metrics::fmt_bytes(p.mem_bytes),
                                                p.cpu_pct
                                            ))
                                            .font(FontId::monospace(ui_kit::TEXT_TINY))
                                            .color(c.muted),
                                        );
                                    });
                                });
                                ui.add_space(3.0);
                                paint_bar(ui, bar_w_card, p.mem_bytes as f32 / max_mem as f32, c.accent, c.bg);
                            });
                        let resp = row.response.interact(Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                        if resp.clicked() {
                            focus_pane_id = Some(p.pane_id);
                        }
                        if let Some(pid) = p.pid {
                            resp.on_hover_text(tf(
                                "sysmetrics.pane_tip",
                                &[("pid", &pid.to_string()), ("procs", &p.process_count.to_string())],
                            ));
                        }
                        ui.add_space(4.0);
                    }
                }

                ui.add_space(12.0);

                // ── 3. Open projects disk usage (detects target/, node_modules/, etc.) ──
                kit.section_title(ui, t("sysmetrics.sec_projects"));
                if snap.projects.is_empty() {
                    kit.hint(ui, t("sysmetrics.projects_empty"));
                } else {
                    let max_proj = snap.projects.iter().map(|p| p.total_bytes).max().unwrap_or(1).max(1);
                    for proj in &snap.projects {
                        egui::Frame::new()
                            .fill(c.surface.gamma_multiply(0.55))
                            .corner_radius(CornerRadius::same(5))
                            .inner_margin(Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.set_max_width(bar_w_card);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(truncate(&proj.name, 20)).size(ui_kit::TEXT_SMALL).strong().color(c.text),
                                    )
                                    .on_hover_text(proj.path.display().to_string());
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(kit.link_button(t("sysmetrics.open")))
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            open_path = Some(proj.path.clone());
                                        }
                                        let prefix = if proj.truncated { "≥ " } else { "" };
                                        let size_col =
                                            if proj.total_bytes >= 2 * 1024 * 1024 * 1024 { c.working } else { c.text };
                                        ui.label(
                                            RichText::new(format!("{prefix}{}", system_metrics::fmt_bytes(proj.total_bytes)))
                                                .font(FontId::monospace(ui_kit::TEXT_SMALL))
                                                .color(size_col),
                                        );
                                    });
                                });
                                ui.add_space(3.0);
                                let bar_col = if proj.total_bytes >= 2 * 1024 * 1024 * 1024 { c.working } else { c.accent };
                                paint_bar(ui, bar_w_card, proj.total_bytes as f32 / max_proj as f32, bar_col, c.bg);

                                if !proj.heavy.is_empty() {
                                    ui.add_space(4.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = vec2(6.0, 3.0);
                                        for h in proj.heavy.iter().take(4) {
                                            let badge = format!("{}/ {}", h.name, system_metrics::fmt_bytes(h.bytes));
                                            let r = ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(badge).size(ui_kit::TEXT_TINY).color(c.muted),
                                                    )
                                                    .fill(c.bg.gamma_multiply(0.7))
                                                    .corner_radius(CornerRadius::same(3)),
                                                )
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .on_hover_text(h.path.display().to_string());
                                            if r.clicked() {
                                                open_path = Some(h.path.clone());
                                            }
                                        }
                                    });
                                }

                                // Attempt worktrees live next to the project, so they are not in its total.
                                if let Some(att) = &proj.attempts {
                                    ui.add_space(4.0);
                                    let tip = tf(
                                        "sysmetrics.attempts_tip",
                                        &[
                                            ("path", &att.path.display().to_string()),
                                            ("days", &crate::attempts::STALE_DAYS.to_string()),
                                        ],
                                    );
                                    ui.horizontal(|ui| {
                                        let dir =
                                            att.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                        ui.label(
                                            RichText::new(format!("⑂ {}/", truncate(&dir, 24)))
                                                .size(ui_kit::TEXT_TINY)
                                                .color(c.muted),
                                        )
                                        .on_hover_text(&tip);
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if ui
                                                .add(kit.link_button(t("sysmetrics.review")))
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .on_hover_text(&tip)
                                                .clicked()
                                            {
                                                sweep_repo = Some(proj.path.clone());
                                            }
                                            let prefix = if att.truncated { "≥ " } else { "" };
                                            ui.label(
                                                RichText::new(format!("{prefix}{}", system_metrics::fmt_bytes(att.bytes)))
                                                    .font(FontId::monospace(ui_kit::TEXT_TINY))
                                                    .color(c.muted),
                                            );
                                        });
                                    });
                                }
                            });
                        ui.add_space(5.0);
                    }
                }

                ui.add_space(12.0);

                // ── 4. Níctalope data_dir breakdown & safe cleanup ──
                ui.horizontal(|ui| {
                    ui.label(kit.lead(t("sysmetrics.sec_storage")));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(kit.link_button(t("sysmetrics.open_folder")))
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            open_path = Some(snap.data_dir.clone());
                        }
                    });
                });
                ui.add_space(ui_kit::SPACE_S);

                if snap.data_entries.is_empty() {
                    kit.hint(ui, t("sysmetrics.none"));
                } else {
                    let max_d = snap.data_entries.iter().map(|e| e.bytes).max().unwrap_or(1).max(1);
                    for entry in snap.data_entries.iter().take(10) {
                        ui.horizontal(|ui| {
                            let label = if entry.is_dir { format!("{}/", entry.name) } else { entry.name.clone() };
                            ui.label(RichText::new(truncate(&label, 22)).size(ui_kit::TEXT_SMALL).color(c.text))
                                .on_hover_text(entry.path.display().to_string());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if entry.cleanable && clean_button(ui, &kit, t("sysmetrics.clean_tip")) {
                                    clean_target = Some(CleanTarget::Data {
                                        name: entry.name.clone(),
                                        path: entry.path.clone(),
                                        bytes: entry.bytes,
                                    });
                                }
                                ui.label(
                                    RichText::new(system_metrics::fmt_bytes(entry.bytes))
                                        .font(FontId::monospace(ui_kit::TEXT_TINY))
                                        .color(c.muted),
                                );
                            });
                        });
                        paint_bar(ui, inner_w, entry.bytes as f32 / max_d as f32, c.accent.gamma_multiply(0.8), c.surface);
                        ui.add_space(5.0);
                    }
                }

                // Leftovers nothing uses any more (old update downloads, browser profiles…).
                if !snap.leftovers.is_empty() {
                    ui.add_space(ui_kit::SPACE_S);
                    kit.hint(ui, t("sysmetrics.leftovers")).on_hover_text(t("sysmetrics.leftovers_tip"));
                    for l in &snap.leftovers {
                        ui.horizontal(|ui| {
                            let label = match l.paths.len() {
                                1 => l.kind.label().to_string(),
                                n => format!("{} ({n})", l.kind.label()),
                            };
                            ui.label(RichText::new(truncate(&label, 30)).size(ui_kit::TEXT_SMALL).color(c.text))
                                .on_hover_text(l.paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n"));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if clean_button(ui, &kit, t("sysmetrics.leftovers_tip")) {
                                    clean_target = Some(CleanTarget::Leftover(l.clone()));
                                }
                                ui.label(
                                    RichText::new(system_metrics::fmt_bytes(l.bytes))
                                        .font(FontId::monospace(ui_kit::TEXT_TINY))
                                        .color(c.muted),
                                );
                            });
                        });
                        ui.add_space(3.0);
                    }
                }
            });
        });

        if close {
            self.visible = false;
            self.monitor = None;
        }
        if toggle_dock {
            self.dock_left = !self.dock_left;
        }
        if refresh_disk && let Some(m) = &self.monitor {
            m.request_disk_refresh();
        }
        if open_cost_view {
            cx.request(Request::ToggleUsageMetrics);
        }
        if let Some(id) = focus_pane_id {
            cx.request(Request::FocusPane(id));
        }
        if let Some(repo) = sweep_repo {
            cx.request(Request::SweepAttempts(repo));
        }
        if let Some(path) = open_path {
            platform::open(&path.to_string_lossy());
        }
        if clean_target.is_some() {
            self.confirm_clean = clean_target;
        }
        self.clean_modal(ui, cx, &snap.data_dir);
    }

    /// The confirmation before cleaning: what goes, where it is and how much it frees. Nothing is
    /// deleted until it is confirmed.
    fn clean_modal(&mut self, ui: &mut egui::Ui, cx: &mut Services, data_dir: &std::path::Path) {
        let Some(target) = self.confirm_clean.take() else { return };
        let (name, body, paths) = match &target {
            CleanTarget::Data { name, path, bytes } => {
                let body = tf("sysmetrics.clean_body", &[("size", &system_metrics::fmt_bytes(*bytes))]);
                (name.clone(), body, vec![path.clone()])
            }
            CleanTarget::Leftover(l) => {
                let size = system_metrics::fmt_bytes(l.bytes);
                let body = match l.kind {
                    LeftoverKind::DaemonLog => tf("sysmetrics.clean_body_log", &[("size", &size)]),
                    _ => tf("sysmetrics.clean_body_leftovers", &[("n", &l.paths.len().to_string()), ("size", &size)]),
                };
                (l.kind.label().to_string(), body, l.paths.clone())
            }
        };
        let kit = cx.kit();
        let title = tf("sysmetrics.clean_title", &[("name", &name)]);
        let resp = kit.modal(ui.ctx(), egui::Id::unique("sysmetrics-clean-confirm"), true, 440.0, &title, &body, |ui| {
            ui.add_space(8.0);
            egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                for p in &paths {
                    ui.label(RichText::new(p.display().to_string()).font(FontId::monospace(ui_kit::TEXT_TINY)).color(kit.muted));
                }
            });
            ui.add_space(10.0);
            kit.modal_actions(ui, t("sysmetrics.clean"), true)
        });
        let mut choice = resp.inner;
        if resp.should_close() && choice.is_none() {
            choice = Some(false);
        }
        match choice {
            None => self.confirm_clean = Some(target),
            Some(false) => {}
            Some(true) => {
                let done = match &target {
                    CleanTarget::Data { path, .. } => system_metrics::clean_data_entry(data_dir, path),
                    CleanTarget::Leftover(l) => {
                        system_metrics::clean_leftover(l, data_dir, &std::env::temp_dir(), SystemTime::now())
                    }
                };
                match done {
                    Ok(freed) => {
                        cx.toast(tf("sysmetrics.cleaned", &[("name", &name), ("size", &system_metrics::fmt_bytes(freed))]));
                        if let Some(m) = &self.monitor {
                            m.request_disk_refresh();
                        }
                    }
                    Err(e) => cx.toast(tf("sysmetrics.clean_failed", &[("e", &e)])),
                }
            }
        }
    }
}

/// The small red «Clean» button of a row.
fn clean_button(ui: &mut egui::Ui, kit: &ui_kit::Kit, tip: &str) -> bool {
    let btn = egui::Button::new(RichText::new(t("sysmetrics.clean")).size(ui_kit::TEXT_TINY).color(kit.danger))
        .fill(kit.danger.gamma_multiply(0.10))
        .stroke(Stroke::new(1.0, kit.danger.gamma_multiply(0.35)))
        .corner_radius(CornerRadius::same(3));
    ui.add(btn).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked()
}

fn paint_bar(ui: &mut egui::Ui, width: f32, frac: f32, fill: Color32, track: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width.max(40.0), 4.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(2), track);
    let w = (rect.width() * frac.clamp(0.0, 1.0)).max(if frac > 0.0 { 2.0 } else { 0.0 });
    p.rect_filled(Rect::from_min_size(rect.min, vec2(w, rect.height())), CornerRadius::same(2), fill);
}
