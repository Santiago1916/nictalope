//! Enganches del daemon dueño de los PTY (ver daemon.rs): reconectar los paneles que siguieron
//! vivos al reabrir, desconectarlos (sin matarlos) al cerrar la ventana y cerrar lo que quedó en el
//! daemon sin que ningún panel lo reclame.

use super::*;

#[derive(Default)]
pub(super) struct DaemonSide {
    /// Paneles reconectados en esta restauración (para el aviso).
    reattached: usize,
}

impl App {
    /// Reconecta el panel `did` del daemon con lo que guardó el estado. `None` si el daemon está
    /// apagado o ya no lo tiene: entonces se restaura como siempre.
    pub(super) fn daemon_attach(
        &mut self,
        did: u64,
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
            let size = self.grid_size(self.last_area);
            match Pane::attach(id, &self.cfg, did, size, self.tx.clone(), self.ctx.clone()) {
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
                    eprintln!("nictalope: el panel {did} ya no está en el daemon ({e}); se restaura de nuevo");
                    None
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (did, command, session_id, profile);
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

    /// Al cerrar la ventana: los paneles se sueltan sin matar sus procesos en el daemon.
    pub(super) fn daemon_detach_all(&mut self) {
        for p in self.panes.values_mut() {
            p.detach_on_drop();
        }
    }

    /// Cierra los paneles del daemon que nadie tiene conectados ni reclamó al restaurar (p. ej. con
    /// `restore_sessions = false`, o si la app se cayó antes de guardar el estado). Corre aunque el
    /// daemon esté apagado en la config, para no dejar procesos de una vez que estuvo prendido.
    pub(super) fn daemon_close_orphans(&mut self) {
        #[cfg(unix)]
        {
            let ours: Vec<u64> = self.panes.values().filter_map(|p| p.daemon_id).collect();
            for s in crate::daemon::list() {
                if !s.attached && !ours.contains(&s.id) {
                    crate::daemon::kill_in_background(s.id);
                }
            }
        }
    }
}
