//! Integración de la terminal web remota (`[remote]`) en la app:
//! - ciclo de vida del servidor (`remote_init`, `remote_tick`, `remote_shutdown`);
//! - ejecución de comandos que llegan desde el celular (entrada, prompts, aprobaciones, abrir paneles);
//! - modal con código QR, enlace de emparejamiento, selector Tailscale/LAN/local y rotación de token.
//!
//! Es un `Feature`: lee los paneles y las decisiones pendientes a través de `Services`, y lo que
//! llega del celular (escribir, mandar un prompt, aprobar, abrir un panel, enfocar) vuelve a la
//! ventana como `Request`s.

use super::feature::{Feature, Request, Services};
use super::*;
use crate::remote::{NetAddrs, RemoteCommand, RemoteServer, capture_screen, detect_net_addrs, qr};
use crate::waker::Waker;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum BindMode {
    Tailscale,
    Lan,
    #[default]
    Local,
}

pub(super) struct Remote {
    server: Option<RemoteServer>,
    modal_open: bool,
    net: NetAddrs,
    net_loaded: bool,
    bind_mode: BindMode,
    read_only: bool,
    allow_spawn: bool,
    last_state_push: Instant,
    last_screen_push: Instant,
    /// Commands from the phone ran since the last state it got: send it the new one on the next frame.
    state_dirty: bool,
    error: Option<String>,
    /// Whether dictated text is sent right away (the voice setting, mirrored for the phone).
    pub(super) voice_auto_send: bool,
    /// A task's diff is being read: one at a time, and requests that come meanwhile are dropped.
    diff_busy: Arc<AtomicBool>,
}

