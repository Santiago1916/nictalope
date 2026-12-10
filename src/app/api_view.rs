//! La app atiende la API de los agentes (`nictalope split|send|read-screen|notify|list`): el
//! pedido llega por el canal de los hooks (ver `api.rs`) y se contesta en el mismo cuadro.

use super::*;
use crate::api::{Access, Call, Request};
use crate::notice::Kind as Notice;
use serde_json::{Value, json};

impl App {
    pub(super) fn handle_api(&mut self, ev: crate::bridge::BridgeEvent) {
        // Con la app ocupada (o la ventana dormida) el CLI ya se rindió o está por hacerlo: un pedido
        // vencido se descarta en vez de ejecutarse tarde (y quizás dos veces, si se reintentó).
        if crate::api::expired(ev.at, crate::flight::now_ms()) {
            if let Some(r) = ev.reply {
                let _ = r.send(crate::api::err("el pedido venció antes de que nictalope lo atendiera"));
            }
            return;
        }
        let answer = match Call::from_payload(&ev.payload) {
            Some(call) if self.cfg.api.enabled => match self.run_api(call) {
                Ok(v) => crate::api::ok(v),
                Err(e) => crate::api::err(&e),
            },
            Some(_) => crate::api::err("la API está apagada en el config ([api] enabled = false)"),
            None => crate::api::err("pedido inválido"),
        };
        if let Some(r) = ev.reply {
            let _ = r.send(answer);
        }
    }

    fn run_api(&mut self, call: Call) -> Result<Value, String> {
        let Call { caller, request } = call;
        let cfg = self.cfg.api.clone();
        let target = |t: Option<PaneId>, access: Access, app: &App| -> Result<PaneId, String> {
            let id = t.unwrap_or(caller);
            if !app.panes.contains_key(&id) {
                return Err(format!("no hay un panel {id} (ver `nictalope list`)"));
            }
            crate::api::resolve_target(caller, t, access, &cfg, |id| app.opened_by(caller, id))
        };
        match request {
            Request::Split { target: t, down, cwd, command, focus } => {
                let at = target(t, Access::Other, self)?;
                // Un agente retenido por el presupuesto (y en modo bypass) no abre otro agente al lado.
                if command.as_deref().is_some_and(|c| !c.trim().is_empty()) && self.budget_holds(caller) {
                    return Err("el panel está sin presupuesto: no puede abrir otro panel con un comando".into());
                }
                if let Some(c) = cwd.as_ref().filter(|c| !c.is_dir()) {
                    return Err(format!("no existe la carpeta {}", c.display()));
                }
                let id = self.split_at(caller, at, if down { Dir::Column } else { Dir::Row }, cwd, command.as_deref(), focus)?;
                if let Some(p) = self.panes.get_mut(&id) {
                    p.opened_by = Some(caller);
                }
                Ok(json!({"id": id}))
            }
            Request::Send { target: t, text, enter } => {
                let id = target(t, Access::Send, self)?;
                // Sin presupuesto (o esperando el costo del turno): un prompt va a la cola del panel y
                // un pegado suelto o un Enter solo no se escriben (completarían lo que quedó a medias).
                if self.budget_gate_send(id, if enter { &text } else { "" }) {
                    // Encolado sale después (no es un error: reintentarlo lo duplicaría); lo demás no se
                    // escribió y vuelve como error, para que el CLI lo diga y termine con 1.
                    return if enter && !text.trim().is_empty() {
                        Ok(json!({"queued": "el panel está sin presupuesto: el texto quedó en su cola de nictalope"}))
                    } else {
                        Err("el panel está sin presupuesto: nictalope no escribió nada".into())
                    };
                }
                // Trae un secreto: se pega cuando la persona lo confirme (o tapado, si lo elige).
                let held = if enter { self.hold_send(vec![id], &text, None) } else { self.hold_paste(id, &text) };
                if held {
                    return Ok(json!({"pending": "el texto parece traer un secreto: nictalope pidió confirmación"}));
                }
                if enter {
                    // Por el Outbox: el pegado ahora y su Enter aparte (si va pegado, la TUI lo toma como salto de línea).
                    let now = Instant::now();
                    if text.is_empty() {
                        self.orch.outbox.enter_at(id, now);
                    } else {
                        self.orch.outbox.paste_at(id, text, now);
                    }
                    self.tick_outbox();
                } else if let Some(p) = self.panes.get_mut(&id) {
                    p.paste(&text);
                }
                Ok(Value::Null)
            }
            Request::ReadScreen { target: t, lines } => {
                let id = target(t, Access::Read, self)?;
                let mut text = crate::api::screen_text(&self.panes[&id].term.lock(), lines);
                // Lo que lee un agente viaja a su modelo: los secretos van tapados, como en pantalla.
                if self.cfg.secrets.mask {
                    text = crate::secrets_guard::redact(&text);
                }
                Ok(json!({"text": text}))
            }
            Request::Notify { title, body } => {
                let (t, b) = if body.is_empty() { ("nictalope", title.as_str()) } else { (title.as_str(), body.as_str()) };
                platform::notify(Notice::Info, Some(caller), t, b);
                // El aviso de la app también tapa secretos, como la notificación del sistema.
                self.toast_kind(Notice::Info, platform::notify_toast(&title, &body));
                Ok(Value::Null)
            }
            Request::List => Ok(json!({"panes": self.api_list(caller)})),
            Request::TaskNew { title, base, agent, prompt } => {
                if !self.cfg.api.create_tasks {
                    return Err("crear tareas desde un agente está apagado en el config ([api] create_tasks = false)".into());
                }
                if self.budget_holds(caller) {
                    return Err("el panel está sin presupuesto: no puede abrir otra tarea".into());
                }
                self.api_task_new(caller, crate::app::tasks_view::ApiTask { title, base, agent, prompt })
            }
            Request::TaskList { all } => Ok(json!({"tasks": self.api_task_list(caller, all)})),
        }
    }

