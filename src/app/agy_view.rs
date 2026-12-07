//! Los pedidos de permiso de agy en «Te necesitan»: llegan por OSC 7501 (ver `agy_osc.rs`) y se
//! responden eligiendo la opción en el prompt de agy.

use super::*;
use crate::notice::Kind as Notice;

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

/// Avisos de permiso cuyo prompt todavía no se ve en pantalla (o cuyo agente aún no se detectó):
/// se vuelven a mirar en cada cuadro hasta [`WAIT_FOR_PROMPT`].
static WAITING: std::sync::Mutex<Vec<(PaneId, crate::agy_osc::Report, Instant)>> = std::sync::Mutex::new(Vec::new());
const WAIT_FOR_PROMPT: Duration = Duration::from_secs(3);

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
        let mut waiting = WAITING.lock().map(|mut w| std::mem::take(&mut *w)).unwrap_or_default();
        for (pane, report) in crate::agy_osc::drain() {
            // OSC 7501 lo puede emitir cualquier programa del panel (un `printf` basta): solo se le
            // cree en un panel donde corre agy. En los demás (Claude esperando un permiso, un shell)
            // no toca nada.
            match self.procs.get(&pane).and_then(|p| p.agent) {
                Some("agy") => {}
                None if report.asks_permission() && self.panes.contains_key(&pane) => {
                    waiting.push((pane, report, Instant::now()));
                    continue;
                }
                _ => continue,
            }
            if !self.panes.contains_key(&pane) {
                continue;
            }
            // Un aviso nuevo del mismo panel reemplaza al que esperaba.
            waiting.retain(|(p, _, _)| *p != pane);
            if report.asks_permission() {
                if !self.agy_asks(pane, &report, window_focused) {
                    waiting.push((pane, report, Instant::now()));
                }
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
        // Los que esperaban su prompt (o que se detectara agy): otra mirada, hasta que venzan.
        let mut still = Vec::new();
        for (pane, report, since) in waiting {
            let agent = self.procs.get(&pane).and_then(|p| p.agent);
            if !self.panes.contains_key(&pane) || since.elapsed() > WAIT_FOR_PROMPT || agent.is_some_and(|a| a != "agy") {
                continue;
            }
            if agent.is_none() || !self.agy_asks(pane, &report, window_focused) {
                still.push((pane, report, since));
            }
        }
        if !still.is_empty() {
            self.ctx.request_repaint_after(Duration::from_millis(100));
        }
        if let Ok(mut w) = WAITING.lock() {
            w.extend(still);
        }
    }

    /// Un pedido de permiso de agy. `false` si su prompt todavía no está en pantalla (hay que volver
    /// a mirar); `true` si ya se resolvió (a la bandeja, o descartado porque el aviso no coincide
    /// con la pantalla).
    fn agy_asks(&mut self, pane: PaneId, report: &crate::agy_osc::Report, window_focused: bool) -> bool {
        let Some(p) = self.panes.get_mut(&pane) else { return true };
        if let Some(h) = p.hook.as_mut() {
            h.needs_permission = true;
        }
        if !self.cfg.integrations.claude.approvals {
            return true;
        }
        let (tool, summary) = match crate::agy_osc::ask(report.msg.as_deref(), &screen_lines(p)) {
            crate::agy_osc::Ask::Ready { tool, summary } => (tool, summary),
            crate::agy_osc::Ask::NotYet => return false,
            // El aviso dice otra cosa que la pantalla: no se le cree. El panel sigue marcado como
            // «te espera» y se responde en la TUI.
            crate::agy_osc::Ask::Mismatch => return true,
        };
        // Un pedido por panel: agy pregunta de a uno.
        self.approvals.retain(|a| !(a.pane == pane && a.reply.is_none()));
        if !window_focused {
            let msg = tf("approvals.notify", &[("agent", &self.display_name(pane)), ("tool", &tool)]);
            platform::notify(Notice::Approval, Some(pane), "nictalope", &msg);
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
        true
    }

    /// Responde el prompt de agy con la tecla de la opción. Si el prompt ya no está en pantalla, o
    /// lo que pide ya no es lo de la tarjeta (`summary`), no manda nada: lleva al panel para
    /// responder ahí.
    pub(super) fn answer_agy(&mut self, pane: PaneId, summary: &str, decision: &str) {
        let Some(p) = self.panes.get_mut(&pane) else { return };
        let screen = screen_lines(p);
        let choices = if crate::agy_osc::still_asks(summary, &screen) { crate::agy_osc::choices(&screen) } else { Vec::new() };
        match crate::agy_osc::key_for(decision, &choices) {
            Some(key) => p.write(key.to_string().into_bytes()),
            None => {
                self.toast(t("approvals.agy_gone"));
                self.focus_pane(pane);
            }
        }
    }
}
