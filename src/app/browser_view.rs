//! Panel dividido del navegador headless por CDP: muestra en vivo lo que navega Playwright MCP
//! (sin abrir ventanas externas) o abre `localhost:PUERTO`, `playwright test --ui` y `show-report`
//! dentro de la misma ventana de nictalope.

use std::collections::{HashMap, HashSet};

use egui::emath::GuiRounding;

use super::*;
use crate::browser::{
    self, ClickCounter, Cmd, Dock, JsDialog, KeyEvent, KeyOp, MouseBtn, MouseKind, PortProbe, Session, Source, cdp_modifiers,
};
use crate::dock::Panel;

const CANVAS_ID: &str = "browser-canvas";
const DIALOG_INPUT_ID: &str = "browser-dialog-input";
/// Al redimensionar el panel, la página cambia de tamaño como mucho cada tanto (cada cambio reinicia
/// el screencast); el tamaño final siempre llega, para que el cuadro quede a escala 1 y nítido.
const VIEWPORT_EVERY: Duration = Duration::from_millis(120);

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
    viewport_sent_at: Option<Instant>,
    /// Doble y triple clic: el mismo `clickCount` al apretar y al soltar.
    clicks: ClickCounter,
    /// Botones apretados sobre la página (bits de [`MouseBtn::bit`]): mientras haya alguno, la página
    /// sigue al ratón aunque salga del lienzo, y lo suelta donde se suelte.
    buttons: u8,
    /// Dónde quedó el ratón en la página, en píxeles CSS.
    last_page_pos: (f32, f32),
    /// Teclas apretadas en la página: se sueltan si el lienzo pierde el foco.
    held: Vec<(egui::Key, KeyEvent)>,
    had_focus: bool,
    /// El diálogo de la página que se muestra y lo que se escribe en un `prompt()`.
    dialog: Option<(JsDialog, String)>,
    /// El último diálogo contestado: no vuelve a salir mientras la página termina de cerrarlo.
    answered_dialog: Option<u64>,
    /// Dónde se dibujó la página y su tamaño en píxeles CSS (para las demos).
    last_page: Option<(Rect, Vec2)>,
}

impl BrowserSide {
    /// Una sesión nueva empieza sin botones, teclas ni diálogos pendientes.
    fn reset_input(&mut self) {
        self.tex = None;
        self.last_sent_viewport = (0, 0);
        self.viewport_sent_at = None;
        self.buttons = 0;
        self.held.clear();
        self.dialog = None;
        self.answered_dialog = None;
        self.last_page = None;
    }
}

impl App {
    pub(super) fn browser_open(&self) -> bool {
        self.cfg.browser.enabled && self.browser.session.is_some()
    }

    pub(super) fn browser_dock(&self) -> Dock {
        self.browser.dock.unwrap_or_else(|| Dock::from_cfg(&self.cfg.browser.dock))
    }