    /// Divide `at` (no necesariamente el enfocado). Con `focus`, el panel nuevo queda enfocado; si
    /// no, el foco no se mueve (el agente que lo pidió sigue en lo suyo).
    fn split_at(
        &mut self,
        caller: PaneId,
        at: PaneId,
        dir: Dir,
        cwd: Option<PathBuf>,
        command: Option<&str>,
        focus: bool,
    ) -> Result<PaneId, String> {
        let ti = self.tabs.iter().position(|t| leaves(&t.root).contains(&at)).ok_or("el panel no está en ninguna pestaña")?;
        let inherit_from = split_inherit_from(caller, at, self.cfg.api.send_other_panes);
        let cwd = cwd.or_else(|| self.procs.get(&inherit_from).and_then(|p| p.cwd.clone()));
        let a = self.last_area;
        let half = match dir {
            Dir::Row => Rect::from_min_size(a.min, vec2(a.width() / 2.0, a.height())),
            Dir::Column => Rect::from_min_size(a.min, vec2(a.width(), a.height() / 2.0)),
        };
        let size = self.grid_size(half);
        let profile = self.panes.get(&inherit_from).and_then(|p| p.profile.clone());
        let id = self.spawn_pane(cwd, command, size, profile).ok_or("no se pudo abrir el panel")?;
        let tab = &mut self.tabs[ti];
        tab.root.split(at, id, dir);
        if focus {
            tab.focused = id;
            self.active = ti;
        }
        Ok(id)
    }

    /// ¿`id` lo abrió `caller` por la API (o uno de los que abrió él, y así)? El panel que lo abrió
    /// puede ya no estar: entonces la cadena se corta ahí.
    fn opened_by(&self, caller: PaneId, id: PaneId) -> bool {
        let mut at = id;
        for _ in 0..64 {
            match self.panes.get(&at).and_then(|p| p.opened_by) {
                Some(parent) if parent == caller => return true,
                Some(parent) => at = parent,
                None => return false,
            }
        }
        false
    }

    /// Los paneles, en el orden de las pestañas.
    fn api_list(&self, caller: PaneId) -> Vec<Value> {
        let mut out = Vec::new();
        for (ti, tab) in self.tabs.iter().enumerate() {
            for id in leaves(&tab.root) {
                let Some(p) = self.panes.get(&id) else { continue };
                let proc = self.procs.get(&id);
                let status = if p.hook.as_ref().is_some_and(|h| h.needs_permission) {
                    "permission"
                } else {
                    match p.status {
                        Status::Idle => "idle",
                        Status::Working => "working",
                        Status::Done => "done",
                        Status::Waiting => "waiting",
                    }
                };
                out.push(json!({
                    "id": id,
                    "tab": ti + 1,
                    "title": self.display_name(id),
                    "cwd": proc.and_then(|x| x.cwd.as_ref()).map(|c| c.to_string_lossy().into_owned()),
                    "agent": proc.and_then(|x| x.agent),
                    "status": status,
                    "focused": ti == self.active && tab.focused == id,
                    "caller": id == caller,
                }));
            }
        }
        out
    }
}

/// De qué panel hereda el nuevo split su perfil y su carpeta por defecto.
/// Si `caller` divide otro panel sin `send_other_panes`, hereda de `caller` (no de `at`) para no
/// tomar el perfil ni los secretos de otro panel.
fn split_inherit_from(caller: PaneId, at: PaneId, send_other_panes: bool) -> PaneId {
    if at != caller && !send_other_panes { caller } else { at }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_other_pane_inherits_from_caller_without_send_other_panes() {
        assert_eq!(split_inherit_from(1, 1, false), 1);
        assert_eq!(split_inherit_from(1, 2, false), 1);
        assert_eq!(split_inherit_from(1, 2, true), 2);
    }
}
