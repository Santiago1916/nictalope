//! Panel dividido del navegador headless por CDP: muestra en vivo lo que navega Playwright MCP
//! (sin abrir ventanas externas) o abre `localhost:PUERTO`, `playwright test --ui` y `show-report`
//! dentro de la misma ventana de nictalope.

use std::collections::{HashMap, HashSet};

use super::*;
use crate::browser::{self, Cmd, Dock, MouseBtn, MouseKind, PortProbe, Session, Source, cdp_modifiers, egui_key_to_cdp};

const CANVAS_ID: &str = "browser-canvas";

#[derive(Default)]
pub(super) struct BrowserSide {
    probe: Option<PortProbe>,
    pub(super) cdp_ports: HashMap<PaneId, u16>,
    dismissed_ports: HashSet<u16>,
    session: Option<Session>,
    dock: Option<Dock>,
    url_input: String,
    last_synced_url: String,
    focus_url_once: bool,
    /// Evita que la URL anterior pise lo recién escrito mientras el navegador está cargando.
    nav_lock_until: Option<Instant>,
    tex: Option<(u64, egui::TextureHandle)>,
    /// Esperando a que un panel (p. ej. `playwright test --ui` o `show-report`) levante su puerto HTTP.
    watch_pane: Option<(PaneId, HashSet<u16>, Instant)>,
    last_sent_viewport: (u32, u32),
}

impl App {
    pub(super) fn browser_open(&self) -> bool {
        self.cfg.browser.enabled && self.browser.session.is_some()
    }

    pub(super) fn browser_dock(&self) -> Dock {
        self.browser.dock.unwrap_or_else(|| Dock::from_cfg(&self.cfg.browser.dock))
    }

    pub(super) fn browser_right_open(&self) -> bool {
        self.browser_open() && self.browser_dock() == Dock::Right
    }

    pub(super) fn browser_shutdown(&mut self) {
        self.browser.session = None;
        self.browser.probe = None;
        self.browser.tex = None;
    }

    pub(super) fn toggle_browser(&mut self) {
        if !self.cfg.browser.enabled {
            self.toast(t("browser.disabled"));
            return;
        }
        if self.browser.session.is_some() {
            // Si comparte el panel derecho con otro inspector y no estaba activo, pasa al navegador.
            if self.browser_dock() == Dock::Right
                && self.other_right_inspector_open(InspectorTab::Browser)
                && self.inspector_tab != InspectorTab::Browser
            {
                self.inspector_tab = InspectorTab::Browser;
                return;
            }
            self.close_browser();
        } else {
            self.open_browser_default();
        }
    }

    pub(super) fn close_browser(&mut self) {
        if let Some(sess) = self.browser.session.take()
            && let Ok(s) = sess.shared.lock()
            && !s.status.managed
            && let Some(port) = s.status.port
        {
            self.browser.dismissed_ports.insert(port);
        }
        self.browser.tex = None;
        self.browser.watch_pane = None;
        self.browser.nav_lock_until = None;
        self.ctx.memory_mut(|m| m.request_focus(Id::unique(TERM_ID)));
    }

    /// Abre el panel de navegador: si el panel activo tiene sesión CDP de Playwright se engancha a
    /// ella; si tiene un servidor local (`:3000`, etc.) abre ese puerto; si no, abre `about:blank`.
    pub(super) fn open_browser_default(&mut self) {
        self.inspector_tab = InspectorTab::Browser;
        let focused = self.focused_id();
        if let Some(id) = focused
            && let Some(&cdp_port) = self.browser.cdp_ports.get(&id)
        {
            self.attach_browser_cdp(id, cdp_port);
            return;
        }
        if let Some((&id, &cdp_port)) = self.browser.cdp_ports.iter().next() {
            self.attach_browser_cdp(id, cdp_port);
            return;
        }
        let initial = focused
            .and_then(|id| self.git.watcher_ports(id))
            .and_then(|ports| ports.into_iter().find(|p| !self.browser.cdp_ports.values().any(|cp| cp == p)))
            .map(|p| format!("http://127.0.0.1:{p}"))
            .unwrap_or_else(|| "about:blank".into());
        self.open_browser_url(&initial);
    }

    pub(super) fn attach_browser_cdp(&mut self, _pane: PaneId, port: u16) {
        if !self.cfg.browser.enabled {
            return;
        }
        self.inspector_tab = InspectorTab::Browser;
        self.browser.dismissed_ports.remove(&port);
        if let Some(sess) = &self.browser.session
            && let Ok(s) = sess.shared.lock()
            && s.status.port == Some(port)
        {
            return;
        }
        self.browser.tex = None;
        self.browser.last_sent_viewport = (0, 0);
        self.browser.session = Some(Session::spawn(Source::Attach(port), self.ctx.clone()));
    }

