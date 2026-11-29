//! La terminal rápida: una ventana propia sin bordes, siempre encima, que baja desde el borde
//! superior con el atajo global (ver `quick.rs`). Su panel no está en ninguna pestaña: vive
//! mientras la app corre y se reusa cada vez que aparece.

use super::*;
use crate::quick::{self, HotkeyError, Toggle};

pub(super) struct Quick {
    pub hotkey: quick::Hotkey,
    /// El panel de la terminal rápida (se crea la primera vez que aparece).
    pub pane: Option<PaneId>,
    pub visible: bool,
    /// Su ventana ya existe (se dibujó en el cuadro anterior).
    open: bool,
    /// Cuándo apareció (para pedir el foco unas veces mientras macOS crea la ventana).
    shown_at: Option<Instant>,
    focus_asked: u8,
    /// Veces que se corrigió su posición desde que apareció.
    moved: u8,
    /// Tuvo el foco desde que apareció (recién ahí cuenta perderlo para esconderse sola).
    had_focus: bool,
    focused: bool,
    /// App que tenía el foco antes de aparecer (macOS: se lo devuelve al esconderse).
    prev_app: Option<i32>,
    /// Lugar y tamaño calculados al aparecer.
    frame: (egui::Pos2, Vec2),
    /// Lo que espera confirmación en esta ventana (varias líneas o un secreto): mientras se dibuja, se
    /// intercambia con la fila de la guardia de secretos para que el cuadro salga aquí y no en la principal.
    held: std::collections::VecDeque<secrets_view::Held>,
    /// Ya se avisó por qué el atajo no quedó activo (para no repetirlo en cada recarga).
    warned: Option<String>,
    demo_done: bool,
}

impl Quick {
    pub fn new(ctx: &egui::Context) -> Self {
        Self {
            hotkey: quick::Hotkey::new(ctx),
            pane: None,
            visible: false,
            open: false,
            shown_at: None,
            focus_asked: 0,
            moved: 0,
            had_focus: false,
            focused: false,
            prev_app: None,
            frame: (egui::Pos2::ZERO, vec2(1000.0, 400.0)),
            held: Default::default(),
            warned: None,
            demo_done: false,
        }
    }
}

fn viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("nictalope-quick-terminal")
}

impl App {
    /// Registra el atajo según la config (al arrancar y en cada recarga).
    pub(super) fn quick_apply_config(&mut self) {
        match self.quick.hotkey.apply(&self.cfg.quick_terminal) {
            Ok(_) => self.quick.warned = None,
            Err(e) => {
                let msg = match e {
                    HotkeyError::Wayland => t("quick.wayland").to_string(),
                    HotkeyError::Invalid(k) => tf("quick.invalid", &[("k", &k)]),
                    HotkeyError::NoModifier(k) => tf("quick.no_modifier", &[("k", &k)]),
                    HotkeyError::Taken(k) => tf("quick.taken", &[("k", &k)]),
                    HotkeyError::Os(e) => tf("quick.error", &[("e", &e)]),
                };
                if self.quick.warned.as_deref() != Some(msg.as_str()) {
                    self.quick.warned = Some(msg.clone());
                    self.toast(msg);
                }
            }
        }
    }

    /// El atajo (o la acción de la barra): aparece, se esconde o se trae al frente.
    pub(super) fn quick_toggle(&mut self) {
        match quick::toggle(self.quick.visible, self.quick.focused) {
            Toggle::Show => self.quick_show(),
            Toggle::Hide => self.quick_hide(true),
            Toggle::Focus => {
                self.quick.focus_asked = 0;
                self.quick.shown_at = Some(Instant::now());
            }
        }
    }

    fn quick_show(&mut self) {
        self.quick_forget_dead_pane();
        if self.quick.pane.is_none() {
            let cwd = dirs::home_dir();
            let size = self.grid_size(Rect::from_min_size(egui::Pos2::ZERO, self.quick.frame.1));
            self.quick.pane = self.spawn_pane(cwd, None, size, None);
        }
        if self.quick.pane.is_none() {
            return;
        }
        let area = quick::screen_area().unwrap_or_else(|| {
            let monitor = self.ctx.input(|i| i.viewport().monitor_size).unwrap_or(vec2(1440.0, 900.0));
            (egui::Pos2::ZERO, monitor)
        });
        self.quick.frame = quick::frame(area, self.cfg.quick_terminal.height);
        self.quick.prev_app = quick::frontmost_other_app();
        self.quick.visible = true;
        self.quick.shown_at = Some(Instant::now());
        self.quick.focus_asked = 0;
        self.quick.moved = 0;
        self.quick.had_focus = false;
        self.quick.focused = false;
        self.ctx.request_repaint();
    }