impl Default for Remote {
    fn default() -> Self {
        Self {
            server: None,
            modal_open: false,
            net: NetAddrs::default(),
            net_loaded: false,
            bind_mode: BindMode::Local,
            read_only: false,
            allow_spawn: true,
            last_state_push: Instant::now() - Duration::from_secs(10),
            last_screen_push: Instant::now() - Duration::from_secs(10),
            state_dirty: false,
            error: None,
            voice_auto_send: true,
            diff_busy: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl App {
    /// A push to the phone (`[integrations.push]`), linking to the remote page when it is running
    /// and `click = true`.
    pub(super) fn phone_push(&self, title: &str, body: &str) {
        let push = &self.cfg.integrations.push;
        if push.enabled {
            let click = push_link(push, || self.features.remote.page_url());
            platform::push_click(&push.url, title, body, click.as_deref());
        }
    }
}

/// The link a push carries: the remote page, only when `[integrations.push] click = true` (it sends
/// the remote's LAN or Tailscale address to the push service).
fn push_link(push: &crate::config::PushConfig, page_url: impl FnOnce() -> Option<String>) -> Option<String> {
    if push.click { page_url() } else { None }
}

/// The answer to a diff asked for while another is being read (the page shows `error`).
fn diff_busy_event(task: u64) -> String {
    json!({"type": "task_diff", "task": task, "error": "Hay otro diff leyéndose; vuelve a intentarlo en un momento."}).to_string()
}

/// Clears the diff flag when the worker ends, also if it panics.
struct DiffBusy(Arc<AtomicBool>);

impl DiffBusy {
    /// Takes the one diff slot; `None` while another diff is being read.
    fn claim(flag: &Arc<AtomicBool>) -> Option<Self> {
        (!flag.swap(true, Ordering::AcqRel)).then(|| Self(flag.clone()))
    }
}

impl Drop for DiffBusy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Feature for Remote {
    /// Atiende comandos entrantes del celular y publica estado/pantalla a los clientes conectados.
    fn tick(&mut self, cx: &mut Services) {
        let cmds = match &self.server {
            Some(srv) => srv.take_commands(),
            None => return,
        };
        let ran = !cmds.is_empty();
        for cmd in cmds {
            // A task's diff is read off the UI thread and comes back as a `task_diff` event. One at
            // a time: a request that comes while another runs is dropped, and the phone is told so
            // (it asks again).
            if let RemoteCommand::TaskDiff { task } = cmd {
                if !cx.cfg.tasks.enabled {
                    continue;
                }
                if let (Some(t), Some(srv)) = (cx.tasks.get(task).cloned(), &self.server) {
                    let (events, mask) = (srv.events(), cx.cfg.secrets.mask);
                    match DiffBusy::claim(&self.diff_busy) {
                        Some(busy) => {
                            let _ = std::thread::Builder::new().name("nictalope-remote-diff".into()).spawn(move || {
                                let _busy = busy;
                                events.publish(crate::tasks::phone_diff(&t, mask).to_string());
                            });
                        }
                        None => events.publish(diff_busy_event(task)),
                    }
                }
                continue;
            }
            if let Some(request) = request_for(cmd, |id| cx.panes.get(id).is_some()) {
                cx.request(request);
            }
        }

        let (clients, subs) = match &self.server {
            Some(srv) => (srv.client_count(), srv.subscribed_panes()),
            None => return,
        };
        if clients == 0 {
            return;
        }

        let due = self.last_state_push.elapsed() >= Duration::from_millis(250);
        if publish_state_now(due, self.state_dirty, ran) {
            let state_json = self.state_json(cx);
            if let Some(srv) = &self.server {
                srv.publish_state(state_json);
            }
            self.last_state_push = Instant::now();
            self.state_dirty = false;
        }
        if ran {
            // The commands run when this tick returns: publish the state they leave on the next frame.
            self.state_dirty = true;
            (cx.wake)();
        }

        if !subs.is_empty() && self.last_screen_push.elapsed() >= Duration::from_millis(80) {
            let mask = cx.cfg.secrets.mask;
            let mut updates = Vec::with_capacity(subs.len());
            for (pid, hist) in subs {
                if let Some(p) = cx.panes.get(pid) {
                    let payload = capture_screen(pid, &p.term.lock(), hist, mask);
                    if let Ok(text) = serde_json::to_string(&payload) {
                        updates.push((pid, text));
                    }
                }
            }
            if let Some(srv) = &self.server {
                for (pid, text) in updates {
                    srv.publish_screen(pid, text);
                }
            }
            self.last_screen_push = Instant::now();
        }
    }

    fn overlay(&mut self, ui: &mut egui::Ui, cx: &mut Services) {
        self.modal(ui, cx);
    }

    fn shutdown(&mut self) {
        self.stop();
    }
}

impl Remote {
    /// Arranca el servidor remoto al iniciar la app si `[remote] enabled = true`.
    pub(super) fn init(&mut self, cx: &Services) {
        self.read_only = cx.cfg.remote.read_only;
        self.allow_spawn = cx.cfg.remote.allow_spawn;
        if cx.cfg.remote.enabled {
            self.start_with(cx.wake, &cx.cfg.remote.bind, cx.cfg.remote.port);
        }
    }

    pub(super) fn active(&self) -> bool {
        self.server.is_some()
    }

    pub(super) fn clients(&self) -> usize {
        self.server.as_ref().map(|s| s.client_count()).unwrap_or(0)
    }

    pub(super) fn broadcast_voice(&self, payload: String) {
        if let Some(srv) = &self.server {
            srv.publish_voice(payload);
        }
    }

    /// The remote page without its token (the phone already has the cookie), when it is reachable
    /// from another device: what a push notification opens.
    pub(super) fn page_url(&self) -> Option<String> {
        let srv = self.server.as_ref()?;
        let (bind, display) = self.bind_and_display();
        (bind != "127.0.0.1").then(|| format!("http://{display}:{}/", srv.port()))
    }

    pub(super) fn toggle_modal(&mut self) {
        self.modal_open = !self.modal_open;
        if self.modal_open {
            self.ensure_net();
        }
    }

    fn ensure_net(&mut self) {
        if self.net_loaded {
            return;
        }
        self.net = detect_net_addrs();
        self.net_loaded = true;
        // Por defecto al abrir el modal: Tailscale si está disponible, si no LAN, si no loopback.
        if self.server.is_none() {
            self.bind_mode = if self.net.tailscale.is_some() {
                BindMode::Tailscale
            } else if self.net.lan.is_some() {
                BindMode::Lan
            } else {
                BindMode::Local
            };
        }
    }

    fn bind_and_display(&self) -> (String, String) {
        match self.bind_mode {
            BindMode::Tailscale => {
                if let Some(ip) = &self.net.tailscale {
                    (ip.clone(), ip.clone())
                } else {
                    ("127.0.0.1".into(), "127.0.0.1".into())
                }
            }
            BindMode::Lan => {
                let display = self.net.lan.clone().unwrap_or_else(|| "127.0.0.1".into());
                ("0.0.0.0".into(), display)
            }
            BindMode::Local => ("127.0.0.1".into(), "127.0.0.1".into()),
        }
    }

    fn start_with(&mut self, wake: &Waker, bind: &str, port: u16) {
        self.error = None;
        match RemoteServer::start(bind, port, self.read_only, self.allow_spawn, wake.clone()) {
            Ok(srv) => {
                // Test hook, debug builds only: where to leave the pairing link (it carries the
                // token), owner-only (scripts drive the page with it).
                #[cfg(debug_assertions)]
                if let Some(path) = std::env::var_os("NICTALOPE_DEMO_REMOTE_URL_FILE") {
                    crate::state::write_private(std::path::Path::new(&path), &srv.pairing_url("127.0.0.1"));
                }
                self.server = Some(srv);
                self.last_state_push = Instant::now() - Duration::from_secs(10);
                self.last_screen_push = Instant::now() - Duration::from_secs(10);
            }
            Err(e) => {
                self.error = Some(e.to_string());
            }
        }
    }

    fn stop(&mut self) {
        if let Some(srv) = self.server.take() {
            srv.stop();
        }
    }

    fn state_json(&self, cx: &Services) -> String {
        let focused = cx.focused;
        let mut panes_json = Vec::new();
        for (ti, ids) in cx.panes.by_tab() {
            for id in ids {
                let Some(p) = cx.panes.get(id) else { continue };
                let proc = cx.panes.proc(id);
                let h = p.hook.as_ref();
                let claude = proc.and_then(|x| x.claude.as_ref());
                let cwd = proc.and_then(|x| x.cwd.as_ref()).map(|c| short_path(c));
                let branch = cx.panes.branch(id);
                let status = match p.status {
                    Status::Idle => "idle",
                    Status::Working => "working",
                    Status::Done => "done",
                    Status::Waiting => "waiting",
                };
                let model = claude.and_then(|c| c.model.as_deref()).or_else(|| h.and_then(|h| h.quota.model.as_deref()));
                let cost_usd = h.and_then(|h| h.quota.cost_usd);
                let context_pct = h.and_then(|h| h.quota.context_pct);
                let total_tokens =
                    claude.map(|c| c.total_tokens).filter(|&n| n > 0).or_else(|| h.and_then(|h| h.quota.total_tokens));
                panes_json.push(json!({
                    "id": id,
                    "tab": ti,
                    "title": cx.panes.display_name(id),
                    "focused": Some(id) == focused,
                    "cwd": cwd,
                    "branch": branch,
                    "agent": proc.and_then(|x| x.agent),
                    "status": status,
                    "needs_permission": h.is_some_and(|h| h.needs_permission),
                    "model": model,
                    "cost_usd": cost_usd,
                    "context_pct": context_pct,
                    "total_tokens": total_tokens,
                    "cols": p.cols,
                    "rows": p.rows,
                }));
            }
        }

        let approvals_json: Vec<_> = cx
            .approvals
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let has_sugg = a.suggestions.as_array().is_some_and(|s| !s.is_empty());
                let summary = if cx.cfg.secrets.mask { crate::secrets_guard::redact(&a.summary) } else { a.summary.clone() };
                json!({
                    "index": i,
                    "pane": a.pane,
                    "pane_name": cx.panes.display_name(a.pane),
                    "tool": a.tool,
                    "summary": summary,
                    "has_suggestions": has_sugg,
                })
            })
            .collect();

        let launchers_json: Vec<_> = cx.cfg.launchers.iter().map(|l| json!({"name": l.name, "command": l.command})).collect();

        let (ro, spawn) = match &self.server {
            Some(s) => (s.read_only(), s.allow_spawn()),
            None => (self.read_only, self.allow_spawn),
        };
        json!({
            "type": "state",
            "read_only": ro,
            "allow_spawn": spawn,
            "voice_locale": voice_view::locale(cx.cfg, cx.lang),
            "voice_auto_send": self.voice_auto_send,
            "panes": panes_json,
            "tasks": if cx.cfg.tasks.enabled { cx.tasks.remote_json(&cx.panes) } else { Vec::new() },
            "approvals": approvals_json,
            "launchers": launchers_json,
        })
        .to_string()
    }

    /// Modal de configuración y código QR para emparejar el celular.
    fn modal(&mut self, ui: &mut egui::Ui, cx: &mut Services) {
        if !self.modal_open {
            return;
        }
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.modal_open = false;
            return;
        }
        let mut open = self.modal_open;
        let mut do_start = false;
        let mut do_stop = false;
        let mut do_rotate = false;
        let mut copy_url: Option<String> = None;
        let (look, kit) = (cx.look, cx.kit());

        egui::Window::new(t("remote.modal_title"))
            .id(Id::unique("remote_modal"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .max_width(420.0)
            .show(&ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let active = self.server.is_some();

                // Selector de red (solo editable cuando está apagado; al cambiar se reinicia).
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t("remote.bind_label")).size(ui_kit::TEXT_LEAD).color(look.muted));
                    ui.add_enabled_ui(!active, |ui| {
                        if let Some(ip) = &self.net.tailscale {
                            ui.selectable_value(
                                &mut self.bind_mode,
                                BindMode::Tailscale,
                                tf("remote.bind_tailscale", &[("ip", ip)]),
                            );
                        }
                        if let Some(ip) = &self.net.lan {
                            ui.selectable_value(&mut self.bind_mode, BindMode::Lan, tf("remote.bind_lan", &[("ip", ip)]));
                        }
                        ui.selectable_value(&mut self.bind_mode, BindMode::Local, t("remote.bind_local"));
                    });
                });

