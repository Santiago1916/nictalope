//! Enganches del daemon dueño de los PTY (ver daemon.rs): reconectar los paneles que siguieron
//! vivos al reabrir, desconectar al cerrar la ventana solo los que van al estado guardado (y matar
//! el resto), cerrar un daemon ajeno (otra versión u otro binario) y lo que quedó sin que ningún
//! panel lo reclame, y avisar una vez lo que cuesta prender el daemon.

use super::*;

#[derive(Default)]
pub(super) struct DaemonSide {
    /// Paneles reconectados en esta restauración (para el aviso).
    reattached: usize,
    /// Ya se avisó que un panel quedó dentro de la app (el daemon no respondió).
    warned_local: bool,
    /// Ya se mostró el aviso de lo que cuesta el daemon (va en state.json).
    notice_seen: bool,
    /// El arranque en segundo plano (retirar un daemon ajeno, lanzar el propio) y desde cuándo.
    #[cfg(unix)]
    startup: Option<Startup>,
    /// Se cansó de esperar mientras se cerraba un daemon ajeno: la restauración no relanza
    /// `claude --resume` (ese agente puede seguir vivo allá).
    hold_resume: bool,
}

#[cfg(unix)]
struct Startup {
    rx: std::sync::mpsc::Receiver<crate::daemon::Startup>,
    phase: std::sync::Arc<std::sync::Mutex<crate::daemon::Phase>>,
    since: Instant,
}

/// Mientras la restauración espera (`pending_restore`), no se escribe state.json: el estado en
/// memoria todavía no tiene las pestañas y pisaría la sesión guardada.
pub(super) fn state_writable(pending_restore: bool) -> bool {
    !pending_restore
}

/// Lo más que la restauración espera al arranque en segundo plano.
#[cfg(unix)]
const STARTUP_WAIT: Duration = Duration::from_secs(8);

/// Lo que guarda el estado de un panel del daemon.
pub(super) fn saved_ref(p: &Pane) -> Option<state::DaemonRef> {
    Some(state::DaemonRef {
        id: p.daemon_id?,
        key: p.daemon_key.clone()?,
        cols: p.cols.min(u16::MAX as usize) as u16,
        rows: p.rows.min(u16::MAX as usize) as u16,
    })
}

/// Al cerrar la ventana, qué paneles del daemon hay que matar: con la restauración prendida, los
/// que no van al estado guardado (la terminal rápida, paneles fuera de las pestañas); con la
/// restauración apagada, todos (nadie los va a reclamar).
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn to_kill_on_exit(restore: bool, saved: &[u64], all: &[u64]) -> Vec<u64> {
    all.iter().copied().filter(|id| !restore || !saved.contains(id)).collect()
}

/// Paneles del daemon para cerrar al abrir: los que nadie tiene conectados ni reclamó. Si hay otra
/// ventana de nictalope conectada (algún panel conectado que no es nuestro), no se cierra nada: sus
/// paneles desconectados pueden estar reconectándose.
#[cfg(unix)]
fn orphans(ours: &[u64], list: &[crate::daemon::SessionInfo]) -> Vec<u64> {
    if list.iter().any(|s| s.attached && !ours.contains(&s.id)) {
        return Vec::new();
    }
    list.iter().filter(|s| !s.attached && !ours.contains(&s.id)).map(|s| s.id).collect()
}

impl App {
    /// Al abrir la app: lo que recuerda el estado y el arranque en segundo plano (retira un daemon
    /// ajeno, cuyos agentes seguirían vivos junto a los que retoma la restauración, y lanza el
    /// propio si está prendido). Nada de eso corre en el hilo de la interfaz.
    pub(super) fn daemon_start(&mut self, saved: Option<&State>) {
        self.daemon.notice_seen = saved.is_some_and(|s| s.daemon_notice);
        #[cfg(unix)]
        {
            let (rx, phase) = crate::daemon::start_background(&self.cfg.daemon);
            self.daemon.startup = Some(Startup { rx, phase, since: Instant::now() });
        }
    }

