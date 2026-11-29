//! Enganches del daemon dueño de los PTY (ver daemon.rs): reconectar los paneles que siguieron
//! vivos al reabrir, desconectar al cerrar la ventana solo los que van al estado guardado (y matar
//! el resto), cerrar un daemon de otra versión y lo que quedó sin que ningún panel lo reclame.

use super::*;

#[derive(Default)]
pub(super) struct DaemonSide {
    /// Paneles reconectados en esta restauración (para el aviso).
    reattached: usize,
    /// Ya se avisó que un panel quedó dentro de la app (el daemon no respondió).
    warned_local: bool,
}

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

impl App {
    /// Lanza el daemon en segundo plano al abrir la app (si está prendido).
    pub(super) fn daemon_prewarm(&self) {
        #[cfg(unix)]
        if self.cfg.daemon.active() {
            crate::daemon::prewarm(&self.cfg.daemon);
        }
    }

    /// Un daemon de otra versión no se puede reconectar y sus agentes seguirían vivos junto a los
    /// que retoma la restauración: se cierra (corre aunque el daemon esté apagado en la config).
    pub(super) fn daemon_retire_old(&mut self) {
        #[cfg(unix)]
        if crate::daemon::retire_incompatible() {
            self.toast(t("toast.daemon_retired").to_string());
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
    pub(super) fn daemon_on_exit(&mut self) {
        #[cfg(unix)]
        {
            let saved: Vec<u64> =
                self.tabs.iter().flat_map(|t| leaves(&t.root)).filter_map(|id| self.panes.get(&id)?.daemon_id).collect();
            let all: Vec<u64> = self.panes.values().filter_map(|p| p.daemon_id).collect();
            for id in to_kill_on_exit(self.cfg.terminal.restore_sessions, &saved, &all) {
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
            for s in crate::daemon::list() {
                if !s.attached && !ours.contains(&s.id) {
                    crate::daemon::kill_in_background(s.id);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::to_kill_on_exit;

    #[test]
    fn exit_kills_what_nobody_will_reclaim() {
        // Restauración prendida: el panel 3 (la terminal rápida) no va al estado y se mata.
        assert_eq!(to_kill_on_exit(true, &[1, 2], &[1, 2, 3]), vec![3]);
        // Apagada: nada se va a reconectar, se mata todo.
        assert_eq!(to_kill_on_exit(false, &[1, 2], &[1, 2, 3]), vec![1, 2, 3]);
        assert!(to_kill_on_exit(true, &[1], &[1]).is_empty());
    }
}
