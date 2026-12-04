//! Dos ayudas del sidebar: el semáforo de contexto en la tarjeta de cada panel (pasado el umbral,
//! el porcentaje en color de advertencia y un botón para mandarle `/compact`) y «Nueva sesión de
//! Claude aquí» en el encabezado de cada carpeta.

use super::*;
use crate::context::{self, Compact};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Alto extra de la tarjeta con el aviso de contexto.
pub(super) const CONTEXT_ROW: f32 = 18.0;

/// Paso de la demo (`NICTALOPE_DEMO_SIDEBAR`).
static DEV_STEP: AtomicUsize = AtomicUsize::new(0);

impl App {
    /// El porcentaje de contexto del panel si pasó el umbral del config.
    pub(super) fn context_warn(&self, id: PaneId) -> Option<u8> {
        let pct = self.panes.get(&id)?.hook.as_ref()?.quota.context_pct;
        context::warn(pct, self.cfg.sidebar.context_warn)
    }

    fn compact_state(&self, id: PaneId) -> Compact {
        let h = self.panes.get(&id).and_then(|p| p.hook.as_ref());
        context::compact_state(h.is_some_and(|h| h.working), h.is_some_and(|h| h.compacting))
    }

    /// La fila del aviso, abajo de la tarjeta (`rect` ya incluye `CONTEXT_ROW`). Devuelve `true` si
    /// hiciste clic en «Compactar».
    pub(super) fn paint_context_row(&self, ui: &mut egui::Ui, rect: Rect, id: PaneId, pct: u8) -> bool {
        let radius = CornerRadius::same(self.cfg.ui.corner_radius);
        // El mismo naranja de advertencia que las cuotas en la barra de estado.
        let warn = self.kit().warn;
        let painter = ui.painter().clone();
        painter.rect_stroke(rect.shrink(0.5), radius, Stroke::new(1.0, warn.gamma_multiply(0.55)), egui::StrokeKind::Inside);
        let y = rect.bottom() - CONTEXT_ROW + 1.0;
        let threshold = self.cfg.sidebar.context_warn.to_string();
        let pct_s = pct.to_string();
        let hint = tf("ctx.warn_hint", &[("p", &pct_s), ("t", &threshold)]);
        let text = painter.text(
            egui::pos2(rect.left() + 24.0, y),
            Align2::LEFT_TOP,
            format!("◔ {}", tf("ctx.warn", &[("p", &pct_s)])),
            FontId::proportional(ui_kit::TEXT_TINY),
            warn,
        );
        ui.interact(text, Id::unique(("ctx-warn", id)), Sense::hover()).on_hover_text(hint);
        let state = self.compact_state(id);
        let (label, enabled) = match state {
            Compact::Ready => (t("ctx.compact").to_string(), true),
            Compact::Busy => (t("ctx.compact").to_string(), false),
            Compact::Running => (t("ctx.compacting").to_string(), false),
        };
        let font = FontId::proportional(ui_kit::TEXT_TINY);
        let galley = painter.layout_no_wrap(label, font, if enabled { self.ui.bg } else { self.ui.muted });
        let size = galley.size() + vec2(12.0, 2.0);
        let btn = Rect::from_min_size(egui::pos2(rect.right() - 8.0 - size.x, y - 1.0), size);
        let resp = ui.interact(btn, Id::unique(("ctx-compact", id)), if enabled { Sense::click() } else { Sense::hover() });
        let fill = match state {
            Compact::Ready if resp.hovered() => warn,
            Compact::Ready => warn.gamma_multiply(0.85),
            _ => self.ui.surface,
        };
        painter.rect_filled(btn, CornerRadius::same(4), fill);
        painter.galley(btn.center() - galley.size() / 2.0, galley, self.ui.bg);
        let resp = match state {
            Compact::Ready => resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(t("ctx.compact_hint")),
            Compact::Busy => resp.on_hover_text(t("ctx.compact_busy")),
            Compact::Running => resp,
        };
        enabled && resp.clicked()
    }

    /// La opción del menú contextual de la tarjeta (solo para sesiones de Claude con hooks).
    pub(super) fn context_menu_compact(&self, ui: &mut egui::Ui, id: PaneId) -> bool {
        if self.panes.get(&id).is_none_or(|p| p.hook.is_none()) {
            return false;
        }
        let enabled = self.compact_state(id) == Compact::Ready;
        let clicked = ui.add_enabled(enabled, egui::Button::new(t("ctx.menu_compact"))).clicked();
        if clicked {
            ui.close();
        }
        clicked
    }

