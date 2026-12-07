//! Agente atascado en el sidebar: la tarjeta del panel lo marca, el detalle explica por qué y deja
//! mandarle al agente una sugerencia por el Outbox. La lectura de los transcripts va en un hilo
//! (ver stuck.rs); aquí solo se le pasa qué mirar una vez por segundo.

use super::*;
use crate::notice::Kind as Notice;
use crate::stuck::{Kind, Monitor, Stuck};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct StuckWatch {
    monitor: Option<Monitor>,
    found: HashMap<PaneId, Stuck>,
    /// Episodios ya avisados con notificación del sistema.
    notified: HashSet<u64>,
    /// Episodios que ignoraste (o a los que ya les mandaste la sugerencia).
    dismissed: HashSet<u64>,
    /// Panel cuyo detalle está abierto.
    detail: Option<PaneId>,
    last_sync: Option<Instant>,
    dev_attached: bool,
    dev_detail: bool,
    dev_sent: bool,
}

/// Lo que se eligió en el menú de una tarjeta (se aplica después de dibujar).
#[derive(Clone, Copy, Debug)]
pub(super) enum StuckAct {
    Detail(PaneId),
    Suggest(PaneId),
    Dismiss(PaneId),
}

/// Texto corto para la tarjeta: «atascado: mismo error 4 veces».
pub(super) fn stuck_label(s: &Stuck) -> String {
    let n = s.count.to_string();
    match s.kind {
        Kind::Repeat => tf("stuck.repeat", &[("tool", &s.tool), ("n", &n)]),
        Kind::Error => tf("stuck.error", &[("n", &n)]),
        Kind::NoEdits if s.minutes > 0 && s.tokens < 1000 => tf("stuck.minutes", &[("min", &s.minutes.to_string())]),
        Kind::NoEdits => tf("stuck.tokens", &[("tokens", &fmt_tokens(s.tokens))]),
    }
}

/// El porqué, para el tooltip y el detalle (con los secretos tapados si `mask`).
pub(super) fn stuck_detail(s: &Stuck, mask: bool) -> String {
    let n = s.count.to_string();
    match s.kind {
        Kind::Repeat => format!("{}\n{}", tf("stuck.detail_repeat", &[("tool", &s.tool), ("n", &n)]), s.shown(mask)),
        Kind::Error => {
            let tool = if s.tool.is_empty() { "?" } else { s.tool.as_str() };
            format!("{}\n{}", tf("stuck.detail_error", &[("tool", tool), ("n", &n)]), s.shown(mask))
        }
        Kind::NoEdits => tf("stuck.detail_noedit", &[("tokens", &fmt_tokens(s.tokens)), ("min", &s.minutes.to_string())]),
    }
}

impl App {
    /// Una vez por segundo: qué transcripts mirar, qué se detectó y el aviso del sistema si hace falta.
    pub(super) fn stuck_tick(&mut self, window_focused: bool) {
        if self.stuck.last_sync.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.stuck.last_sync = Some(Instant::now());
        let cfg = self.cfg.stuck.clone();
        let targets: HashMap<PaneId, PathBuf> = if cfg.enabled {
            self.panes.iter().filter_map(|(id, p)| p.hook.as_ref().and_then(|h| h.transcript.clone()).map(|t| (*id, t))).collect()
        } else {
            HashMap::new()
        };
        if targets.is_empty() && self.stuck.monitor.is_none() {
            self.stuck.found.clear();
            return;
        }
        let monitor = self.stuck.monitor.get_or_insert_with(|| Monitor::spawn(self.wake.clone()));
        let found = monitor.sync(targets, &cfg);
        // Los avisos ignorados se olvidan cuando el episodio termina.
        let live: HashSet<u64> = found.values().map(|s| s.key).collect();
        self.stuck.dismissed.retain(|k| live.contains(k));
        if self.stuck.notified.len() > 512 {
            self.stuck.notified.retain(|k| live.contains(k));
        }
        let fresh: Vec<(PaneId, Stuck)> =
            found.iter().filter(|(_, s)| !self.stuck.notified.contains(&s.key)).map(|(id, s)| (*id, s.clone())).collect();
        for (id, s) in fresh {
            self.stuck.notified.insert(s.key);
            if cfg.notify && !window_focused {
                platform::notify(
                    Notice::Error,
                    Some(id),
                    "nictalope",
                    &format!("{}: {}", self.display_name(id), stuck_label(&s)),
                );
            }
        }
        if self.stuck.detail.is_some_and(|id| !found.contains_key(&id)) {
            self.stuck.detail = None;
        }
        if found != self.stuck.found {
            self.sidebar_dirty();
        }
        self.stuck.found = found;
    }

