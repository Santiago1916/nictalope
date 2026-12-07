//! La terminal rápida: una ventana propia sin bordes, siempre encima, que baja desde el borde
//! superior con el atajo global (ver `quick.rs`). Su panel no está en ninguna pestaña: vive
//! mientras la app corre y se reusa cada vez que aparece.
//!
//! Al aparecer baja deslizándose desde el borde superior y al esconderse sube (ver `quick::Slide`).
//! macOS no deja mover una ventana por encima de la barra de menú, así que no se la mueve: crece
//! (o se achica) hacia abajo con el borde de arriba fijo, y el panel, con su tamaño final, va pegado
//! al borde de abajo: se ve bajar la terminal y la de adentro no se redimensiona en cada cuadro.
//! El teclado va al panel desde el primer cuadro; mientras sube para esconderse, ya no recibe nada.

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
    demo_hide_done: bool,
    /// Cuadros que faltan para que la ventana recién creada empiece a deslizarse.
    fresh: u8,
    /// El deslizamiento en curso y cuándo empezó (`None`: quieta, a la vista o escondida).
    slide: Option<(quick::Slide, Instant)>,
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
            demo_hide_done: false,
            fresh: 0,
            slide: None,
        }
    }
}

fn viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("nictalope-quick-terminal")
}