    /// Le manda `/compact` al panel por el Outbox (el Enter sale aparte, como al escribirlo).
    pub(super) fn send_compact(&mut self, id: PaneId) {
        if !self.panes.contains_key(&id) {
            return;
        }
        match self.compact_state(id) {
            Compact::Ready => {
                self.orch.outbox.paste_at(id, context::COMPACT.to_string(), Instant::now());
                self.toast(tf("ctx.compact_sent", &[("name", &self.display_name(id))]));
            }
            Compact::Busy => self.toast(t("ctx.compact_busy")),
            Compact::Running => {}
        }
    }

    /// El «＋» del encabezado de una carpeta y su menú contextual. Devuelve la carpeta si pediste
    /// una sesión nueva ahí.
    pub(super) fn group_new_here(&self, ui: &mut egui::Ui, label: &egui::Response, dir: Option<&Path>) -> Option<PathBuf> {
        let dir = dir.filter(|d| d.is_dir())?;
        let hint = tf("side.new_here_hint", &[("dir", &short_path(dir))]);
        let mut pick = false;
        label.context_menu(|ui| {
            if ui.button(t("side.new_here")).on_hover_text(&hint).clicked() {
                pick = true;
                ui.close();
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let btn = egui::Button::new(RichText::new("＋").size(ui_kit::TEXT_SMALL).color(self.ui.muted)).frame(false).small();
            if ui.add(btn).on_hover_text(format!("{}\n{hint}", t("side.new_here"))).clicked() {
                pick = true;
            }
        });
        pick.then(|| dir.to_path_buf())
    }

    /// Abre Claude Code en una pestaña nueva en `dir`, como «Nueva pestaña con Claude Code».
    pub(super) fn new_claude_here(&mut self, dir: PathBuf) {
        self.new_tab_in(Some(dir), Some("claude"), None);
    }

    /// NICTALOPE_DEMO_SIDEBAR="paso|paso|…": un paso cada NICTALOPE_DEMO_SIDEBAR_STEP_MS (1500)
    /// desde NICTALOPE_DEMO_SIDEBAR_MS (2500). Pasos: `ctx:N` (el panel enfocado informa N % de
    /// contexto, como si lo dijera el statusLine de Claude), `compact` (como el botón), `newhere`
    /// (sesión de Claude nueva en la carpeta del panel enfocado; con NICTALOPE_DEMO_NEW_HERE_CMD se
    /// abre ese comando en vez de `claude`), `focus:N` (enfoca la pestaña N) y `shot:/ruta.bmp`.
    pub(super) fn dev_sidebar(&mut self, elapsed: Duration) {
        let Ok(spec) = std::env::var("NICTALOPE_DEMO_SIDEBAR") else { return };
        let ms = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let (start, step) = (ms("NICTALOPE_DEMO_SIDEBAR_MS", 2500), ms("NICTALOPE_DEMO_SIDEBAR_STEP_MS", 1500));
        let steps: Vec<&str> = spec.split('|').collect();
        let i = DEV_STEP.load(Ordering::Relaxed);
        if i >= steps.len() {
            return;
        }
        if elapsed < Duration::from_millis(start + step * i as u64) {
            self.ctx.request_repaint_after(Duration::from_millis(200));
            return;
        }
        DEV_STEP.store(i + 1, Ordering::Relaxed);
        let s = steps[i];
        eprintln!("demo sidebar: {s}");
        let focused = self.focused_id();
        match s {
            "compact" => {
                if let Some(id) = focused {
                    self.send_compact(id);
                }
            }
            "newhere" => {
                let Some(dir) = self.focused_cwd() else { return };
                match std::env::var("NICTALOPE_DEMO_NEW_HERE_CMD") {
                    Ok(cmd) => self.new_tab_in(Some(dir), Some(&cmd), None),
                    Err(_) => self.new_claude_here(dir),
                }
            }
            _ if s.starts_with("ctx:") => {
                if let (Some(p), Ok(n)) = (focused.and_then(|id| self.panes.get_mut(&id)), s["ctx:".len()..].parse::<f64>()) {
                    p.hook.get_or_insert_with(Default::default).quota.context_pct = Some(n);
                }
            }
            _ if s.starts_with("focus:") => {
                if let Ok(n) = s["focus:".len()..].parse::<usize>() {
                    self.active = n.saturating_sub(1).min(self.tabs.len().saturating_sub(1));
                }
            }
            _ if s.starts_with("shot:") => {
                let path = PathBuf::from(&s["shot:".len()..]);
                self.ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let _ = write_bmp(&path, &img);
                })));
            }
            _ => {}
        }
        self.ctx.request_repaint();
    }
}
