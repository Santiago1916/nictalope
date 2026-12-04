//! Integración de la terminal web remota (`[remote]`) en la app:
//! - ciclo de vida del servidor (`remote_init`, `remote_tick`, `remote_shutdown`);
//! - ejecución de comandos que llegan desde el celular (entrada, prompts, aprobaciones, abrir paneles);
//! - modal con código QR, enlace de emparejamiento, selector Tailscale/LAN/local y rotación de token.

use super::*;
use crate::remote::{NetAddrs, RemoteCommand, RemoteServer, capture_screen, detect_net_addrs, qr};
use serde_json::json;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum BindMode {
    Tailscale,
    Lan,
    #[default]
    Local,
}

pub(super) struct RemoteSide {
    server: Option<RemoteServer>,
    modal_open: bool,
    net: NetAddrs,
    net_loaded: bool,
    bind_mode: BindMode,
    read_only: bool,
    allow_spawn: bool,
    last_state_push: Instant,
    last_screen_push: Instant,
    error: Option<String>,
}

impl Default for RemoteSide {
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
            error: None,
        }
    }
}

impl App {
    /// Arranca el servidor remoto al iniciar la app si `[remote] enabled = true`.
    pub(super) fn remote_init(&mut self) {
        self.remote.read_only = self.cfg.remote.read_only;
        self.remote.allow_spawn = self.cfg.remote.allow_spawn;
        if self.cfg.remote.enabled {
            self.remote_start_with(&self.cfg.remote.bind.clone(), self.cfg.remote.port);
        }
    }

    pub(super) fn remote_active(&self) -> bool {
        self.remote.server.is_some()
    }

    pub(super) fn remote_clients(&self) -> usize {
        self.remote.server.as_ref().map(|s| s.client_count()).unwrap_or(0)
    }

    pub(super) fn remote_broadcast_voice(&self, payload: String) {
        if let Some(srv) = &self.remote.server {
            srv.publish_voice(payload);
        }
    }

    pub(super) fn toggle_remote_modal(&mut self) {
        self.remote.modal_open = !self.remote.modal_open;
        if self.remote.modal_open {
            self.remote_ensure_net();
        }
    }

    fn remote_ensure_net(&mut self) {
        if self.remote.net_loaded {
            return;
        }
        self.remote.net = detect_net_addrs();
        self.remote.net_loaded = true;
        // Por defecto al abrir el modal: Tailscale si está disponible, si no LAN, si no loopback.
        if self.remote.server.is_none() {
            self.remote.bind_mode = if self.remote.net.tailscale.is_some() {
                BindMode::Tailscale
            } else if self.remote.net.lan.is_some() {
                BindMode::Lan
            } else {
                BindMode::Local
            };
        }
    }

    fn remote_bind_and_display(&self) -> (String, String) {
        match self.remote.bind_mode {
            BindMode::Tailscale => {
                if let Some(ip) = &self.remote.net.tailscale {
                    (ip.clone(), ip.clone())
                } else {
                    ("127.0.0.1".into(), "127.0.0.1".into())
                }
            }
            BindMode::Lan => {
                let display = self.remote.net.lan.clone().unwrap_or_else(|| "127.0.0.1".into());
                ("0.0.0.0".into(), display)
            }
            BindMode::Local => ("127.0.0.1".into(), "127.0.0.1".into()),
        }
    }

    fn remote_start_with(&mut self, bind: &str, port: u16) {
        self.remote.error = None;
        let ctx = self.ctx.clone();
        let wake: crate::remote::Wake = Arc::new(move || ctx.request_repaint());
        match RemoteServer::start(bind, port, self.remote.read_only, self.remote.allow_spawn, wake) {
            Ok(srv) => {
                self.remote.server = Some(srv);
                self.remote.last_state_push = Instant::now() - Duration::from_secs(10);
                self.remote.last_screen_push = Instant::now() - Duration::from_secs(10);
            }
            Err(e) => {
                self.remote.error = Some(e.to_string());
            }
        }
    }

    pub(super) fn remote_shutdown(&mut self) {
        if let Some(srv) = self.remote.server.take() {
            srv.stop();
        }
    }