    /// ¿Terminó el arranque en segundo plano? La restauración lo espera (hasta [`STARTUP_WAIT`]),
    /// así no retoma conversaciones que siguen vivas en un daemon que se está cerrando.
    pub(super) fn daemon_startup_done(&mut self) -> bool {
        #[cfg(unix)]
        {
            let Some(st) = &self.daemon.startup else { return true };
            let report = match st.rx.try_recv() {
                Ok(r) => Some(r),
                Err(std::sync::mpsc::TryRecvError::Empty) if st.since.elapsed() < STARTUP_WAIT => {
                    self.ctx.request_repaint_after(Duration::from_millis(30));
                    return false;
                }
                Err(_) => None,
            };
            let phase = *st.phase.lock().unwrap_or_else(|e| e.into_inner());
            self.daemon.startup = None;
            let Some(report) = report else {
                // Se venció la espera con un daemon ajeno cerrándose: sus agentes pueden seguir
                // vivos, así que no se retoman (los paneles abren en su carpeta, sin `--resume`).
                if phase == crate::daemon::Phase::Retiring {
                    self.daemon.hold_resume = true;
                    self.toast(t("toast.daemon_resume_held").to_string());
                }
                return true;
            };
            if let Some(r) = report.retired {
                let key = if r.died { "toast.daemon_retired" } else { "toast.daemon_retire_failed" };
                self.toast(tf(key, &[("why", &r.reason), ("pid", &r.pid.to_string())]));
                if !r.died {
                    self.daemon.hold_resume = true;
                }
            }
            if let Some((pid, why)) = report.left {
                // Otro nictalope lo está usando: los paneles corren dentro de esta app, sin aviso extra.
                self.daemon.warned_local = true;
                self.toast(tf("toast.daemon_foreign", &[("why", &why), ("pid", &pid.to_string())]));
            }
        }
        true
    }

    /// ¿Hay que restaurar sin `--resume`? (ver `hold_resume`).
    pub(super) fn daemon_holds_resume(&self) -> bool {
        self.daemon.hold_resume
    }

    /// Para state.json.
    pub(super) fn daemon_notice_seen(&self) -> bool {
        self.daemon.notice_seen
    }

    /// Una vez, al prender `[daemon] enabled`: lo que cuesta (ver «Seguridad» en daemon.rs).
    pub(super) fn daemon_notice(&mut self, ui: &mut egui::Ui) {
        let screenshot =
            std::env::var_os("NICTALOPE_SCREENSHOT").is_some() && std::env::var_os("NICTALOPE_DAEMON_NOTICE").is_none();
        if self.daemon.notice_seen || !self.cfg.daemon.active() || !self.welcomed || screenshot {
            return;
        }
        let frame = egui::Frame::new()
            .fill(self.ui.bg)
            .stroke(Stroke::new(1.0, self.ui.accent.gamma_multiply(0.5)))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(22));
        let mut done = false;
        let resp = egui::Modal::new(Id::unique("daemon-notice")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(460.0);
            ui.label(ui_kit::bold(t("daemon.notice.title"), ui_kit::TEXT_HEADING).color(self.ui.accent));
            ui.add_space(8.0);
            ui.label(RichText::new(t("daemon.notice.body")).size(ui_kit::TEXT_LEAD).color(self.ui.text));
            ui.add_space(6.0);
            ui.label(RichText::new(t("daemon.notice.off")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
            ui.add_space(12.0);
            if ui.button(RichText::new(t("daemon.notice.ok")).size(ui_kit::TEXT_LEAD)).clicked() {
                done = true;
            }
        });
        if done || resp.should_close() {
            self.daemon.notice_seen = true;
            self.save_state(true);
        }
    }