                // Nota de seguridad según la red elegida.
                match self.bind_mode {
                    BindMode::Tailscale => {
                        ui.label(RichText::new(t("remote.tailscale_ok")).size(ui_kit::TEXT_SMALL).color(look.accent));
                    }
                    BindMode::Lan => {
                        ui.label(RichText::new(t("remote.lan_warn")).size(ui_kit::TEXT_SMALL).color(kit.warn));
                    }
                    BindMode::Local => {}
                }

                // Opciones de permisos (aplican en vivo si ya está prendido).
                if ui.checkbox(&mut self.read_only, t("remote.read_only")).changed()
                    && let Some(srv) = &self.server
                {
                    srv.set_read_only(self.read_only);
                    self.last_state_push = Instant::now() - Duration::from_secs(10);
                }
                if ui.checkbox(&mut self.allow_spawn, t("remote.allow_spawn")).changed()
                    && let Some(srv) = &self.server
                {
                    srv.set_allow_spawn(self.allow_spawn);
                    self.last_state_push = Instant::now() - Duration::from_secs(10);
                }

                if let Some(err) = &self.error {
                    ui.label(RichText::new(err).size(ui_kit::TEXT_BODY).color(kit.danger));
                }

                ui.separator();

                if let Some(srv) = &self.server {
                    let (_, display_host) = self.bind_and_display();
                    let url = srv.pairing_url(&display_host);
                    let clients = srv.client_count();

                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("● {}", t("remote.on"))).size(ui_kit::TEXT_LEAD).color(look.accent));
                        ui.label(
                            RichText::new(tf("remote.clients", &[("n", &clients.to_string())]))
                                .size(ui_kit::TEXT_BODY)
                                .color(look.muted),
                        );
                    });

                    ui.label(RichText::new(t("remote.scan_qr")).size(ui_kit::TEXT_BODY).color(look.muted));

                    // Dibuja el código QR centrado con margen blanco (quiet zone de 4 módulos).
                    if let Some(matrix) = qr::encode(url.as_bytes()) {
                        ui.vertical_centered(|ui| {
                            paint_qr(ui, &matrix, 196.0);
                        });
                    }

                    // Enlace seleccionable.
                    let mut url_ro = url.clone();
                    ui.add(egui::TextEdit::singleline(&mut url_ro).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));

                    ui.horizontal(|ui| {
                        if ui.button(t("remote.copy_url")).clicked() {
                            copy_url = Some(url);
                        }
                        if ui.button(t("remote.rotate")).clicked() {
                            do_rotate = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button(RichText::new(t("remote.stop")).color(kit.danger)).clicked() {
                                do_stop = true;
                            }
                        });
                    });
                } else {
                    ui.label(RichText::new(t("remote.off_desc")).size(ui_kit::TEXT_LEAD).color(look.muted));
                    ui.add_space(4.0);
                    if ui
                        .add(
                            egui::Button::new(RichText::new(t("remote.start")).color(kit.on_accent))
                                .fill(look.accent)
                                .min_size(vec2(140.0, 32.0)),
                        )
                        .clicked()
                    {
                        do_start = true;
                    }
                }
            });

        self.modal_open = open;

        if do_start {
            let (bind, _) = self.bind_and_display();
            self.start_with(cx.wake, &bind, cx.cfg.remote.port);
        }
        if do_stop {
            self.stop();
        }
        if do_rotate && let Some(srv) = &self.server {
            srv.rotate_token();
            cx.toast(t("remote.rotated"));
        }
        if let Some(url) = copy_url {
            ui.ctx().copy_text(url);
            cx.toast(t("remote.copied"));
        }
    }
}