    /// Los episodios que siguen abiertos y no ignoraste: panel, clave del episodio y qué pasa.
    pub(super) fn stuck_episodes(&self) -> Vec<(PaneId, u64, String)> {
        self.stuck
            .found
            .iter()
            .filter(|(_, s)| !self.stuck.dismissed.contains(&s.key))
            .map(|(id, s)| (*id, s.key, stuck_label(s)))
            .collect()
    }

    /// Lo detectado en el panel `id`, si no lo ignoraste.
    pub(super) fn stuck_of(&self, id: PaneId) -> Option<&Stuck> {
        self.stuck.found.get(&id).filter(|s| !self.stuck.dismissed.contains(&s.key))
    }

    /// (texto corto, detalle) para la tarjeta del sidebar.
    pub(super) fn stuck_card(&self, id: PaneId) -> Option<(String, String)> {
        self.stuck_of(id).map(|s| (format!("⚠ {}", stuck_label(s)), stuck_detail(s, self.cfg.secrets.mask)))
    }

    /// Opciones del menú contextual de la tarjeta (solo si el panel está marcado).
    pub(super) fn stuck_menu(&self, ui: &mut egui::Ui, id: PaneId, out: &mut Option<StuckAct>) {
        if self.stuck_of(id).is_none() {
            return;
        }
        if ui.button(RichText::new(t("stuck.see")).color(self.kit().stuck)).clicked() {
            *out = Some(StuckAct::Detail(id));
            ui.close();
        }
        if ui.button(tf("stuck.send", &[("text", t("stuck.suggestion"))])).clicked() {
            *out = Some(StuckAct::Suggest(id));
            ui.close();
        }
        if ui.button(t("stuck.ignore")).clicked() {
            *out = Some(StuckAct::Dismiss(id));
            ui.close();
        }
        ui.separator();
    }

    pub(super) fn apply_stuck(&mut self, a: StuckAct) {
        match a {
            StuckAct::Detail(id) => self.stuck.detail = Some(id),
            StuckAct::Suggest(id) => {
                self.orch.outbox.paste_at(id, t("stuck.suggestion").to_string(), Instant::now());
                self.tick_outbox();
                self.stuck_dismiss(id);
                self.toast(tf("stuck.sent", &[("name", &self.display_name(id))]));
            }
            StuckAct::Dismiss(id) => self.stuck_dismiss(id),
        }
    }

    fn stuck_dismiss(&mut self, id: PaneId) {
        if let Some(s) = self.stuck.found.get(&id) {
            self.stuck.dismissed.insert(s.key);
        }
        if self.stuck.detail == Some(id) {
            self.stuck.detail = None;
        }
    }