    pub(super) fn open_browser_url(&mut self, url: &str) {
        if !self.cfg.browser.enabled {
            platform::open(&browser::normalize_url(url));
            return;
        }
        self.inspector_tab = InspectorTab::Browser;
        let norm = browser::normalize_url(url);
        if norm != "about:blank" {
            self.browser.url_input = norm.clone();
            self.browser.nav_lock_until = Some(Instant::now() + Duration::from_millis(1600));
        } else if self.browser.session.is_none() {
            self.browser.url_input.clear();
            self.browser.focus_url_once = true;
        }
        self.browser.last_synced_url.clear();
        if let Some(sess) = &self.browser.session {
            sess.send(Cmd::Navigate(norm));
            return;
        }
        self.browser.tex = None;
        self.browser.last_sent_viewport = (0, 0);
        self.browser.session = Some(Session::spawn(Source::Managed { initial_url: norm }, self.ctx.clone()));
    }

    /// Vigila un panel recién abierto (p. ej. `playwright test --ui` o `show-report`) y, en cuanto
    /// levante un puerto HTTP local, lo abre dentro del visor integrado.
    pub(super) fn watch_pane_for_browser(&mut self, pane: PaneId) {
        if !self.cfg.browser.enabled {
            return;
        }
        self.inspector_tab = InspectorTab::Browser;
        let baseline: HashSet<u16> = self.git.watcher_ports(pane).unwrap_or_default().into_iter().collect();
        self.browser.watch_pane = Some((pane, baseline, Instant::now()));
        if self.browser.session.is_none() {
            self.open_browser_url("about:blank");
        }
    }

    pub(super) fn browser_tick(&mut self) {
        if !self.cfg.browser.enabled {
            if self.browser.session.is_some() || self.browser.probe.is_some() {
                self.browser_shutdown();
            }
            return;
        }
        // Pasa los puertos detectados por `git_info` a la sonda CDP en segundo plano.
        let mut pane_ports: Vec<(PaneId, Vec<u16>)> = Vec::new();
        for tab in &self.tabs {
            for id in leaves(&tab.root) {
                if let Some(ports) = self.git.watcher_ports(id)
                    && !ports.is_empty()
                {
                    pane_ports.push((id, ports));
                }
            }
        }
        if !pane_ports.is_empty() || self.browser.probe.is_some() {
            let probe = self.browser.probe.get_or_insert_with(|| PortProbe::spawn(self.ctx.clone()));
            probe.update(pane_ports);
            self.browser.cdp_ports = probe.cdp_ports();
        }
        let live_cdp: HashSet<u16> = self.browser.cdp_ports.values().copied().collect();
        self.browser.dismissed_ports.retain(|p| live_cdp.contains(p));

        // Si estábamos esperando un servidor HTTP de una acción de plugin (p. ej. Playwright UI / reporte),
        // navega apenas escuche el puerto nuevo; si el comando ya terminó sin levantar puerto, avisa.
        if let Some((pane, baseline, since)) = &self.browser.watch_pane {
            let cmd_finished = since.elapsed() > Duration::from_millis(2500)
                && self.procs.get(pane).is_some_and(|pr| pr.pids.len() <= 1 && pr.foreground.is_none());
            if !self.panes.contains_key(pane) || since.elapsed() > Duration::from_secs(45) || cmd_finished {
                self.browser.watch_pane = None;
                if cmd_finished {
                    self.toast(t("browser.server_exited"));
                }
            } else if let Some(ports) = self.git.watcher_ports(*pane)
                && let Some(http_port) = ports.into_iter().find(|p| !baseline.contains(p) && !live_cdp.contains(p))
            {
                self.browser.watch_pane = None;
                self.open_browser_url(&format!("http://127.0.0.1:{http_port}"));
            }
        }

        // Si la sesión estaba enganchada al CDP de un agente y ese puerto ya cerró, cierra el visor.
        if let Some(sess) = &self.browser.session {
            let dead_attached = sess
                .shared
                .lock()
                .ok()
                .is_some_and(|s| !s.status.managed && s.status.port.is_some_and(|p| !live_cdp.contains(&p)));
            if dead_attached {
                self.browser.session = None;
                self.browser.tex = None;
            }
        }

        // Auto-abrir cuando un agente levanta un navegador headless por CDP (Playwright MCP).
        if self.cfg.browser.auto_open && self.browser.session.is_none() {
            let focused = self.focused_id();
            let pick = focused
                .and_then(|id| self.browser.cdp_ports.get(&id).map(|&p| (id, p)))
                .filter(|(_, p)| !self.browser.dismissed_ports.contains(p))
                .or_else(|| {
                    self.browser
                        .cdp_ports
                        .iter()
                        .find(|(_, p)| !self.browser.dismissed_ports.contains(p))
                        .map(|(&id, &p)| (id, p))
                });
            if let Some((pane, port)) = pick {
                self.attach_browser_cdp(pane, port);
            }
        }
    }