    pub(super) fn browser_shutdown(&mut self) {
        // Its Chromium dies here, not on the session thread: the process ends right after this.
        if let Some(s) = self.browser.session.take() {
            s.shutdown();
        }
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
            if self.browser_dock() == Dock::Right && self.dock_shared(Panel::Browser) && self.inspector_tab != Panel::Browser {
                self.inspector_tab = Panel::Browser;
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
        self.inspector_tab = Panel::Browser;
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
        self.inspector_tab = Panel::Browser;
        self.browser.dismissed_ports.remove(&port);
        if let Some(sess) = &self.browser.session
            && let Ok(s) = sess.shared.lock()
            && s.status.port == Some(port)
        {
            return;
        }
        self.browser.reset_input();
        let scale = self.ctx.pixels_per_point();
        self.browser.session = Some(Session::spawn(Source::Attach(port), scale, self.wake.clone()));
    }

    pub(super) fn open_browser_url(&mut self, url: &str) {
        if !self.cfg.browser.enabled {
            platform::open(&browser::normalize_url(url));
            return;
        }
        self.inspector_tab = Panel::Browser;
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
        self.browser.reset_input();
        let scale = self.ctx.pixels_per_point();
        self.browser.session = Some(Session::spawn(Source::Managed { initial_url: norm }, scale, self.wake.clone()));
    }

    /// Vigila un panel recién abierto (p. ej. `playwright test --ui` o `show-report`) y, en cuanto
    /// levante un puerto HTTP local, lo abre dentro del visor integrado.
    pub(super) fn watch_pane_for_browser(&mut self, pane: PaneId) {
        if !self.cfg.browser.enabled {
            return;
        }
        self.inspector_tab = Panel::Browser;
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
            let probe = self.browser.probe.get_or_insert_with(|| PortProbe::spawn(self.wake.clone()));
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

    pub(super) fn browser_body(&mut self, ui: &mut egui::Ui, dock: Dock) {
        let Some(sess) = self.browser.session.as_ref() else { return };
        let (status, page_dialog, copied) = match sess.shared.lock() {
            Ok(mut s) => (s.status.clone(), s.dialog.clone(), s.copied.take()),
            Err(_) => (browser::StatusSnap::default(), None, None),
        };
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
        // Lo copiado en la página (⌘C, Ctrl+C) va al portapapeles, salvo que parezca un secreto.
        if let Some(text) = copied.filter(|t| !t.is_empty()) {
            self.copy_guarded(text);
        }
        let new_dialog = self.sync_page_dialog(page_dialog);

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

        // Lienzo interactivo de la página: la página se ajusta al tamaño del panel.
        let avail = ui.available_rect_before_wrap();
        ui.painter().rect_filled(avail, 0.0, self.theme.bg);
        self.send_viewport(avail);

        let canvas_id = Id::unique(CANVAS_ID);
        let resp = ui.interact(avail, canvas_id, Sense::click_and_drag());
        let has_focus = ui.memory(|m| m.has_focus(canvas_id));
        if has_focus {
            // Como en el terminal: flechas, Tab y Esc son de la página; egui no mueve ni suelta el foco.
            let filter = EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
            ui.memory_mut(|m| m.set_focus_lock_filter(canvas_id, filter));
        }
        if self.browser.had_focus && !has_focus {
            self.release_held_keys();
        }
        self.browser.had_focus = has_focus;
        let events = ui.input(|i| i.events.clone());
        // Los atajos de nictalope siguen siendo de nictalope, salvo los que solo sirven en el
        // terminal (`Action::terminal_only`); lo demás va a la página.
        let key_ops = if has_focus && self.browser.dialog.is_none() {
            browser::translate_keys(&events, IS_MAC, |k, m| self.match_action(k, m).is_some_and(|a| !a.terminal_only()))
        } else {
            Vec::new()
        };

        self.browser.last_page = self.draw_page(ui, avail, has_focus.then_some(accent));
        if let Some((img_rect, css)) = self.browser.last_page {
            if self.page_input(ui, &resp, img_rect, css, &events, key_ops) {
                ui.memory_mut(|m| m.request_focus(canvas_id));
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
        self.page_dialog(ui, avail, has_focus, new_dialog);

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

    /// ¿El teclado es de la página? (el lienzo del visor tiene el foco).
    pub(super) fn browser_canvas_focused(&self) -> bool {
        self.browser.session.is_some() && self.ctx.memory(|m| m.has_focus(Id::unique(CANVAS_ID)))
    }

    /// Dónde cae en la ventana el punto (`x`, `y`) de la página, en píxeles CSS (para las demos).
    pub(super) fn browser_page_pos(&self, x: f32, y: f32) -> Option<egui::Pos2> {
        let (rect, css) = self.browser.last_page?;
        Some(rect.min + egui::vec2(x / css.x.max(1.0) * rect.width(), y / css.y.max(1.0) * rect.height()))
    }

    /// Pide a la página el tamaño del panel. Mientras se arrastra el borde, como mucho cada
    /// [`VIEWPORT_EVERY`]; el tamaño final siempre llega, para que el cuadro quede a escala 1.
    fn send_viewport(&mut self, avail: Rect) {
        let Some(sess) = self.browser.session.as_ref() else { return };
        let target = (avail.width().round().max(1.0) as u32, avail.height().round().max(1.0) as u32);
        if target == self.browser.last_sent_viewport {
            return;
        }
        if self.browser.viewport_sent_at.is_none_or(|at| at.elapsed() >= VIEWPORT_EVERY) {
            self.browser.last_sent_viewport = target;
            self.browser.viewport_sent_at = Some(Instant::now());
            sess.send(Cmd::Viewport(target.0, target.1));
        } else {
            self.ctx.request_repaint_after(VIEWPORT_EVERY);
        }
    }

    /// Dibuja el último cuadro entero y centrado en `avail` (alineado al píxel, para que el texto se
    /// vea nítido). Devuelve dónde quedó y el tamaño de la página en píxeles CSS.
    fn draw_page(&self, ui: &egui::Ui, avail: Rect, focus_ring: Option<Color32>) -> Option<(Rect, Vec2)> {
        let (_, tex) = self.browser.tex.as_ref()?;
        let tex_size = tex.resolution_vec2();
        let fit = (avail.width() / tex_size.x.max(1.0)).min(avail.height() / tex_size.y.max(1.0));
        let draw = tex_size * fit;
        let min = (avail.center() - draw / 2.0).round_to_pixels(ui.ctx().pixels_per_point());
        let rect = Rect::from_min_size(min, draw);
        let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        ui.painter().image(tex.id(), rect, uv, Color32::WHITE);
        if let Some(c) = focus_ring {
            ui.painter().rect_stroke(avail.shrink(1.0), 0.0, Stroke::new(1.0, c.gamma_multiply(0.55)), egui::StrokeKind::Inside);
        }
        let css = self
            .browser
            .session
            .as_ref()
            .and_then(|s| s.shared.lock().ok().and_then(|g| g.frame.as_ref().map(|f| egui::vec2(f.css_w, f.css_h))))
            .unwrap_or(draw);
        Some((rect, css))
    }

    /// Ratón y teclado del cuadro hacia la página. Devuelve si hay que darle el foco al lienzo.
    fn page_input(
        &mut self,
        ui: &egui::Ui,
        resp: &egui::Response,
        img: Rect,
        css: Vec2,
        events: &[egui::Event],
        key_ops: Vec<KeyOp>,
    ) -> bool {
        let BrowserSide { session, clicks, buttons, last_page_pos, held, dialog, .. } = &mut self.browser;
        let Some(sess) = session.as_ref() else { return false };
        let to_page = |pos: egui::Pos2| -> (f32, f32) {
            let rx = ((pos.x - img.left()) / img.width().max(1.0)).clamp(0.0, 1.0);
            let ry = ((pos.y - img.top()) / img.height().max(1.0)).clamp(0.0, 1.0);
            (rx * css.x, ry * css.y)
        };
        // Con un diálogo abierto la página está detenida: no recibe nada hasta que se conteste.
        let blocked = dialog.is_some();
        let over = |pos: egui::Pos2| !blocked && img.contains(pos) && resp.contains_pointer();
        let now = Instant::now();
        let mut focus = false;
        for ev in events {
            match ev {
                // Mientras haya un botón apretado, el ratón sigue siendo de la página aunque salga del lienzo.
                egui::Event::PointerMoved(pos) if *buttons != 0 || over(*pos) => {
                    let (x, y) = to_page(*pos);
                    *last_page_pos = (x, y);
                    let modifiers = ui.input(|i| cdp_modifiers(i.modifiers));
                    let button = held_button(*buttons);
                    sess.send(Cmd::Mouse { kind: MouseKind::Moved, x, y, button, buttons: *buttons, clicks: 0, modifiers });
                }
                egui::Event::PointerButton { pos, button, pressed, modifiers } => {
                    let Some(btn) = mouse_btn(*button) else { continue };
                    let (x, y) = to_page(*pos);
                    let modifiers = cdp_modifiers(*modifiers);
                    if *pressed && over(*pos) {
                        focus = true;
                        let count = clicks.press(now, *pos, btn);
                        *buttons |= btn.bit();
                        *last_page_pos = (x, y);
                        sess.send(Cmd::Mouse {
                            kind: MouseKind::Pressed,
                            x,
                            y,
                            button: btn,
                            buttons: *buttons,
                            clicks: count,
                            modifiers,
                        });
                    } else if !*pressed && *buttons & btn.bit() != 0 {
                        *buttons &= !btn.bit();
                        *last_page_pos = (x, y);
                        let count = clicks.count();
                        sess.send(Cmd::Mouse {
                            kind: MouseKind::Released,
                            x,
                            y,
                            button: btn,
                            buttons: *buttons,
                            clicks: count,
                            modifiers,
                        });
                    }
                }
                _ => {}
            }
        }
        // Soltó el botón fuera de la ventana y egui no lo vio: la página también lo suelta.
        if *buttons != 0 && !ui.input(|i| i.pointer.any_down()) {
            let (x, y) = *last_page_pos;
            for btn in [MouseBtn::Left, MouseBtn::Right, MouseBtn::Middle] {
                if *buttons & btn.bit() != 0 {
                    *buttons &= !btn.bit();
                    let count = clicks.count();
                    sess.send(Cmd::Mouse {
                        kind: MouseKind::Released,
                        x,
                        y,
                        button: btn,
                        buttons: *buttons,
                        clicks: count,
                        modifiers: 0,
                    });
                }
            }
        }
        if !blocked && resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta);
            if scroll != Vec2::ZERO
                && let Some(pos) = ui.ctx().pointer_hover_pos()
                && img.contains(pos)
            {
                let (x, y) = to_page(pos);
                let modifiers = ui.input(|i| cdp_modifiers(i.modifiers));
                let kind = MouseKind::Wheel { dx: -scroll.x, dy: -scroll.y };
                sess.send(Cmd::Mouse { kind, x, y, button: MouseBtn::None, buttons: *buttons, clicks: 0, modifiers });
            }
        }
        for op in key_ops {
            match op {
                KeyOp::Down(key, ev) => {
                    if !held.iter().any(|(k, _)| *k == key) {
                        held.push((key, ev.clone()));
                    }
                    sess.send(Cmd::Key { down: true, ev });
                }
                // Solo se suelta lo que la página vio apretar (no un atajo de nictalope), y con el
                // mismo nombre: la «ñ» se suelta como «ñ», no como la tecla de EE. UU. que ocupa.
                KeyOp::Up(key, mut ev) => {
                    let Some(i) = held.iter().position(|(k, _)| *k == key) else { continue };
                    let (_, down) = held.remove(i);
                    (ev.key, ev.code, ev.vk) = (down.key, down.code, down.vk);
                    sess.send(Cmd::Key { down: false, ev });
                }
                KeyOp::Text(text) => sess.send(Cmd::InsertText(text)),
                KeyOp::CopySelection => sess.send(Cmd::CopySelection),
            }
        }
        focus
    }

    /// Suelta en la página las teclas que quedaron apretadas (el lienzo perdió el foco).
    fn release_held_keys(&mut self) {
        let held = std::mem::take(&mut self.browser.held);
        let Some(sess) = self.browser.session.as_ref() else { return };
        for (_, mut ev) in held {
            ev.text = None;
            ev.commands.clear();
            ev.repeat = false;
            sess.send(Cmd::Key { down: false, ev });
        }
    }

    /// Sigue el diálogo que tiene abierto la página. Devuelve si es uno nuevo.
    fn sync_page_dialog(&mut self, page: Option<JsDialog>) -> bool {
        let b = &mut self.browser;
        match page {
            None => {
                b.dialog = None;
                b.answered_dialog = None;
                false
            }
            // Ya contestado: la página lo está cerrando.
            Some(d) if b.answered_dialog == Some(d.seq) => {
                b.dialog = None;
                false
            }
            Some(d) if b.dialog.as_ref().is_some_and(|(cur, _)| cur.seq == d.seq) => false,
            Some(d) => {
                let input = d.default_prompt.clone();
                b.dialog = Some((d, input));
                true
            }
        }
    }

    /// El `alert`, `confirm`, `prompt` o `beforeunload` de la página, encima del lienzo: la página
    /// queda detenida hasta que se conteste. Con el lienzo enfocado, Enter acepta y Esc cancela.
    fn page_dialog(&mut self, ui: &egui::Ui, avail: Rect, canvas_focused: bool, new_dialog: bool) {
        let kit = self.kit();
        let Some((d, input)) = self.browser.dialog.as_mut() else { return };
        ui.painter().rect_filled(avail, 0.0, Color32::from_black_alpha(96));
        let is_prompt = d.kind == "prompt";
        let asks = d.kind != "alert";
        let title = match d.kind.as_str() {
            "confirm" | "beforeunload" => t("browser.dialog_confirm"),
            "prompt" => t("browser.dialog_prompt"),
            _ => t("browser.dialog_alert"),
        };
        // Chrome ya no muestra el texto de `beforeunload`: va el aviso de siempre.
        let message = if d.kind == "beforeunload" { t("browser.dialog_leave").to_string() } else { d.message.clone() };
        let width = (avail.width() - 32.0).clamp(160.0, 380.0);
        let input_id = Id::unique(DIALOG_INPUT_ID);
        let mut answer: Option<bool> = None;
        egui::Area::new(Id::unique("browser-js-dialog"))
            .order(egui::Order::Middle)
            .pivot(Align2::CENTER_CENTER)
            .fixed_pos(avail.center())
            .constrain_to(avail)
            .show(ui.ctx(), |ui| {
                kit.modal_frame(false).show(ui, |ui| {
                    ui.set_width(width);
                    let name = title.to_string();
                    ui.ctx().accesskit_node_builder(ui.unique_id(), |n| {
                        n.set_role(Role::Dialog);
                        n.set_label(name);
                    });
                    ui.label(kit.heading(title));
                    if !message.is_empty() {
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical().max_height((avail.height() * 0.5).max(60.0)).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(&message).size(ui_kit::TEXT_BODY)).wrap().selectable(true));
                        });
                    }
                    if is_prompt {
                        ui.add_space(6.0);
                        let r = ui.add(egui::TextEdit::singleline(input).id(input_id).desired_width(f32::INFINITY));
                        if new_dialog {
                            r.request_focus();
                        }
                        if r.lost_focus() {
                            if ui.input(|i| i.key_pressed(Key::Enter)) {
                                answer = Some(true);
                            } else if ui.input(|i| i.key_pressed(Key::Escape)) {
                                answer = Some(false);
                            }
                        }
                    }
                    ui.add_space(10.0);
                    if asks {
                        if let Some(a) = kit.modal_actions(ui, t("browser.dialog_ok"), false) {
                            answer = Some(a);
                        }
                    } else if ui.add(kit.button(t("browser.dialog_ok"))).clicked() {
                        answer = Some(true);
                    }
                });
            });
        if canvas_focused && !is_prompt {
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                answer = Some(true);
            } else if ui.input(|i| i.key_pressed(Key::Escape)) {
                answer = Some(!asks);
            }
        }
        let Some(accept) = answer else { return };
        let Some((d, input)) = self.browser.dialog.take() else { return };
        self.browser.answered_dialog = Some(d.seq);
        let prompt = (accept && d.kind == "prompt").then_some(input);
        if let Some(sess) = self.browser.session.as_ref() {
            sess.send(Cmd::Dialog { accept, prompt });
        }
        ui.memory_mut(|m| m.request_focus(Id::unique(CANVAS_ID)));
    }
}

fn mouse_btn(b: egui::PointerButton) -> Option<MouseBtn> {
    match b {
        egui::PointerButton::Primary => Some(MouseBtn::Left),
        egui::PointerButton::Middle => Some(MouseBtn::Middle),
        egui::PointerButton::Secondary => Some(MouseBtn::Right),
        _ => None,
    }
}

/// El botón que se informa al mover con botones apretados.
fn held_button(buttons: u8) -> MouseBtn {
    [MouseBtn::Left, MouseBtn::Right, MouseBtn::Middle].into_iter().find(|b| buttons & b.bit() != 0).unwrap_or(MouseBtn::None)
}
