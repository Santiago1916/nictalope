//! Los pedidos de permiso de agy en «Te necesitan»: llegan por OSC 7501 (ver `agy_osc.rs`) y se
//! responden eligiendo la opción en el prompt de agy.

use super::*;

/// Las líneas visibles de un panel (sin el historial).
fn screen_lines(p: &Pane) -> Vec<String> {
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line, Point};
    let term = p.term.lock();
    let cols = term.columns();
    (0..term.screen_lines() as i32)
        .map(|l| term.bounds_to_string(Point::new(Line(l), Column(0)), Point::new(Line(l), Column(cols.saturating_sub(1)))))
        .collect()
}

/// Para la demo: cuándo entró el primer pedido de agy a la bandeja (y si ya se capturó).
static DEV_SHOT: std::sync::Mutex<(Option<Instant>, bool)> = std::sync::Mutex::new((None, false));

impl App {
    /// NICTALOPE_SHOT_AGY=<ruta.bmp>: captura la ventana (sin cerrarla) poco después de que el
    /// primer pedido de agy llega a la bandeja.
    fn agy_dev_shot(&mut self) {
        let Some(path) = std::env::var_os("NICTALOPE_SHOT_AGY").map(PathBuf::from) else { return };
        let Ok(mut s) = DEV_SHOT.lock() else { return };
        if s.1 {
            return;
        }
        if s.0.is_none() && self.approvals.iter().any(|a| a.reply.is_none()) {
            s.0 = Some(Instant::now());
        }
        let Some(at) = s.0 else { return };
        if at.elapsed() > Duration::from_millis(1500) {
            s.1 = true;
            self.ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                let _ = write_bmp(&path, &img);
            })));
        }
        self.ctx.request_repaint_after(Duration::from_millis(100));
    }

    /// Los avisos de agy de este cuadro: un pedido de permiso entra a la bandeja y cualquier otro
    /// estado (ya trabaja, terminó…) lo saca, porque se respondió en la TUI.
    pub(super) fn drain_agy(&mut self, window_focused: bool) {
        self.agy_dev_shot();
        for (pane, report) in crate::agy_osc::drain() {
            if !self.panes.contains_key(&pane) {
                continue;
            }
            if report.asks_permission() {
                self.agy_asks(pane, &report, window_focused);
            } else if report.state == "blocked" {
                // Confianza en la carpeta o una pregunta: no van a la bandeja, pero te está esperando.
                if matches!(report.kind.as_deref(), Some("permission" | "question"))
                    && let Some(h) = self.panes.get_mut(&pane).and_then(|p| p.hook.as_mut())
                {
                    h.needs_permission = true;
                }
            } else {
                self.approvals.retain(|a| !(a.pane == pane && a.reply.is_none()));
                if let Some(h) = self.panes.get_mut(&pane).and_then(|p| p.hook.as_mut()) {
                    h.needs_permission = false;
                }
            }
        }
    }

    fn agy_asks(&mut self, pane: PaneId, report: &crate::agy_osc::Report, window_focused: bool) {
        let Some(p) = self.panes.get_mut(&pane) else { return };
        if let Some(h) = p.hook.as_mut() {
            h.needs_permission = true;
        }
        if !self.cfg.integrations.claude.approvals {
            return;
        }
        let (tool, summary) = crate::agy_osc::describe(report.msg.as_deref(), &screen_lines(p));
        let summary: String = summary.chars().take(300).collect();
        // Un pedido por panel: agy pregunta de a uno.
        self.approvals.retain(|a| !(a.pane == pane && a.reply.is_none()));
        if !window_focused {
            let msg = tf("approvals.notify", &[("agent", &self.display_name(pane)), ("tool", &tool)]);
            platform::notify("nictalope", &msg);
            if self.cfg.integrations.push.enabled {
                platform::push(&self.cfg.integrations.push.url, "nictalope", &msg);
            }
        }
        self.approvals.push(Approval {
            pane,
            tool,
            summary,
            suggestions: serde_json::Value::Null,
            reply: None,
            at: Instant::now(),
        });
    }

    /// Responde el prompt de agy con la tecla de la opción. Si el prompt ya no está en pantalla, no
    /// manda nada: lleva al panel para responder ahí.
    pub(super) fn answer_agy(&mut self, pane: PaneId, decision: &str) {
        let Some(p) = self.panes.get_mut(&pane) else { return };
        let choices = crate::agy_osc::choices(&screen_lines(p));
        match crate::agy_osc::key_for(decision, &choices) {
            Some(key) => p.write(key.to_string().into_bytes()),
            None => {
                self.toast(t("approvals.agy_gone"));
                self.focus_pane(pane);
            }
        }
    }
}