/// What the phone asked for, as a request to the window (it runs when the tick returns). A prompt
/// for a pane that no longer exists is dropped.
fn request_for(cmd: RemoteCommand, pane_exists: impl Fn(PaneId) -> bool) -> Option<Request> {
    Some(match cmd {
        RemoteCommand::Input { pane, data } => Request::Write { pane, bytes: data.into_bytes() },
        RemoteCommand::Send { pane, text, enter } => {
            if !pane_exists(pane) {
                return None;
            }
            if enter { Request::Submit { pane, text } } else { Request::PasteRaw { pane, text } }
        }
        RemoteCommand::Approval { index, decision } => Request::AnswerApproval { index, decision },
        RemoteCommand::Spawn { cwd, command, split } => {
            if split && command.is_none() {
                Request::Split
            } else {
                Request::NewTab { cwd: cwd.filter(|c| c.is_dir()), command }
            }
        }
        RemoteCommand::Focus { pane } => Request::FocusPane(pane),
        RemoteCommand::NewTask { pane, title, prompt } => {
            if !pane_exists(pane) {
                return None;
            }
            Request::NewTask { pane, title, prompt }
        }
        RemoteCommand::TaskDiff { .. } => return None,
    })
}

/// Whether to send the phone the window state this frame: every 250 ms, and on the first frame
/// without commands after some ran (so it sees what they did without waiting for the next beat).
fn publish_state_now(due: bool, dirty: bool, ran: bool) -> bool {
    due || (dirty && !ran)
}