    /// ¿Hay algún otro panel derecho abierto aparte de `me`?
    pub(super) fn other_right_inspector_open(&self, me: InspectorTab) -> bool {
        let right_browser = self.browser_right_open();
        let notes_on = self.notes_visible();
        match me {
            InspectorTab::Browser => notes_on,
            InspectorTab::Notes => right_browser,
        }
    }

    /// Dibuja los paneles laterales/inferiores compartiendo espacio para no aplastar nunca la terminal.
    pub(super) fn side_panels(&mut self, ui: &mut egui::Ui) {
        let notes_on = self.notes_visible();
        let browser_on = self.browser_open();
        let sys_on = self.sysmetrics_visible();
        let dock = self.browser_dock();

        // Métricas abre por defecto a la derecha (mismo ancho inicial que Notas: 400 px).
        // Al dibujarse antes que `side-inspector`, Notas/Navegador quedan justo a su izquierda
        // ([Terminal] | [Notas/Navegador] | [Métricas]), y el usuario puede moverlo con ⇄.
        if sys_on {
            let max_w = (ui.available_width() - 360.0).max(260.0);
            let default_w = self.cfg.system_metrics.width.clamp(260.0, max_w);
            let panel = if self.sysmetrics.dock_left {
                egui::Panel::left("sysmetrics-panel-left")
            } else {
                egui::Panel::right("sysmetrics-panel-right")
            };
            panel
                .resizable(true)
                .default_size(default_w)
                .size_range(260.0..=max_w)
                .show_separator_line(true)
                .frame(egui::Frame::new().fill(self.ui.chrome).inner_margin(Margin::same(0)))
                .show(ui, |ui| self.sysmetrics_body(ui));
        }

        // Si el navegador va abajo, tiene su propio panel inferior con alto acotado.
        if browser_on && dock == Dock::Bottom {
            let max_h = (ui.available_height() - 180.0).max(160.0);
            let default_h = (self.cfg.browser.size * 0.65).clamp(180.0, max_h);
            egui::Panel::bottom("browser-panel-bottom")
                .resizable(true)
                .default_size(default_h)
                .size_range(160.0..=max_h)
                .show_separator_line(true)
                .frame(egui::Frame::new().fill(self.ui.chrome).inner_margin(Margin::same(0)))
                .show(ui, |ui| self.browser_body(ui, Dock::Bottom));
        }

        let right_browser = browser_on && dock == Dock::Right;
        let open_count = usize::from(right_browser) + usize::from(notes_on);
        if open_count == 0 {
            return;
        }
        let active = match self.inspector_tab {
            InspectorTab::Browser if right_browser => InspectorTab::Browser,
            InspectorTab::Notes if notes_on => InspectorTab::Notes,
            _ if right_browser => InspectorTab::Browser,
            _ => InspectorTab::Notes,
        };
        self.inspector_tab = active;

        // El panel derecho nunca puede comerse el área del terminal (deja siempre >= 360 px al terminal).
        let max_w = (ui.available_width() - 360.0).max(260.0);
        let pref = match active {
            InspectorTab::Browser => self.cfg.browser.size,
            InspectorTab::Notes => self.cfg.notes.width,
        };
        let default_w = pref.clamp(260.0, max_w);
        egui::Panel::right("side-inspector")
            .resizable(true)
            .default_size(default_w)
            .size_range(260.0..=max_w)
            .show_separator_line(true)
            .frame(egui::Frame::new().fill(self.ui.chrome).inner_margin(Margin::same(0)))
            .show(ui, |ui| {
                // Si ambos están abiertos a la derecha, muestra pestañas arriba para alternar sin aplastar la terminal.
                if open_count > 1 {
                    let (text_col, muted, surface) = (self.ui.text, self.ui.muted, self.ui.surface);
                    egui::Frame::new().fill(self.ui.chrome).inner_margin(Margin::symmetric(8, 4)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let tab_btn = |ui: &mut egui::Ui, label: String, selected: bool| {
                                let btn = egui::Button::new(RichText::new(label).size(ui_kit::TEXT_BODY).color(if selected {
                                    text_col
                                } else {
                                    muted
                                }))
                                .fill(if selected { surface } else { Color32::TRANSPARENT });
                                ui.add(btn).clicked()
                            };
                            if right_browser && tab_btn(ui, format!("🌐 {}", t("browser.tab")), active == InspectorTab::Browser)
                            {
                                self.inspector_tab = InspectorTab::Browser;
                            }
                            if notes_on && tab_btn(ui, format!("✎ {}", t("notes.title")), active == InspectorTab::Notes) {
                                self.inspector_tab = InspectorTab::Notes;
                            }
                        });
                    });
                    ui.separator();
                }
                match self.inspector_tab {
                    InspectorTab::Browser if right_browser => self.browser_body(ui, Dock::Right),
                    InspectorTab::Notes if notes_on => self.notes_body(ui),
                    _ => {}
                }
            });
    }

    fn browser_body(&mut self, ui: &mut egui::Ui, dock: Dock) {
        let Some(sess) = self.browser.session.as_ref() else { return };
        let status = sess.shared.lock().ok().map(|s| s.status.clone()).unwrap_or_default();
        if let Ok(s) = sess.shared.lock()
            && let Some(f) = &s.frame
            && self.browser.tex.as_ref().is_none_or(|(seq, _)| *seq != f.seq)
        {
            let img = egui::ColorImage::from_rgba_unmultiplied([f.w, f.h], &f.rgba);
            let handle = match self.browser.tex.take() {
                Some((_, mut h)) => {
                    h.set(img, egui::TextureOptions::LINEAR);
                    h
                }
                None => ui.ctx().load_texture("cdp-browser-frame", img, egui::TextureOptions::LINEAR),
            };
            self.browser.tex = Some((f.seq, handle));
        }

        let url_id = Id::unique("browser-url-bar");
        let editing_url = ui.memory(|m| m.has_focus(url_id));
        let nav_locked = self.browser.nav_lock_until.is_some_and(|until| Instant::now() < until);
        if !editing_url
            && !nav_locked
            && !status.current_url.is_empty()
            && status.current_url != "about:blank"
            && status.current_url != self.browser.last_synced_url
        {
            self.browser.last_synced_url = status.current_url.clone();
            self.browser.url_input = status.current_url.clone();
        }

        let mut close = false;
        let mut toggle_dock = false;
        let mut nav_to: Option<String> = None;
        let mut cmd: Option<Cmd> = None;
        let mut open_ext = false;
        let (text_col, muted, accent, surface) = (self.ui.text, self.ui.muted, self.ui.accent, self.ui.surface);

        // Barra superior: Atrás, Adelante, Recargar, URL + Ir, acoplar Abajo/Derecha, Abrir afuera y Cerrar.
        egui::Frame::new().fill(self.ui.chrome).inner_margin(Margin::symmetric(8, 6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button(RichText::new("‹").size(13.0)).on_hover_text(t("browser.back")).clicked() {
                    cmd = Some(Cmd::Back);
                }
                if ui.button(RichText::new("›").size(13.0)).on_hover_text(t("browser.forward")).clicked() {
                    cmd = Some(Cmd::Forward);
                }
                if ui.button(RichText::new("↻").size(ui_kit::TEXT_BODY)).on_hover_text(t("browser.reload")).clicked() {
                    cmd = Some(Cmd::Reload);
                }

                let right_reserve = 148.0;
                let url_w = (ui.available_width() - right_reserve).max(72.0);
                let edit = egui::TextEdit::singleline(&mut self.browser.url_input)
                    .id(url_id)
                    .desired_width(url_w)
                    .font(FontId::monospace(ui_kit::TEXT_SMALL))
                    .hint_text("localhost:3000 o https://…");
                let resp = ui.add(edit);
                if self.browser.focus_url_once {
                    resp.request_focus();
                    self.browser.focus_url_once = false;
                }
                let enter = ui.input(|i| i.key_pressed(Key::Enter));
                if (resp.lost_focus() && enter) || (resp.has_focus() && enter) {
                    nav_to = Some(self.browser.url_input.clone());
                }
                if ui.button(RichText::new(t("browser.go")).size(ui_kit::TEXT_SMALL)).clicked() {
                    nav_to = Some(self.browser.url_input.clone());
                }

                let dock_label = match dock {
                    Dock::Right => "↓",
                    Dock::Bottom => "→",
                };
                if ui.button(RichText::new(dock_label).size(ui_kit::TEXT_BODY)).on_hover_text(t("browser.dock_toggle")).clicked()
                {
                    toggle_dock = true;
                }
                if ui
                    .button(RichText::new(t("browser.ext_short")).size(ui_kit::TEXT_SMALL))
                    .on_hover_text(t("browser.open_external"))
                    .clicked()
                {
                    open_ext = true;
                }
                if ui.button(RichText::new("×").size(13.0).color(muted)).on_hover_text(t("review.close")).clicked() {
                    close = true;
                }
            });

            // Barra de pestañas del navegador remoto cuando hay más de una página abierta.
            if status.tabs.len() > 1 {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for tab in &status.tabs {
                        let is_active = status.active_tab.as_deref() == Some(tab.id.as_str());
                        let label = if tab.title.trim().is_empty() { &tab.url } else { &tab.title };
                        let short = truncate(label, 22);
                        let fill = if is_active { surface } else { Color32::TRANSPARENT };
                        let col = if is_active { text_col } else { muted };
                        let btn = egui::Button::new(RichText::new(short).size(ui_kit::TEXT_SMALL).color(col)).fill(fill);
                        if ui.add(btn).on_hover_text(&tab.url).clicked() {
                            cmd = Some(Cmd::SelectTab(tab.id.clone()));
                        }
                        if status.tabs.len() > 1
                            && ui
                                .add(egui::Button::new(RichText::new("×").size(ui_kit::TEXT_TINY).color(muted)).frame(false))
                                .clicked()
                        {
                            cmd = Some(Cmd::CloseTab(tab.id.clone()));
                        }
                    }
                    if ui.add(egui::Button::new(RichText::new("+").size(ui_kit::TEXT_BODY).color(muted)).frame(false)).clicked() {
                        cmd = Some(Cmd::NewTab("about:blank".into()));
                    }
                });
            }
        });

        ui.separator();

        // Lienzo interactivo de la página (se redimensiona exactamente al tamaño disponible del panel).
        let avail = ui.available_rect_before_wrap();
        ui.painter().rect_filled(avail, 0.0, self.theme.bg);

        if let Some(sess) = self.browser.session.as_ref() {
            let target_vp = (avail.width().round().max(320.0) as u32, avail.height().round().max(240.0) as u32);
            if target_vp.0.abs_diff(self.browser.last_sent_viewport.0) > 16
                || target_vp.1.abs_diff(self.browser.last_sent_viewport.1) > 16
            {
                self.browser.last_sent_viewport = target_vp;
                sess.send(Cmd::Viewport(target_vp.0, target_vp.1));
            }
        }

        let canvas_id = Id::unique(CANVAS_ID);
        let resp = ui.interact(avail, canvas_id, Sense::click_and_drag());
        let has_canvas_focus = ui.memory(|m| m.has_focus(canvas_id));

        if let Some((_, tex_handle)) = &self.browser.tex {
            let (css_w, css_h) = self
                .browser
                .session
                .as_ref()
                .and_then(|s| s.shared.lock().ok().and_then(|g| g.frame.as_ref().map(|f| (f.css_w, f.css_h))))
                .unwrap_or((avail.width().max(320.0), avail.height().max(240.0)));
            let tex_size = tex_handle.size_vec2();
            let scale = (avail.width() / tex_size.x.max(1.0)).min(avail.height() / tex_size.y.max(1.0));
            let draw_size = tex_size * scale;
            let img_rect = Rect::from_center_size(avail.center(), draw_size);
            let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            ui.painter().image(tex_handle.id(), img_rect, uv, Color32::WHITE);
            if has_canvas_focus {
                ui.painter().rect_stroke(
                    avail.shrink(1.0),
                    0.0,
                    Stroke::new(1.0, accent.gamma_multiply(0.55)),
                    egui::StrokeKind::Inside,
                );
            }

            if let Some(sess) = self.browser.session.as_ref() {
                let to_cdp = |pos: egui::Pos2| -> (f32, f32) {
                    let rx = ((pos.x - img_rect.left()) / img_rect.width().max(1.0)).clamp(0.0, 1.0);
                    let ry = ((pos.y - img_rect.top()) / img_rect.height().max(1.0)).clamp(0.0, 1.0);
                    (rx * css_w, ry * css_h)
                };
                let mods = ui.input(|i| cdp_modifiers(i.modifiers));
                if resp.clicked() || resp.drag_started() {
                    ui.memory_mut(|m| m.request_focus(canvas_id));
                }
                for ev in ui.input(|i| i.events.clone()) {
                    match ev {
                        egui::Event::PointerMoved(pos) if img_rect.contains(pos) => {
                            let (x, y) = to_cdp(pos);
                            let held = ui.input(|i| {
                                if i.pointer.primary_down() {
                                    MouseBtn::Left
                                } else if i.pointer.secondary_down() {
                                    MouseBtn::Right
                                } else {
                                    MouseBtn::None
                                }
                            });
                            sess.send(Cmd::Mouse { kind: MouseKind::Moved, x, y, button: held, clicks: 0, modifiers: mods });
                        }
                        egui::Event::PointerButton { pos, button, pressed, .. } if img_rect.contains(pos) => {
                            ui.memory_mut(|m| m.request_focus(canvas_id));
                            let (x, y) = to_cdp(pos);
                            let btn = match button {
                                egui::PointerButton::Primary => MouseBtn::Left,
                                egui::PointerButton::Middle => MouseBtn::Middle,
                                egui::PointerButton::Secondary => MouseBtn::Right,
                                _ => continue,
                            };
                            let clicks = if resp.double_clicked() { 2 } else { 1 };
                            sess.send(Cmd::Mouse {
                                kind: if pressed { MouseKind::Pressed } else { MouseKind::Released },
                                x,
                                y,
                                button: btn,
                                clicks,
                                modifiers: mods,
                            });
                        }
                        _ => {}
                    }
                }
                if resp.hovered() {
                    let scroll = ui.input(|i| i.smooth_scroll_delta);
                    if scroll != Vec2::ZERO
                        && let Some(pos) = ui.ctx().pointer_hover_pos()
                    {
                        let (x, y) = to_cdp(pos);
                        sess.send(Cmd::Mouse {
                            kind: MouseKind::Wheel { dx: -scroll.x, dy: -scroll.y },
                            x,
                            y,
                            button: MouseBtn::None,
                            clicks: 0,
                            modifiers: mods,
                        });
                    }
                }
                if has_canvas_focus && !editing_url {
                    for ev in ui.input(|i| i.events.clone()) {
                        match ev {
                            egui::Event::Text(txt) if !txt.is_empty() => {
                                sess.send(Cmd::InsertText(txt));
                            }
                            egui::Event::Paste(txt) if !txt.is_empty() => {
                                sess.send(Cmd::InsertText(txt));
                            }
                            egui::Event::Key { key, pressed: true, modifiers, .. } => {
                                if modifiers.mac_cmd || modifiers.ctrl {
                                    continue;
                                }
                                if let Some((k, code, vk)) = egui_key_to_cdp(key) {
                                    sess.send(Cmd::Key {
                                        key: k.into(),
                                        code: code.into(),
                                        vk,
                                        text: if key == Key::Enter { Some("\r".into()) } else { None },
                                        modifiers: cdp_modifiers(modifiers),
                                    });
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        } else {
            let msg = if let Some(err) = &status.error {
                match err.as_str() {
                    "browser.err_no_chrome" => t("browser.err_no_chrome").to_string(),
                    "browser.err_timeout" => t("browser.err_timeout").to_string(),
                    other => other.to_string(),
                }
            } else if self.browser.watch_pane.is_some() {
                t("browser.waiting_server").to_string()
            } else {
                t("browser.connecting").to_string()
            };
            ui.painter().text(avail.center(), Align2::CENTER_CENTER, msg, FontId::proportional(ui_kit::TEXT_LEAD), muted);
        }

        if let Some(sess) = self.browser.session.as_ref() {
            if let Some(raw_url) = nav_to {
                let norm = browser::normalize_url(&raw_url);
                self.browser.url_input = norm.clone();
                self.browser.last_synced_url = norm.clone();
                self.browser.nav_lock_until = Some(Instant::now() + Duration::from_millis(1600));
                sess.send(Cmd::Navigate(norm));
                ui.memory_mut(|m| m.request_focus(canvas_id));
            }
            if let Some(c) = cmd {
                sess.send(c);
            }
        }
        if open_ext && !self.browser.url_input.trim().is_empty() {
            platform::open(&browser::normalize_url(&self.browser.url_input));
        }
        if toggle_dock {
            self.browser.dock = Some(dock.toggle());
        }
        if close {
            self.close_browser();
        }
    }
}