/// Lo que dura el deslizamiento. NICTALOPE_QUICK_ANIM_MS=<ms> lo cambia (para capturarlo a mitad).
fn slide_length() -> Duration {
    std::env::var("NICTALOPE_QUICK_ANIM_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(quick::SLIDE, |ms| Duration::from_millis(ms.min(5000)))
}

impl Quick {
    /// Cuánto se ve ahora la ventana (0 escondida, 1 en su lugar).
    fn shown(&self) -> f32 {
        match self.slide {
            Some((s, at)) => s.at(at.elapsed()),
            None if self.visible => 1.0,
            None => 0.0,
        }
    }

    /// Está subiendo para esconderse (su ventana sigue abierta hasta que termine).
    fn hiding(&self) -> bool {
        self.slide.is_some_and(|(s, at)| !s.showing && !s.done(at.elapsed()))
    }

    fn start_slide(&mut self, showing: bool, from: f32, animate: bool) {
        let slide = quick::Slide::new(showing, from, slide_length());
        self.slide = (animate && !slide.done(Duration::ZERO)).then(|| (slide, Instant::now()));
    }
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
        // Si todavía estaba subiendo, vuelve a bajar desde ahí, en el mismo lugar.
        let reopen = self.quick.open && self.quick.hiding();
        let from = if reopen { self.quick.shown() } else { 0.0 };
        if !reopen {
            let area = quick::screen_area().unwrap_or_else(|| {
                let monitor = self.ctx.input(|i| i.viewport().monitor_size).unwrap_or(vec2(1440.0, 900.0));
                (egui::Pos2::ZERO, monitor)
            });
            self.quick.frame = quick::frame(area, self.cfg.quick_terminal.height);
            self.quick.prev_app = quick::frontmost_other_app();
        }
        self.quick.start_slide(true, from, quick::animates(&self.cfg.quick_terminal));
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
        // Sube desde lo que se veía; sin animación (o si no llegó a abrirse), se cierra de una.
        let from = self.quick.shown();
        let animate = self.quick.open && quick::animates(&self.cfg.quick_terminal);
        self.quick.start_slide(false, from, animate);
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
            // Mientras sube para esconderse sigue haciendo falta el cuadro completo.
            if self.quick.hiding() && ctx.input(|i| i.viewport().visible() == Some(false)) {
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::RequestPaintWhileHidden);
            }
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
        if self.quick.slide.is_some_and(|(s, at)| s.done(at.elapsed())) {
            self.quick.slide = None;
        }
        if !self.quick.visible && !self.quick.hiding() {
            self.quick.open = false;
            self.quick.slide = None;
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
        // Crear la ventana lleva un par de cuadros largos (y pudo esperar a la principal): el
        // deslizamiento empieza recién en su segundo cuadro, así no se come el comienzo.
        if !self.quick.open {
            self.quick.fresh = 2;
        }
        if self.quick.fresh > 0 {
            self.quick.fresh -= 1;
            if let Some((_, at)) = self.quick.slide.as_mut() {
                *at = Instant::now();
            }
        }
        let (pos, full) = self.quick.frame;
        let size = vec2(full.x, quick::slide_height(full.y, self.quick.shown()));
        let sliding = self.quick.slide.is_some();
        if sliding {
            ui.ctx().request_repaint();
        }
        let builder = egui::ViewportBuilder::default()
            .with_title("nictalope")
            .with_decorations(false)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_position(pos)
            .with_inner_size(size)
            .with_resizable(false)
            .with_taskbar(false)
            // Opaca aunque la principal sea translúcida: desde eframe 0.38 las ventanas hijas heredan
            // `transparent` de la raíz si no lo dicen, y esta no tiene el desenfoque de la principal.
            .with_transparent(false)
            .with_active(true);
        let ctx = ui.ctx().clone();
        // macOS cambia el alto dejando fijo el borde de abajo: el de arriba se vuelve a pegar en el mismo cuadro.
        if sliding && self.quick.open {
            ctx.send_viewport_cmd_to(viewport_id(), ViewportCommand::OuterPosition(pos));
        }
        ctx.show_viewport_immediate(viewport_id(), builder, |ui, _class| self.quick_ui(ui));
        self.quick.open = true;
    }

    /// Dentro de la ventana de la terminal rápida.
    fn quick_ui(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.quick.pane else { return };
        let ctx = ui.ctx().clone();
        if !self.quick.visible {
            // Subiendo para esconderse: solo se dibuja, sin teclado ni foco.
            if ui.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
            egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(self.theme.bg)).show(ui, |ui| {
                self.quick_pane_ui(ui, id, false);
            });
            return;
        }
        let focused = ui.input(|i| i.viewport().focused.unwrap_or(false));
        // macOS ancla las ventanas por abajo: si se achicó al crearse, quedó corrida hacia abajo.
        // Se vuelve a pegar arriba unas pocas veces (si el sistema no la deja, no se insiste).
        // Mientras se desliza, el borde de arriba lo vuelve a pegar `quick_frame` en cada cuadro.
        let want = self.quick.frame.0;
        if self.quick.slide.is_none()
            && let Some(r) = ui.input(|i| i.viewport().outer_rect)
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
        let mut rect = ui.max_rect();
        // Mientras se desliza, el panel conserva su tamaño final pegado al borde de abajo de la
        // ventana (así no se redimensiona la terminal en cada cuadro): lo de arriba queda fuera.
        if self.quick.slide.is_some() {
            let full = self.quick.frame.1.y;
            rect = Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - full), rect.max);
        }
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

        self.painted.push(id);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, self.theme.bg);
        // Los secretos se tapan aquí igual que en los paneles de la ventana principal.
        let hidden = self.guard.screen.hidden_cells_cached(id, p.changes, &p.term.lock(), self.cfg.secrets.mask);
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
        let hide_on_esc = self.cfg.quick_terminal.hide_on_escape && idle;
        self.term_input(id, &events, term_input::TermInput { hide_on_esc, track_images: false })
    }

    /// Gancho de demo: NICTALOPE_QUICK_DEMO_MS=<ms> la muestra a esos ms del arranque, sin el atajo, y
    /// NICTALOPE_QUICK_DEMO_HIDE_MS=<ms> la vuelve a esconder a esos otros ms.
    fn quick_demo(&mut self) {
        if self.quick.demo_done {
            self.quick_demo_hide();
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

    fn quick_demo_hide(&mut self) {
        if self.quick.demo_hide_done {
            return;
        }
        let Some(at) = std::env::var("NICTALOPE_QUICK_DEMO_HIDE_MS").ok().and_then(|v| v.parse::<u64>().ok()) else {
            self.quick.demo_hide_done = true;
            return;
        };
        let Some(started) = self.dev.started else { return };
        if started.elapsed() >= Duration::from_millis(at) {
            self.quick.demo_hide_done = true;
            if self.quick.visible {
                self.quick_hide(true);
            }
        } else {
            self.ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}