    /// Reconecta el panel del daemon con lo que guardó el estado. `None` si el daemon está apagado
    /// o ya no lo tiene: entonces se restaura como siempre.
    pub(super) fn daemon_attach(
        &mut self,
        saved: &state::DaemonRef,
        command: &Option<String>,
        session_id: &Option<String>,
        profile: &Option<String>,
    ) -> Option<PaneId> {
        #[cfg(unix)]
        {
            if !self.cfg.daemon.active() {
                return None;
            }
            let id = self.next_id;
            let size = match (saved.cols, saved.rows) {
                (c, r) if c > 1 && r > 0 => (c as usize, r as usize),
                _ => self.grid_size(self.last_area),
            };
            match Pane::attach(id, &self.cfg, saved.id, &saved.key, size, self.tx.clone(), self.ctx.clone()) {
                Ok(mut p) => {
                    self.next_id += 1;
                    p.command = command.clone();
                    p.session_id = session_id.clone();
                    p.profile = profile.clone();
                    p.claude_dir = crate::profiles::claude_dir(profile.as_deref().and_then(|n| profiles::by_name(&self.cfg, n)));
                    self.panes.insert(id, p);
                    self.daemon.reattached += 1;
                    Some(id)
                }
                Err(e) => {
                    eprintln!("nictalope: el panel {} ya no está en el daemon ({e}); se restaura de nuevo", saved.id);
                    None
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (saved, command, session_id, profile);
            None
        }
    }

    /// Aviso de cuántos paneles volvieron tal como estaban.
    pub(super) fn daemon_toast(&mut self) {
        let n = std::mem::take(&mut self.daemon.reattached);
        if n > 0 {
            self.toast(tf("toast.reattached", &[("n", &n.to_string())]));
        }
    }

    /// Con el daemon prendido, un panel que quedó dentro de la app (el daemon no respondió) se
    /// avisa una vez: ese sí muere al cerrar la ventana.
    pub(super) fn daemon_note_local(&mut self, p: &Pane) {
        if self.cfg.daemon.active() && p.daemon_id.is_none() && !self.daemon.warned_local {
            self.daemon.warned_local = true;
            self.toast(t("toast.daemon_local").to_string());
        }
    }

    /// Al cerrar la ventana: lo que va al estado guardado solo se desconecta (soltar el panel ya
    /// lo hace); lo demás se mata ahora, esperando la respuesta (la app está por terminar).
    #[cfg_attr(not(unix), allow(unused_variables))]
    pub(super) fn daemon_on_exit(&mut self, keep_session: bool) {
        #[cfg(unix)]
        {
            let saved: Vec<u64> =
                self.tabs.iter().flat_map(|t| leaves(&t.root)).filter_map(|id| self.panes.get(&id)?.daemon_id).collect();
            let all: Vec<u64> = self.panes.values().filter_map(|p| p.daemon_id).collect();
            for id in to_kill_on_exit(keep_session, &saved, &all) {
                crate::daemon::kill(id);
            }
        }
    }

    /// Cierra los paneles del daemon que nadie tiene conectados ni reclamó al restaurar (p. ej. con
    /// `restore_sessions = false`, o si la app se cayó antes de guardar el estado). Corre aunque el
    /// daemon esté apagado en la config, para no dejar procesos de una vez que estuvo prendido.
    pub(super) fn daemon_close_orphans(&mut self) {
        #[cfg(unix)]
        {
            let ours: Vec<u64> = self.panes.values().filter_map(|p| p.daemon_id).collect();
            for id in orphans(&ours, &crate::daemon::list()) {
                crate::daemon::kill_in_background(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::to_kill_on_exit;

    #[cfg(unix)]
    #[test]
    fn orphans_spare_another_live_window() {
        use crate::daemon::SessionInfo;
        let s = |id, attached| SessionInfo { id, attached, ..Default::default() };
        // Sola: se cierra lo desconectado que no es nuestro.
        assert_eq!(super::orphans(&[1], &[s(1, true), s(2, false)]), vec![2]);
        // Con otra ventana conectada (el 3), no se toca nada.
        assert!(super::orphans(&[1], &[s(1, true), s(2, false), s(3, true)]).is_empty());
    }

    /// Mientras se espera el arranque, el estado (sin pestañas todavía) no pisa state.json.
    #[test]
    fn no_state_writes_while_restore_waits() {
        assert!(!super::state_writable(true));
        assert!(super::state_writable(false));
    }

    #[test]
    fn exit_kills_what_nobody_will_reclaim() {
        // Restauración prendida: el panel 3 (la terminal rápida) no va al estado y se mata.
        assert_eq!(to_kill_on_exit(true, &[1, 2], &[1, 2, 3]), vec![3]);
        // Apagada: nada se va a reconectar, se mata todo.
        assert_eq!(to_kill_on_exit(false, &[1, 2], &[1, 2, 3]), vec![1, 2, 3]);
        assert!(to_kill_on_exit(true, &[1], &[1]).is_empty());
    }
}