    /// Atiende comandos entrantes del celular y publica estado/pantalla a los clientes conectados.
    pub(super) fn remote_tick(&mut self) {
        let cmds = match &self.remote.server {
            Some(srv) => srv.take_commands(),
            None => return,
        };
        for cmd in cmds {
            self.run_remote_command(cmd);
        }

        let (clients, subs) = match &self.remote.server {
            Some(srv) => (srv.client_count(), srv.subscribed_panes()),
            None => return,
        };
        if clients == 0 {
            return;
        }

        if self.remote.last_state_push.elapsed() >= Duration::from_millis(250) {
            let state_json = self.build_remote_state();
            if let Some(srv) = &self.remote.server {
                srv.publish_state(state_json);
            }
            self.remote.last_state_push = Instant::now();
        }

        if !subs.is_empty() && self.remote.last_screen_push.elapsed() >= Duration::from_millis(80) {
            let mask = self.cfg.secrets.mask;
            let mut updates = Vec::with_capacity(subs.len());
            for (pid, hist) in subs {
                if let Some(p) = self.panes.get(&pid) {
                    let payload = capture_screen(pid, &p.term.lock(), hist, mask);
                    if let Ok(text) = serde_json::to_string(&payload) {
                        updates.push((pid, text));
                    }
                }
            }
            if let Some(srv) = &self.remote.server {
                for (pid, text) in updates {
                    srv.publish_screen(pid, text);
                }
            }
            self.remote.last_screen_push = Instant::now();
        }
    }

    fn run_remote_command(&mut self, cmd: RemoteCommand) {
        match cmd {
            RemoteCommand::Input { pane, data } => {
                if let Some(p) = self.panes.get_mut(&pane) {
                    p.write(data.into_bytes());
                }
            }
            RemoteCommand::Send { pane, text, enter } => {
                if !self.panes.contains_key(&pane) {
                    return;
                }
                if enter {
                    let now = Instant::now();
                    if text.is_empty() {
                        self.orch.outbox.enter_at(pane, now);
                    } else {
                        self.orch.outbox.paste_at(pane, text, now);
                    }
                    self.tick_outbox();
                } else if let Some(p) = self.panes.get_mut(&pane) {
                    p.paste(&text);
                }
            }
            RemoteCommand::Approval { index, decision } => {
                self.answer_approval(index, &decision);
            }
            RemoteCommand::Spawn { cwd, command, split } => {
                let target_cwd = cwd.filter(|c| c.is_dir()).or_else(|| self.focused_cwd());
                if split && command.is_none() {
                    self.split(Dir::Row);
                } else {
                    self.new_tab_in(target_cwd, command.as_deref(), None);
                }
            }
            RemoteCommand::Focus { pane } => {
                self.focus_pane(pane);
            }
        }
    }

    fn build_remote_state(&self) -> String {
        let focused = self.focused_id();
        let mut panes_json = Vec::new();
        for (ti, tab) in self.tabs.iter().enumerate() {
            for id in leaves(&tab.root) {
                let Some(p) = self.panes.get(&id) else { continue };
                let proc = self.procs.get(&id);
                let h = p.hook.as_ref();
                let claude = proc.and_then(|x| x.claude.as_ref());
                let cwd = proc.and_then(|x| x.cwd.as_ref()).map(|c| short_path(c));
                let branch = self.git.branch(id);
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
                    "title": self.display_name(id),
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

        let approvals_json: Vec<_> = self
            .approvals
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let has_sugg = a.suggestions.as_array().is_some_and(|s| !s.is_empty());
                let summary = if self.cfg.secrets.mask { crate::secrets_guard::redact(&a.summary) } else { a.summary.clone() };
                json!({
                    "index": i,
                    "pane": a.pane,
                    "pane_name": self.display_name(a.pane),
                    "tool": a.tool,
                    "summary": summary,
                    "has_suggestions": has_sugg,
                })
            })
            .collect();

        let launchers_json: Vec<_> = self.cfg.launchers.iter().map(|l| json!({"name": l.name, "command": l.command})).collect();

        let (ro, spawn) = match &self.remote.server {
            Some(s) => (s.read_only(), s.allow_spawn()),
            None => (self.remote.read_only, self.remote.allow_spawn),
        };
        json!({
            "type": "state",
            "read_only": ro,
            "allow_spawn": spawn,
            "voice_locale": self.voice_locale(),
            "voice_auto_send": self.voice_auto_send(),
            "panes": panes_json,
            "approvals": approvals_json,
            "launchers": launchers_json,
        })
        .to_string()
    }