    /// El detalle: por qué está atascado y qué hacer.
    pub(super) fn stuck_ui(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.stuck.detail else { return };
        let Some(s) = self.stuck_of(id).cloned() else {
            self.stuck.detail = None;
            return;
        };
        let name = self.display_name(id);
        let mut act = None;
        let mut close = false;
        let mut go = false;
        let amber = self.kit().stuck;
        let frame = self.modal_frame(false).stroke(Stroke::new(1.0, amber.gamma_multiply(0.7)));
        let resp = egui::Modal::new(Id::unique("stuck-detail")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(460.0);
            ui.label(ui_kit::bold(format!("⚠ {}", tf("stuck.title", &[("name", &name)])), ui_kit::TEXT_HEADING).color(amber));
            ui.label(RichText::new(stuck_label(&s)).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
            ui.add_space(8.0);
            let detail = stuck_detail(&s, self.cfg.secrets.mask);
            let (head, body) = detail.split_once('\n').unwrap_or((detail.as_str(), ""));
            ui.label(RichText::new(head).size(ui_kit::TEXT_BODY).color(self.ui.text));
            if !body.is_empty() {
                egui::Frame::new().fill(self.ui.surface).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(
                    ui,
                    |ui| {
                        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(body).monospace().size(ui_kit::TEXT_SMALL).color(self.ui.text))
                                    .wrap(),
                            );
                        });
                    },
                );
            }
            ui.add_space(6.0);
            ui.label(RichText::new(t("stuck.hint")).size(ui_kit::TEXT_TINY).color(self.ui.muted));
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                let send = tf("stuck.send", &[("text", t("stuck.suggestion"))]);
                if ui
                    .add(egui::Button::new(RichText::new(send).size(ui_kit::TEXT_BODY)).fill(lift(self.ui.surface, 0.05)))
                    .clicked()
                {
                    act = Some(StuckAct::Suggest(id));
                }
                if ui.button(RichText::new(t("stuck.go")).size(ui_kit::TEXT_BODY)).clicked() {
                    go = true;
                }
                if ui.button(RichText::new(t("stuck.ignore")).size(ui_kit::TEXT_BODY)).clicked() {
                    act = Some(StuckAct::Dismiss(id));
                }
                if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                    close = true;
                }
            });
        });
        if resp.should_close() || close {
            self.stuck.detail = None;
        }
        if go {
            self.stuck.detail = None;
            self.focus_pane(id);
        }
        if let Some(a) = act {
            self.apply_stuck(a);
        }
    }

    /// Demo: NICTALOPE_DEMO_STUCK=<transcript.jsonl> hace que el panel enfocado mire ese transcript
    /// (como si Claude lo hubiera avisado por sus hooks); NICTALOPE_DEMO_STUCK_DETAIL_MS abre el detalle.
    pub(super) fn dev_stuck(&mut self, t: Duration) {
        if !self.stuck.dev_attached && t > Duration::from_millis(800) {
            self.stuck.dev_attached = true;
            if let Some(path) = std::env::var_os("NICTALOPE_DEMO_STUCK").map(PathBuf::from)
                && let Some(p) = self.focused_id().and_then(|id| self.panes.get_mut(&id))
            {
                p.hook.get_or_insert_with(Default::default).transcript = Some(path);
                self.stuck.last_sync = None;
            }
        }
        if !self.stuck.dev_detail
            && let Some(ms) = std::env::var("NICTALOPE_DEMO_STUCK_DETAIL_MS").ok().and_then(|v| v.parse::<u64>().ok())
            && t > Duration::from_millis(ms)
        {
            self.stuck.dev_detail = true;
            self.stuck.detail = self.focused_id().filter(|id| self.stuck_of(*id).is_some());
        }
        // NICTALOPE_DEMO_STUCK_SEND_MS: manda la sugerencia al panel enfocado (como el botón del detalle).
        if !self.stuck.dev_sent
            && let Some(ms) = std::env::var("NICTALOPE_DEMO_STUCK_SEND_MS").ok().and_then(|v| v.parse::<u64>().ok())
            && t > Duration::from_millis(ms)
            && let Some(id) = self.focused_id().filter(|id| self.stuck_of(*id).is_some())
        {
            self.stuck.dev_sent = true;
            self.apply_stuck(StuckAct::Suggest(id));
        }
    }
}
