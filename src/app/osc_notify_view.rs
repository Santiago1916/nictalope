//! Los avisos que piden los programas por OSC 9, 99 y 777 (ver `osc_notify.rs`): notificación del
//! sistema y, si la ventana tiene el foco, también el aviso de la app.

use super::*;
use crate::notice::Kind as Notice;
use crate::osc_notify::Occasion;

impl App {
    /// Los avisos de este cuadro. Se vacía la cola aunque estén apagados, para que no se acumulen.
    pub(super) fn drain_osc_notify(&mut self, window_focused: bool) {
        let notices = crate::osc_notify::drain();
        if notices.is_empty() || !self.cfg.notify.osc {
            return;
        }
        let visible = self.tabs.get(self.active).map(|t| leaves(&t.root)).unwrap_or_default();
        for (pane, n) in notices {
            if !self.panes.contains_key(&pane) {
                continue;
            }
            let show = match n.occasion {
                Occasion::Always => true,
                Occasion::Unfocused => !window_focused,
                Occasion::Invisible => !window_focused || !visible.contains(&pane),
            };
            if !show {
                continue;
            }
            // Siempre con el número del panel delante (no su título, que lo pone el programa): un
            // programa no puede hacerse pasar por nictalope.
            let pane_label = tf("pane.n", &[("n", &pane.to_string())]);
            let title = crate::osc_notify::shown_title(&pane_label, &n.title);
            platform::notify(Notice::Info, Some(pane), &title, &n.body);
            let line = if n.body.is_empty() { title.clone() } else { format!("{title} — {}", n.body) };
            if window_focused {
                self.toast_kind(Notice::Info, line);
            } else if self.cfg.integrations.push.enabled {
                platform::push(&self.cfg.integrations.push.url, &title, &n.body);
            }
        }
    }
}