    /// Modal de configuración y código QR para emparejar el celular.
    pub(super) fn remote_modal(&mut self, ui: &mut egui::Ui) {
        if !self.remote.modal_open {
            return;
        }
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.remote.modal_open = false;
            return;
        }
        let mut open = self.remote.modal_open;
        let mut do_start = false;
        let mut do_stop = false;
        let mut do_rotate = false;
        let mut copy_url: Option<String> = None;

        egui::Window::new(t("remote.modal_title"))
            .id(Id::unique("remote_modal"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .max_width(420.0)
            .show(&ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let active = self.remote.server.is_some();

                // Selector de red (solo editable cuando está apagado; al cambiar se reinicia).
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t("remote.bind_label")).size(ui_kit::TEXT_LEAD).color(self.ui.muted));
                    ui.add_enabled_ui(!active, |ui| {
                        if let Some(ip) = &self.remote.net.tailscale {
                            ui.selectable_value(
                                &mut self.remote.bind_mode,
                                BindMode::Tailscale,
                                tf("remote.bind_tailscale", &[("ip", ip)]),
                            );
                        }
                        if let Some(ip) = &self.remote.net.lan {
                            ui.selectable_value(&mut self.remote.bind_mode, BindMode::Lan, tf("remote.bind_lan", &[("ip", ip)]));
                        }
                        ui.selectable_value(&mut self.remote.bind_mode, BindMode::Local, t("remote.bind_local"));
                    });
                });

                // Nota de seguridad según la red elegida.
                match self.remote.bind_mode {
                    BindMode::Tailscale => {
                        ui.label(RichText::new(t("remote.tailscale_ok")).size(ui_kit::TEXT_SMALL).color(self.ui.accent));
                    }
                    BindMode::Lan => {
                        ui.label(RichText::new(t("remote.lan_warn")).size(ui_kit::TEXT_SMALL).color(self.kit().warn));
                    }
                    BindMode::Local => {}
                }

                // Opciones de permisos (aplican en vivo si ya está prendido).
                if ui.checkbox(&mut self.remote.read_only, t("remote.read_only")).changed()
                    && let Some(srv) = &self.remote.server
                {
                    srv.set_read_only(self.remote.read_only);
                    self.remote.last_state_push = Instant::now() - Duration::from_secs(10);
                }
                if ui.checkbox(&mut self.remote.allow_spawn, t("remote.allow_spawn")).changed()
                    && let Some(srv) = &self.remote.server
                {
                    srv.set_allow_spawn(self.remote.allow_spawn);
                    self.remote.last_state_push = Instant::now() - Duration::from_secs(10);
                }

                if let Some(err) = &self.remote.error {
                    ui.label(RichText::new(err).size(ui_kit::TEXT_BODY).color(self.kit().danger));
                }

                ui.separator();

                if let Some(srv) = &self.remote.server {
                    let (_, display_host) = self.remote_bind_and_display();
                    let url = srv.pairing_url(&display_host);
                    let clients = srv.client_count();

                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("● {}", t("remote.on"))).size(ui_kit::TEXT_LEAD).color(self.ui.accent));
                        ui.label(
                            RichText::new(tf("remote.clients", &[("n", &clients.to_string())]))
                                .size(ui_kit::TEXT_BODY)
                                .color(self.ui.muted),
                        );
                    });

                    ui.label(RichText::new(t("remote.scan_qr")).size(ui_kit::TEXT_BODY).color(self.ui.muted));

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
                            if ui.button(RichText::new(t("remote.stop")).color(self.kit().danger)).clicked() {
                                do_stop = true;
                            }
                        });
                    });
                } else {
                    ui.label(RichText::new(t("remote.off_desc")).size(ui_kit::TEXT_LEAD).color(self.ui.muted));
                    ui.add_space(4.0);
                    if ui
                        .add(
                            egui::Button::new(RichText::new(t("remote.start")).color(self.kit().on_accent))
                                .fill(self.ui.accent)
                                .min_size(vec2(140.0, 32.0)),
                        )
                        .clicked()
                    {
                        do_start = true;
                    }
                }
            });

        self.remote.modal_open = open;

        if do_start {
            let (bind, _) = self.remote_bind_and_display();
            self.remote_start_with(&bind, self.cfg.remote.port);
        }
        if do_stop {
            self.remote_shutdown();
        }
        if do_rotate && let Some(srv) = &self.remote.server {
            srv.rotate_token();
            self.toast(t("remote.rotated"));
        }
        if let Some(url) = copy_url {
            ui.ctx().copy_text(url);
            self.toast(t("remote.copied"));
        }
    }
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