    /// Esconde la ventana (el panel sigue vivo). Con `restore`, el foco vuelve a la app de antes.
    fn quick_hide(&mut self, restore: bool) {
        self.quick.visible = false;
        self.quick.focused = false;
        if let Some(pid) = self.quick.prev_app.take()
            && restore
        {
            quick::activate_app(pid);
        }
        self.ctx.request_repaint();
    }

    /// Si su shell terminó (exit), la próxima vez aparece con uno nuevo: lo que esperaba confirmación
    /// para ese panel ya no tiene adónde ir y se descarta. Devuelve si había muerto.
    fn quick_forget_dead_pane(&mut self) -> bool {
        let Some(id) = self.quick.pane else { return false };
        if self.panes.contains_key(&id) {
            return false;
        }
        self.quick.pane = None;
        secrets_view::forget_pane(&mut self.quick.held, id);
        true
    }

    /// El atajo, en `App::logic`: eframe la llama antes de cada `ui` y también con la ventana principal
    /// minimizada, tapada o escondida (⌘H), cuando `ui` no corre. Si así la terminal tiene que estar a
    /// la vista, se pide el cuadro completo igual (vale por un cuadro), para que se cree su ventana.
    /// `quick_show`/`quick_hide` ya piden el cuadro siguiente; esto no pide más, así no queda en bucle.
    pub(super) fn quick_logic(&mut self, ctx: &egui::Context) {
        let was_visible = self.quick.visible;
        for _ in 0..self.quick.hotkey.presses() {
            self.quick_toggle();
        }
        if !self.quick.visible {
            return;
        }
        // Escondida o minimizada, su ventana no se puede crear (ver `quick::can_open_window`): vuelve la principal.
        if !was_visible && !self.quick.open {
            if quick::app_hidden() {
                quick::unhide_app();
            }
            if ctx.input(|i| i.viewport().minimized == Some(true)) {
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Minimized(false));
            }
        }
        if ctx.input(|i| i.viewport().visible() == Some(false)) {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::RequestPaintWhileHidden);
        }
    }

    /// Cada cuadro de la ventana principal: la demo y, si está a la vista, su ventana.
    pub(super) fn quick_frame(&mut self, ui: &egui::Ui) {
        self.quick_demo();
        if self.quick_forget_dead_pane() && self.quick.visible {
            self.quick_hide(true);
        }
        if !self.quick.visible {
            self.quick.open = false;
            return;
        }
        let minimized = ui.input(|i| i.viewport().minimized == Some(true));
        if !quick::can_open_window(self.quick.open, minimized, quick::app_hidden()) {
            // Si la principal no vuelve enseguida, se desiste (no aparece de golpe más tarde).
            if self.quick.shown_at.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
                self.quick_hide(false);
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(50));
            }
            return;
        }
        let (pos, size) = self.quick.frame;
        let builder = egui::ViewportBuilder::default()
            .with_title("nictalope")
            .with_decorations(false)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_position(pos)
            .with_inner_size(size)
            .with_resizable(false)
            .with_taskbar(false)
            .with_active(true);
        let ctx = ui.ctx().clone();
        ctx.show_viewport_immediate(viewport_id(), builder, |ui, _class| self.quick_ui(ui));
        self.quick.open = true;
    }

    /// Dentro de la ventana de la terminal rápida.
    fn quick_ui(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.quick.pane else { return };
        let ctx = ui.ctx().clone();
        let focused = ui.input(|i| i.viewport().focused.unwrap_or(false));
        // macOS ancla las ventanas por abajo: si se achicó al crearse, quedó corrida hacia abajo.
        // Se vuelve a pegar arriba unas pocas veces (si el sistema no la deja, no se insiste).
        let want = self.quick.frame.0;
        if let Some(r) = ui.input(|i| i.viewport().outer_rect)
            && r.min.distance(want) > 1.0
            && self.quick.moved < 4
        {
            self.quick.moved += 1;
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(want));
        }
        self.quick.focused = focused;
        if focused {
            self.quick.had_focus = true;
        } else if self.quick.had_focus && self.cfg.quick_terminal.autohide && self.quick.held.is_empty() {
            // Se fue el foco a otra ventana: se esconde sin robárselo de vuelta.
            self.quick.prev_app = None;
            self.quick_hide(false);
            return;
        }
        // La ventana nace mientras otra app tiene el foco: se pide unas veces hasta tenerlo.
        if !focused
            && self.quick.focus_asked < 8
            && let Some(at) = self.quick.shown_at
        {
            if at.elapsed() >= Duration::from_millis(80 * self.quick.focus_asked as u64) {
                self.quick.focus_asked += 1;
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            ctx.request_repaint_after(Duration::from_millis(40));
        }
        if ui.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.quick_hide(true);
            return;
        }

        let term_bg = self.theme.bg;
        let mut hide = false;
        // Lo que pida confirmación aquí (pegar varias líneas, un secreto) va a la fila de esta ventana.
        std::mem::swap(&mut self.guard.held, &mut self.quick.held);
        egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(term_bg)).show(ui, |ui| {
            hide = self.quick_pane_ui(ui, id, focused);
        });
        self.paste_confirm(ui);
        std::mem::swap(&mut self.guard.held, &mut self.quick.held);
        if hide {
            self.quick_hide(true);
        }
    }

    /// Dibuja el panel y le pasa el teclado y el ratón. Devuelve si Esc pidió esconderla.
    fn quick_pane_ui(&mut self, ui: &mut egui::Ui, id: PaneId, focused: bool) -> bool {
        let rect = ui.max_rect();
        let pad = self.cfg.window.padding;
        let inner = rect.shrink(pad);
        let font = FontId::monospace(self.font_size);
        let cell = self.cell;
        let resp = ui.interact(rect, Id::unique(("quick-pane", id)), Sense::click_and_drag());
        let idle = self.quick_idle(id);
        let Some(p) = self.panes.get_mut(&id) else { return false };
        p.resize((inner.width() / cell.x).floor() as usize, (inner.height() / cell.y).floor() as usize, cell);

        // Ratón: selección y scroll (o la rueda para el programa, si pidió el ratón).
        let mode = p.mode();
        let mouse_mode = mode.intersects(TermMode::MOUSE_MODE) && !ui.input(|i| i.modifiers.shift);
        let pointer = ui.input(|i| i.pointer.interact_pos());
        if !mouse_mode {
            if resp.is_pointer_button_down_on()
                && ui.input(|i| i.pointer.primary_pressed())
                && let Some(pos) = pointer
            {
                let now = Instant::now();
                let clicks = match self.last_click {
                    Some((t, p0, n)) if now - t < Duration::from_millis(400) && p0.distance(pos) < 4.0 => (n % 3) + 1,
                    _ => 1,
                };
                self.last_click = Some((now, pos, clicks));
                p.mouse_down(inner, cell, pos, clicks);
            }
            if resp.dragged()
                && let Some(pos) = pointer
            {
                p.mouse_drag(inner, cell, pos);
            }
            if ui.input(|i| i.pointer.primary_released()) {
                p.mouse_up();
            }
        }
        if resp.hovered() {
            let dy = ui.input(|i| i.smooth_scroll_delta.y);
            let acc = self.scroll_acc.entry(id).or_default();
            *acc += dy;
            let lines = (*acc / cell.y).trunc() as i32;
            if lines != 0 {
                *acc -= lines as f32 * cell.y;
                if mouse_mode {
                    if let Some(pos) = ui.ctx().pointer_hover_pos() {
                        let at = p.mouse_cell(inner, cell, pos);
                        let mods = ui.input(|i| i.modifiers);
                        for _ in 0..lines.unsigned_abs().min(10) {
                            p.mouse_report(if lines > 0 { 64 } else { 65 }, at, true, mods);
                        }
                    }
                } else {
                    p.scroll(lines);
                }
            }
            ui.ctx().set_cursor_icon(if mouse_mode { CursorIcon::Default } else { CursorIcon::Text });
        }

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, self.theme.bg);
        // Los secretos se tapan aquí igual que en los paneles de la ventana principal.
        let hidden = self.guard.screen.hidden_cells(&p.term.lock(), self.cfg.secrets.mask);
        p.paint(&painter, inner, cell, &font, self.glyph_h, &self.theme, View { focused, marks: &[], hidden: &hidden });
        // Una línea con el acento abajo separa la terminal de lo que queda detrás.
        painter.rect_filled(
            Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - 2.0), rect.max),
            0.0,
            self.ui.accent.gamma_multiply(0.7),
        );
        if focused {
            ui.ctx().output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    rect: inner,
                    cursor_rect: Rect::from_min_size(inner.min, cell),
                    purpose: egui::IMEPurpose::Terminal,
                    should_interrupt_composition: false,
                })
            });
        }
        // Con una confirmación abierta (su fila está en la guardia mientras se dibuja esta ventana), el teclado es del cuadro.
        if !focused || !self.guard.held.is_empty() {
            return false;
        }
        self.quick_keys(ui, id, idle)
    }

    /// El shell está en su prompt: no corre ningún programa encima (Esc puede esconderla).
    fn quick_idle(&self, id: PaneId) -> bool {
        let Some(p) = self.panes.get(&id) else { return false };
        match p.foreground_pgid() {
            Some(pg) => pg == p.shell_pid,
            None => self.procs.get(&id).is_none_or(|x| x.agent.is_none()),
        }
    }

    /// El teclado de la ventana, como en un panel normal. Devuelve si Esc pidió esconderla.
    fn quick_keys(&mut self, ui: &egui::Ui, id: PaneId, idle: bool) -> bool {
        let events = ui.input(|i| i.events.clone());
        if events.is_empty() {
            return false;
        }
        self.last_user_input = Instant::now();
        let opt_alt = self.cfg.terminal.option_as_alt;
        let hide_on_esc = self.cfg.quick_terminal.hide_on_escape && idle;
        let confirm_paste = self.cfg.security.confirm_multiline_paste;
        let had_ime = events.iter().any(|e| matches!(e, egui::Event::Ime(ImeEvent::Commit(_))));
        let Some(p) = self.panes.get_mut(&id) else { return false };
        let copy_text = p.selection_text();
        let mode = p.mode();
        let mut suppress_text = false;
        let mut copy = None;
        let mut pastes = Vec::new();
        let mut hide = false;
        for ev in events {
            match ev {
                // Lo que venía antes en el cuadro (un pegado, una copia) se atiende igual, abajo.
                egui::Event::Key { key: Key::Escape, pressed: true, modifiers, .. } if hide_on_esc && modifiers.is_none() => {
                    hide = true;
                    break;
                }
                egui::Event::Key { key: Key::C, pressed: true, modifiers, .. }
                    if !IS_MAC && modifiers.ctrl && modifiers.shift =>
                {
                    copy = copy_text.clone();
                }
                egui::Event::Key { key: Key::V, pressed: true, modifiers, .. }
                    if !IS_MAC && modifiers.ctrl && modifiers.shift =>
                {
                    if let Some(t) = platform::clipboard_text() {
                        let shell = !p.mode().contains(TermMode::BRACKETED_PASTE);
                        pastes.push((t.clone(), confirm_paste && shell && t.trim_end().contains('\n')));
                    }
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    suppress_text = false;
                    if let Some(bytes) = key_to_bytes(key, &modifiers, mode, opt_alt) {
                        p.write(bytes);
                        let all_keys = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);
                        suppress_text = (modifiers.alt && opt_alt) || modifiers.ctrl || all_keys;
                    }
                }
                egui::Event::Text(t) => {
                    if !std::mem::take(&mut suppress_text) && !had_ime {
                        p.write(t.into_bytes());
                    }
                }
                egui::Event::Ime(ImeEvent::Commit(t)) if !t.is_empty() => p.write(t.into_bytes()),
                egui::Event::Paste(t) => {
                    let shell = !p.mode().contains(TermMode::BRACKETED_PASTE);
                    let lines = confirm_paste && shell && t.trim_end().contains('\n');
                    pastes.push((t, lines));
                }
                // Como en la ventana principal: en Linux/Windows Ctrl+C copia y suelta la selección.
                egui::Event::Copy => match (IS_MAC, copy_text.clone()) {
                    (true, Some(s)) => copy = Some(s),
                    (true, None) => {}
                    (false, Some(s)) => {
                        copy = Some(s);
                        p.clear_selection();
                    }
                    (false, None) => p.write(ctrl_letter(mode, b'c')),
                },
                egui::Event::Cut => {
                    if IS_MAC {
                        copy = copy_text.clone();
                    } else {
                        p.write(ctrl_letter(mode, b'x'));
                    }
                }
                _ => {}
            }
        }
        p.bell = false;
        // Pegar y copiar pasan por la guardia (varias líneas para un shell, secretos).
        for (t, lines) in pastes {
            self.paste_guarded(id, t, lines);
        }
        if let Some(s) = copy {
            self.copy_guarded(s);
        }
        // Si lo pegado antes del Esc pide confirmación, la ventana se queda para mostrar el cuadro.
        hide && self.guard.held.is_empty()
    }

    /// Gancho de demo: NICTALOPE_QUICK_DEMO_MS=<ms> la muestra a esos ms del arranque, sin el atajo.
    fn quick_demo(&mut self) {
        if self.quick.demo_done {
            return;
        }
        let Some(at) = std::env::var("NICTALOPE_QUICK_DEMO_MS").ok().and_then(|v| v.parse::<u64>().ok()) else {
            self.quick.demo_done = true;
            return;
        };
        let started = *self.dev.started.get_or_insert_with(Instant::now);
        if started.elapsed() >= Duration::from_millis(at) {
            self.quick.demo_done = true;
            self.quick_show();
        } else {
            self.ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}