fn paint_qr(ui: &mut egui::Ui, qr: &qr::QrMatrix, side_px: f32) {
    let quiet = 4usize;
    let total = qr.size + quiet * 2;
    let cell = (side_px / total as f32).floor().max(2.0);
    let actual = cell * total as f32;
    let (rect, _) = ui.allocate_exact_size(vec2(actual, actual), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(6), Color32::WHITE);
    for r in 0..qr.size {
        for c in 0..qr.size {
            if qr.get(r, c) {
                let x = rect.min.x + (c + quiet) as f32 * cell;
                let y = rect.min.y + (r + quiet) as f32 * cell;
                painter.rect_filled(Rect::from_min_size(egui::pos2(x, y), vec2(cell, cell)), 0.0, Color32::BLACK);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(id: PaneId) -> bool {
        id == 1
    }

    #[test]
    fn keystrokes_are_written_to_the_pane() {
        let cmd = RemoteCommand::Input { pane: 1, data: "ls\r".into() };
        assert_eq!(request_for(cmd, open), Some(Request::Write { pane: 1, bytes: b"ls\r".to_vec() }));
    }

    #[test]
    fn a_prompt_with_enter_goes_through_the_outbox_and_one_without_is_pasted() {
        let send = |enter| RemoteCommand::Send { pane: 1, text: "hola".into(), enter };
        assert_eq!(request_for(send(true), open), Some(Request::Submit { pane: 1, text: "hola".into() }));
        assert_eq!(request_for(send(false), open), Some(Request::PasteRaw { pane: 1, text: "hola".into() }));
    }

    #[test]
    fn a_prompt_for_a_closed_pane_is_dropped() {
        let cmd = RemoteCommand::Send { pane: 7, text: "hola".into(), enter: true };
        assert_eq!(request_for(cmd, open), None);
    }

    #[test]
    fn a_task_from_the_phone_needs_its_pane_and_a_diff_is_not_a_request() {
        let cmd = |pane| RemoteCommand::NewTask { pane, title: "Arreglar".into(), prompt: String::new() };
        assert_eq!(
            request_for(cmd(1), open),
            Some(Request::NewTask { pane: 1, title: "Arreglar".into(), prompt: String::new() })
        );
        assert_eq!(request_for(cmd(7), open), None);
        assert_eq!(request_for(RemoteCommand::TaskDiff { task: 3 }, open), None);
    }

    #[test]
    fn approvals_and_focus_pass_through() {
        let cmd = RemoteCommand::Approval { index: 2, decision: "deny".into() };
        assert_eq!(request_for(cmd, open), Some(Request::AnswerApproval { index: 2, decision: "deny".into() }));
        assert_eq!(request_for(RemoteCommand::Focus { pane: 7 }, open), Some(Request::FocusPane(7)));
    }

    #[test]
    fn a_bare_split_splits_and_anything_else_opens_a_tab() {
        let spawn = |split, command: Option<&str>| RemoteCommand::Spawn { cwd: None, command: command.map(String::from), split };
        assert_eq!(request_for(spawn(true, None), open), Some(Request::Split));
        assert_eq!(
            request_for(spawn(true, Some("claude")), open),
            Some(Request::NewTab { cwd: None, command: Some("claude".into()) })
        );
        assert_eq!(request_for(spawn(false, None), open), Some(Request::NewTab { cwd: None, command: None }));
    }

    #[test]
    fn a_tab_keeps_only_a_folder_that_exists() {
        let dir = std::env::temp_dir();
        let spawn = |cwd: PathBuf| RemoteCommand::Spawn { cwd: Some(cwd), command: None, split: false };
        assert_eq!(request_for(spawn(dir.clone()), open), Some(Request::NewTab { cwd: Some(dir.clone()), command: None }));
        let missing = dir.join("nictalope-no-existe-esta-carpeta");
        assert_eq!(request_for(spawn(missing), open), Some(Request::NewTab { cwd: None, command: None }));
    }

    #[test]
    fn a_push_links_to_the_remote_only_when_click_is_on() {
        let page = || Some("http://100.64.0.1:7681/".to_string());
        let mut push = crate::config::PushConfig { enabled: true, url: "https://ntfy.sh/x".into(), ..Default::default() };
        assert!(!push.click);
        assert_eq!(push_link(&push, page), None);
        push.click = true;
        assert_eq!(push_link(&push, page).as_deref(), Some("http://100.64.0.1:7681/"));
        // On, but the remote is off or only local.
        assert_eq!(push_link(&push, || None), None);
    }

    #[test]
    fn one_diff_at_a_time() {
        let flag = Arc::new(AtomicBool::new(false));
        let first = DiffBusy::claim(&flag).expect("free");
        assert!(DiffBusy::claim(&flag).is_none());
        drop(first);
        assert!(DiffBusy::claim(&flag).is_some());
        // Dropped right away above: free again.
        assert!(!flag.load(Ordering::Acquire));
        let busy: serde_json::Value = serde_json::from_str(&diff_busy_event(4)).unwrap();
        assert_eq!((busy["type"].as_str(), busy["task"].as_u64()), (Some("task_diff"), Some(4)));
        assert!(busy["error"].is_string());
    }

    #[test]
    fn the_state_goes_out_on_the_beat_and_right_after_commands_stop() {
        // Every 250 ms, with or without commands.
        assert!(publish_state_now(true, false, false));
        assert!(publish_state_now(true, true, true));
        // Commands this frame: wait for the next one, when they have run.
        assert!(!publish_state_now(false, true, true));
        assert!(!publish_state_now(false, false, true));
        // The first frame after they ran.
        assert!(publish_state_now(false, true, false));
        // Nothing new.
        assert!(!publish_state_now(false, false, false));
    }
}
