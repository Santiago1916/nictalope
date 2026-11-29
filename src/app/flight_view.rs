//! La grabadora de vuelo: la línea de tiempo de la sesión del agente del panel (tramos de trabajo y
//! espera, herramientas, prompts y tokens por turno), con zoom y desplazamiento. Ocupa el área del
//! terminal, como el lector.

use super::*;
use crate::flight::{self, Flight, Phase, Timeline, Tool, Window};
use crate::reader::Reader;

/// Ancho de la columna con el nombre de cada carril.
const GUTTER: f32 = 104.0;
/// Carriles de herramientas con nombre propio (las demás van juntas en «otras»).
const TOOL_ROWS: usize = 6;

/// Lo que está bajo el ratón en la línea de tiempo.
enum Hover {
    Span(usize),
    Prompt(usize),
    Tool(usize),
    Turn(usize),
}

impl App {
    pub(super) fn toggle_flight(&mut self) {
        if self.flight.is_some() {
            self.close_flight();
        } else if let Some(id) = self.focused_id() {
            self.open_flight(id);
        }
    }

    pub(super) fn close_flight(&mut self) {
        self.flight = None;
        if let Some(id) = self.focused_id() {
            self.focus_pane(id);
        }
    }

    /// Abre la línea de tiempo del panel `id`.
    pub(super) fn open_flight(&mut self, id: PaneId) {
        let Some(p) = self.panes.get(&id) else { return };
        let hook = p.hook.as_ref();
        let cwd = self.procs.get(&id).and_then(|x| x.cwd.clone());
        // NICTALOPE_DEMO_FLIGHT=<transcript.jsonl>: para probar la vista con un transcript dado.
        let transcript = std::env::var_os("NICTALOPE_DEMO_FLIGHT").map(PathBuf::from).or_else(|| {
            hook.and_then(|h| h.transcript.clone()).or_else(|| {
                p.session_id.as_deref().and_then(|sid| sessions::transcript_path(p.claude_dir.as_deref(), cwd.as_deref(), sid))
            })
        });
        let saved = p.session_id.as_deref().and_then(|s| self.flight_rec.path(s));
        let live = self.flight_rec.get(id);
        let f = Flight::new(id, transcript, saved, flight::current_run(live));
        let nothing = f.parsed.marks.is_empty() && f.past.runs.is_empty() && live.is_none_or(|l| l.marks.is_empty());
        if nothing {
            self.toast(t("flight.empty"));
            return;
        }
        self.review = None;
        self.reader = None;
        self.metrics = None;
        self.hints = None;
        self.term_search.close();
        self.flight = Some(f);
    }

    /// Recién atendido un evento del puente: anota el estado del panel con la hora en que llegó (no la
    /// de ahora, que con la ventana tapada puede ser mucho después).
    pub(super) fn flight_sample(&mut self, id: PaneId, at: flight::Ms) {
        let Some(p) = self.panes.get(&id) else { return };
        if let Some(h) = &p.hook {
            self.flight_rec.sample(id, p.session_id.as_deref(), h.working, h.needs_permission, at);
        }
    }

    /// En cada cuadro: anota el estado de los paneles cuyo agente avisa por hooks.
    pub(super) fn flight_tick(&mut self) {
        let now = flight::now_ms();
        for (id, p) in &self.panes {
            if let Some(h) = &p.hook {
                self.flight_rec.sample(*id, p.session_id.as_deref(), h.working, h.needs_permission, now);
            }
        }
        let panes = &self.panes;
        self.flight_rec.retain(|id| panes.contains_key(&id));
    }

    /// Herramientas que avisa el puente (para los agentes cuyo transcript no se lee).
    pub(super) fn flight_event(&mut self, ev: &crate::bridge::BridgeEvent) {
        if ev.event != "PostToolUse" {
            return;
        }
        let Some(p) = self.panes.get(&ev.pane) else { return };
        let pay = &ev.payload;
        let name = pay["tool_name"].as_str().filter(|s| !s.is_empty()).unwrap_or("Edit");
        let summary = flight::summarize(&pay["tool_input"], pay["cwd"].as_str());
        let res = &pay["tool_response"];
        let failed = res["success"] == false || res["is_error"] == true;
        let session = p.session_id.clone();
        self.flight_rec.tool(ev.pane, session.as_deref(), name, summary, failed, ev.at);
    }

    /// NICTALOPE_DEMO_FLIGHT_WHEEL="x,y,dy[,ms]": a los ms (6000 por defecto) pone el ratón en (x, y)
    /// y gira la rueda `dy` puntos, como un usuario (para probar el zoom en la app real).
    pub(super) fn flight_raw_input(&mut self, raw: &mut egui::RawInput) {
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let Some(started) = self.dev.started else { return };
        let Ok(spec) = std::env::var("NICTALOPE_DEMO_FLIGHT_WHEEL") else { return };
        let v: Vec<f32> = spec.split(',').filter_map(|n| n.trim().parse().ok()).collect();
        let [x, y, dy, ..] = v[..] else { return };
        let ms = v.get(3).copied().unwrap_or(6000.0) as u64;
        if started.elapsed() < Duration::from_millis(ms) || DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        raw.events.push(egui::Event::PointerMoved(egui::pos2(x, y)));
        raw.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, dy),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Default::default(),
        });
    }

    fn phase_color(&self, phase: Phase) -> Color32 {
        match phase {
            Phase::Working => self.ui.working,
            // El gris de «esperando» del sidebar se confunde con inactivo: aquí va el magenta del tema.
            Phase::Waiting => self.theme.ansi[5],
            Phase::Idle => self.ui.muted.gamma_multiply(0.35),
        }
    }

    fn phase_name(phase: Phase) -> &'static str {
        match phase {
            Phase::Working => t("flight.working"),
            Phase::Waiting => t("flight.waiting"),
            Phase::Idle => t("flight.idle"),
        }
    }

    /// Color de una herramienta: los de la paleta del tema, fijos para las más comunes.
    fn tool_color(&self, name: &str) -> Color32 {
        let ansi = &self.theme.ansi;
        let i = match name {
            "Read" | "NotebookRead" => 6,
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "apply_patch" => 4,
            "Bash" | "BashOutput" | "shell" | "exec_command" => 2,
            "Grep" | "Glob" | "LS" => 12,
            "WebFetch" | "WebSearch" => 3,
            "Task" | "Agent" => 14,
            _ => [10, 12, 14, 3, 6, 4][name.bytes().map(|b| b as usize).sum::<usize>() % 6],
        };
        ansi[i]
    }

    pub(super) fn flight_ui(&mut self, ui: &mut egui::Ui) {
        let Some(mut f) = self.flight.take() else { return };
        if !self.panes.contains_key(&f.pane) {
            return;
        }
        let live = self.flight_rec.get(f.pane);
        if f.refresh(flight::current_run(live)) {
            self.ctx.request_repaint();
        }
        // La sesión sigue: la barra crece hasta «ahora».
        self.ctx.request_repaint_after(Duration::from_millis(1000));
        let now = flight::now_ms();
        let tl = flight::build(&f.parsed, &f.past, live, now);
        let sum = flight::summary(&tl);
        let name = self.display_name(f.pane);
        let (text, muted, bg) = (self.ui.text, self.ui.muted, self.ui.bg);
        let mut close = false;
        let mut open_turn = None;

        egui::Panel::top("flight-head")
            .exact_size(40.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(bg).inner_margin(Margin::symmetric(14, 8)))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(RichText::new(tf("flight.title", &[("agent", &name)])).size(14.0).strong().color(text));
                    ui.add_space(8.0);
                    let source = match (f.transcript.is_some() && f.parsed.first.is_some(), live.is_some()) {
                        (true, true) => t("flight.source_both"),
                        (true, false) => t("flight.source_transcript"),
                        _ => t("flight.source_live"),
                    };
                    ui.label(RichText::new(source).size(11.0).color(muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(RichText::new("✕").size(13.0)).on_hover_text(t("flight.close")).clicked() {
                            close = true;
                        }
                        if ui
                            .add_enabled(f.window.is_some(), egui::Button::new(RichText::new(t("flight.fit")).size(12.0)))
                            .clicked()
                        {
                            f.window = None;
                        }
                    });
                });
            });

        egui::CentralPanel::default().frame(egui::Frame::new().fill(self.theme.bg).inner_margin(Margin::same(16))).show(
            ui,
            |ui| {
                egui::ScrollArea::vertical().id_salt("flight-body").auto_shrink([false, false]).show(ui, |ui| {
                    self.flight_cards(ui, &sum);
                    ui.add_space(14.0);
                    open_turn = self.flight_canvas(ui, &mut f, &tl);
                    // NICTALOPE_DEMO_FLIGHT_OPEN=<n>: abre el prompt n en el lector, como el clic (una vez).
                    static DEMO_OPENED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                    if let Some(pr) = std::env::var("NICTALOPE_DEMO_FLIGHT_OPEN")
                        .ok()
                        .and_then(|n| n.parse::<usize>().ok())
                        .and_then(|n| tl.prompts.get(n))
                        && !DEMO_OPENED.swap(true, std::sync::atomic::Ordering::Relaxed)
                    {
                        open_turn = Some((pr.text.clone(), pr.nth));
                    }
                    ui.add_space(8.0);
                    self.flight_legend(ui);
                });
            },
        );

        if let Some((text, nth)) = open_turn {
            let r = Reader::new(f.pane, f.transcript.clone(), None);
            let same: Vec<usize> = r.turns.iter().enumerate().filter(|(_, x)| x.prompt == text).map(|(i, _)| i).collect();
            match same.get(nth).or(same.last()) {
                Some(&i) => {
                    let mut r = r;
                    r.index = i;
                    r.scroll_to_top = true;
                    self.reader = Some(r);
                }
                None => self.toast(t("flight.no_turn")),
            }
        }
        if close {
            self.close_flight();
        } else {
            self.flight = Some(f);
        }
    }

    /// Resumen arriba: duración, % de cada estado, herramientas y tokens.
    fn flight_cards(&self, ui: &mut egui::Ui, s: &flight::Summary) {
        let c = &self.ui;
        let radius = CornerRadius::same(self.cfg.ui.corner_radius.max(8));
        // Seis tarjetas que se reparten el ancho (y bajan de fila si no caben).
        let width = ((ui.available_width() - 50.0) / 6.0 - 24.0).clamp(110.0, 170.0);
        let card = |ui: &mut egui::Ui, dot: Option<Color32>, title: &str, big: String, sub: String| {
            egui::Frame::new().fill(c.surface).corner_radius(radius).inner_margin(Margin::same(12)).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.horizontal(|ui| {
                        if let Some(color) = dot {
                            let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 4.0, color);
                        }
                        ui.label(RichText::new(title).size(11.0).color(c.muted));
                    });
                    ui.label(RichText::new(big).size(20.0).strong().color(c.text));
                    ui.label(RichText::new(sub).size(10.5).color(c.muted));
                });
            });
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            card(
                ui,
                None,
                t("flight.duration"),
                flight::fmt_dur(s.duration),
                tf("flight.prompts_n", &[("n", &s.prompts.to_string())]),
            );
            for (phase, ms) in [(Phase::Working, s.working), (Phase::Waiting, s.waiting), (Phase::Idle, s.idle)] {
                let pct = format!("{:.0} %", s.pct(ms));
                card(ui, Some(self.phase_color(phase)), Self::phase_name(phase), pct, flight::fmt_dur(ms));
            }
            let total: usize = s.tools.iter().map(|(_, n)| n).sum();
            let top = s.tools.iter().take(3).map(|(k, n)| format!("{k} {n}")).collect::<Vec<_>>().join(" · ");
            let sub =
                if s.failed > 0 { format!("{top}\n{}", tf("flight.failed_n", &[("n", &s.failed.to_string())])) } else { top };
            card(ui, None, t("flight.tools"), total.to_string(), sub);
            let tk = &s.tokens;
            let sub = tf(
                "flight.tokens_sub",
                &[("out", &fmt_tokens(tk.output)), ("cache", &fmt_tokens(tk.cache_read + tk.cache_write + tk.cache_write_1h))],
            );
            card(ui, None, t("flight.tokens"), fmt_tokens(tk.total()), sub);
        });
    }

    /// Hora local `HH:MM` (o `HH:MM:SS` si el paso del eje es de segundos).
    fn clock(ms: flight::Ms, seconds: bool) -> String {
        let secs = ms.div_euclid(1000);
        let local = (secs + crate::metrics::local_offset(secs)).rem_euclid(86_400);
        let (h, m, s) = (local / 3600, (local % 3600) / 60, local % 60);
        if seconds { format!("{h:02}:{m:02}:{s:02}") } else { format!("{h:02}:{m:02}") }
    }

    /// La línea de tiempo. Devuelve el prompt en el que se hizo clic (texto y ocurrencia).
    fn flight_canvas(&self, ui: &mut egui::Ui, f: &mut Flight, tl: &Timeline) -> Option<(String, usize)> {
        let c = &self.ui;
        // Un poco de aire a los lados, para que las marcas de los bordes no queden cortadas.
        let pad = ((tl.end - tl.start) as f64 * 0.015).max(500.0);
        let bounds = (tl.start as f64 - pad, tl.end as f64 + pad);
        let mut w = f.window.unwrap_or(Window { start: bounds.0, end: bounds.1 });
        if f.window.is_some() {
            // La sesión creció o se achicó el transcript: la ventana sigue dentro.
            w.pan(0.0, bounds);
        }

        // Carriles de herramientas: las más usadas con nombre propio, el resto junto.
        let mut names: Vec<(String, usize)> = flight::summary(tl).tools;
        let others = names.len() > TOOL_ROWS;
        names.truncate(if others { TOOL_ROWS - 1 } else { TOOL_ROWS });
        let row_of = |tool: &Tool| names.iter().position(|(n, _)| *n == tool.name).unwrap_or(names.len());
        let tool_rows = names.len() + others as usize;

        let (axis_h, state_h, prompt_h, tool_h, tokens_h, gap) = (20.0, 24.0, 20.0, 16.0, 60.0, 8.0);
        let height = axis_h + state_h + prompt_h + tool_h * tool_rows.max(1) as f32 + tokens_h + gap * 4.0;
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let plot = Rect::from_min_max(rect.min + vec2(GUTTER, 0.0), rect.max - vec2(8.0, 0.0));
        let resp = ui.interact(plot, Id::unique(("flight-canvas", f.pane)), Sense::click_and_drag());

        // Zoom con la rueda (o el gesto de pellizcar) y desplazamiento arrastrando.
        let mut moved = false;
        let per_px = |w: &Window| w.span() / plot.width().max(1.0) as f64;
        if resp.dragged() {
            let dx = resp.drag_delta().x as f64;
            w.pan(-dx * per_px(&w), bounds);
            moved = true;
        }
        if resp.hovered()
            && let Some(pos) = resp.hover_pos()
        {
            let at = ((pos.x - plot.left()) / plot.width()) as f64;
            let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
            if (zoom - 1.0).abs() > f32::EPSILON {
                w.zoom(at, 1.0 / zoom as f64, bounds);
                moved = true;
            }
            if scroll.y != 0.0 {
                w.zoom(at, (-scroll.y as f64 * 0.004).exp(), bounds);
                moved = true;
            }
            if scroll.x != 0.0 {
                w.pan(-scroll.x as f64 * per_px(&w), bounds);
                moved = true;
            }
        }
        if resp.double_clicked() {
            f.window = None;
            w = Window { start: bounds.0, end: bounds.1 };
        } else if moved {
            f.window = Some(w);
        }
        if resp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }

        let x_of = |t: f64| plot.left() + ((t - w.start) / w.span().max(1.0)) as f32 * plot.width();
        let t_of = |x: f32| w.start + ((x - plot.left()) / plot.width()) as f64 * w.span();
        let p = ui.painter_at(rect);
        let clip = ui.painter_at(plot);

        // Carriles (y de arriba hacia abajo).
        let mut y = rect.top() + axis_h;
        let lane = |y: &mut f32, h: f32| {
            let r = Rect::from_min_max(egui::pos2(plot.left(), *y), egui::pos2(plot.right(), *y + h));
            *y += h + gap;
            r
        };
        let state_r = lane(&mut y, state_h);
        let prompt_r = lane(&mut y, prompt_h);
        let tools_r = lane(&mut y, tool_h * tool_rows.max(1) as f32);
        let tokens_r = lane(&mut y, tokens_h);
        let label = |r: Rect, s: &str| {
            p.text(egui::pos2(rect.left(), r.center().y), Align2::LEFT_CENTER, s, FontId::proportional(11.0), c.muted);
        };
        label(state_r, t("flight.lane_state"));
        label(prompt_r, t("flight.lane_prompts"));
        label(tokens_r, t("flight.lane_tokens"));
        for i in 0..tool_rows {
            let r = Rect::from_min_size(tools_r.min + vec2(0.0, tool_h * i as f32), vec2(tools_r.width(), tool_h));
            let n = names.get(i).map(|(n, _)| n.as_str()).unwrap_or(t("flight.other_tools"));
            label(r, n);
            if i % 2 == 0 {
                clip.rect_filled(r, CornerRadius::ZERO, c.surface.gamma_multiply(0.35));
            }
        }
        if tool_rows == 0 {
            label(tools_r, t("flight.lane_tools"));
            clip.text(
                tools_r.left_center() + vec2(6.0, 0.0),
                Align2::LEFT_CENTER,
                t("flight.no_tools"),
                FontId::proportional(10.5),
                c.muted,
            );
        }
        for r in [state_r, prompt_r, tokens_r] {
            clip.rect_filled(r, CornerRadius::same(3), c.surface.gamma_multiply(0.5));
        }

        // Eje: marcas de hora y líneas guía.
        let step = flight::tick_step(w.span(), plot.width(), 84.0);
        let off = crate::metrics::local_offset((w.start / 1000.0) as i64) * 1000;
        let first = ((w.start as i64 + off).div_euclid(step) + 1) * step - off;
        let mut tick = first;
        while (tick as f64) <= w.end {
            let x = x_of(tick as f64);
            clip.vline(x, state_r.top()..=tokens_r.bottom(), Stroke::new(1.0, c.muted.gamma_multiply(0.12)));
            p.text(
                egui::pos2(x, rect.top() + axis_h / 2.0),
                Align2::CENTER_CENTER,
                Self::clock(tick, step < 60_000),
                FontId::proportional(10.0),
                c.muted,
            );
            tick += step;
        }

        // Tramos de estado.
        for sp in &tl.spans {
            let (a, b) = (x_of(sp.start as f64), x_of(sp.end as f64));
            if b < plot.left() || a > plot.right() {
                continue;
            }
            let r = Rect::from_min_max(egui::pos2(a, state_r.top() + 3.0), egui::pos2(b.max(a + 1.0), state_r.bottom() - 3.0));
            clip.rect_filled(r, CornerRadius::same(2), self.phase_color(sp.phase));
        }

        // Prompts: un punto y una línea tenue que cruza los carriles.
        let pointer = resp.hover_pos();
        let near = |x: f32, px: f32| pointer.is_some_and(|q| (q.x - x).abs() <= px);
        let in_r = |r: Rect| pointer.is_some_and(|q| q.y >= r.top() - gap / 2.0 && q.y <= r.bottom() + gap / 2.0);
        let mut hover: Option<Hover> = None;
        let mut best = f32::MAX;
        for (i, pr) in tl.prompts.iter().enumerate() {
            let x = x_of(pr.at as f64);
            if x < plot.left() - 6.0 || x > plot.right() + 6.0 {
                continue;
            }
            clip.vline(x, state_r.top()..=tokens_r.bottom(), Stroke::new(1.0, c.accent.gamma_multiply(0.22)));
            clip.circle_filled(egui::pos2(x, prompt_r.center().y), 4.5, c.accent);
            if in_r(prompt_r) && near(x, 7.0) {
                let d = (pointer.unwrap().x - x).abs();
                if d < best {
                    best = d;
                    hover = Some(Hover::Prompt(i));
                }
            }
        }

        // Herramientas: una barra por su duración (o una raya si fue instantánea).
        let fail = self.theme.ansi[9];
        for (i, tool) in tl.tools.iter().enumerate() {
            let a = x_of(tool.at as f64);
            let b = tool.end.map(|e| x_of(e as f64)).unwrap_or(a).max(a + 2.0);
            if b < plot.left() || a > plot.right() {
                continue;
            }
            let row = row_of(tool);
            let top = tools_r.top() + tool_h * row as f32;
            let r = Rect::from_min_max(egui::pos2(a, top + 3.0), egui::pos2(b, top + tool_h - 3.0));
            let color = if tool.failed { fail } else { self.tool_color(&tool.name) };
            clip.rect_filled(r, CornerRadius::same(1), color);
            if tool.failed {
                clip.circle_filled(egui::pos2(a, top + 3.0), 2.5, fail);
            }
            let row_r = Rect::from_min_max(egui::pos2(plot.left(), top), egui::pos2(plot.right(), top + tool_h));
            if pointer.is_some_and(|q| row_r.contains(q)) {
                let q = pointer.unwrap();
                let d = if q.x >= a && q.x <= b { 0.0 } else { (q.x - a).abs().min((q.x - b).abs()) };
                if d <= 4.0 && d <= best {
                    best = d;
                    hover = Some(Hover::Tool(i));
                }
            }
        }

        // Tokens por turno: barras del ancho del turno.
        let max = tl.turns.iter().map(|x| x.tokens.total()).max().unwrap_or(0).max(1) as f32;
        for (i, turn) in tl.turns.iter().enumerate() {
            let a = x_of(turn.start as f64);
            let b = x_of(turn.end.max(turn.start) as f64).max(a + 3.0);
            if b < plot.left() || a > plot.right() {
                continue;
            }
            let h = (turn.tokens.total() as f32 / max * (tokens_r.height() - 4.0)).max(if turn.tokens.total() > 0 {
                1.5
            } else {
                0.0
            });
            let r = Rect::from_min_max(egui::pos2(a, tokens_r.bottom() - h), egui::pos2(b, tokens_r.bottom()));
            clip.rect_filled(r, CornerRadius::same(1), c.accent.gamma_multiply(0.55));
            // La salida (lo que escribió el modelo) encima, más intensa.
            let oh = (turn.tokens.output as f32 / max * (tokens_r.height() - 4.0)).min(h);
            if oh >= 1.0 {
                clip.rect_filled(
                    Rect::from_min_max(egui::pos2(a, tokens_r.bottom() - oh), r.max),
                    CornerRadius::same(1),
                    c.accent,
                );
            }
            if hover.is_none() && in_r(tokens_r) && pointer.is_some_and(|q| q.x >= a - 2.0 && q.x <= b + 2.0) {
                hover = Some(Hover::Turn(i));
            }
        }
        p.text(
            egui::pos2(rect.left(), tokens_r.top() + 12.0),
            Align2::LEFT_CENTER,
            fmt_tokens(max as u64),
            FontId::proportional(9.5),
            c.muted.gamma_multiply(0.7),
        );

        // «Ahora»: el borde derecho de la sesión.
        let xn = x_of(tl.end as f64);
        if xn >= plot.left() && xn <= plot.right() {
            clip.vline(xn - 1.0, state_r.top()..=tokens_r.bottom(), Stroke::new(1.0, c.text.gamma_multiply(0.5)));
        }

        if hover.is_none()
            && in_r(state_r)
            && let Some(q) = pointer
        {
            let tq = t_of(q.x) as flight::Ms;
            hover = tl.spans.iter().position(|s| s.start <= tq && tq < s.end).map(Hover::Span);
        }

        // NICTALOPE_DEMO_FLIGHT_HOVER="tool:2" (o prompt:0, turn:0, span:1): deja fijo ese detalle,
        // para probar los tooltips y para las capturas.
        let demo = std::env::var("NICTALOPE_DEMO_FLIGHT_HOVER").ok().and_then(|v| {
            let (k, i) = v.split_once(':')?;
            let i: usize = i.parse().ok()?;
            let at = |ms: flight::Ms| x_of(ms as f64).clamp(plot.left(), plot.right());
            Some(match k {
                "prompt" => (Hover::Prompt(i), egui::pos2(at(tl.prompts.get(i)?.at), prompt_r.bottom())),
                "tool" => {
                    let tool = tl.tools.get(i)?;
                    (Hover::Tool(i), egui::pos2(at(tool.at), tools_r.top() + tool_h * (row_of(tool) + 1) as f32))
                }
                "turn" => (Hover::Turn(i), egui::pos2(at(tl.turns.get(i)?.start), tokens_r.bottom())),
                _ => (Hover::Span(i), egui::pos2(at(tl.spans.get(i)?.start), state_r.bottom())),
            })
        });

        // Detalle de lo que está bajo el ratón.
        let secs = w.span() < 3_600_000.0;
        let detail = |ui: &mut egui::Ui, h: &Hover| {
            ui.set_max_width(420.0);
            match h {
                Hover::Span(i) => {
                    let s = &tl.spans[*i];
                    ui.label(RichText::new(Self::phase_name(s.phase)).strong().color(self.phase_color(s.phase)));
                    let range = format!("{} – {}", Self::clock(s.start, true), Self::clock(s.end, true));
                    ui.label(RichText::new(format!("{range} · {}", flight::fmt_dur(s.end - s.start))).size(11.0).color(c.muted));
                }
                Hover::Prompt(i) => {
                    let pr = &tl.prompts[*i];
                    ui.label(
                        RichText::new(tf("flight.prompt_at", &[("t", &Self::clock(pr.at, secs))])).size(11.0).color(c.accent),
                    );
                    let body: String = pr.text.lines().take(6).collect::<Vec<_>>().join("\n");
                    let body = if body.chars().count() > 400 {
                        format!("{}…", body.chars().take(400).collect::<String>())
                    } else {
                        body
                    };
                    ui.label(RichText::new(body).size(12.0).color(c.text));
                    ui.label(RichText::new(t("flight.click_turn")).size(10.5).color(c.muted));
                }
                Hover::Tool(i) => {
                    let tool = &tl.tools[*i];
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&tool.name).strong().color(self.tool_color(&tool.name)));
                        let when = Self::clock(tool.at, true);
                        let dur = tool.end.map(|e| format!(" · {}", flight::fmt_dur(e - tool.at))).unwrap_or_default();
                        ui.label(RichText::new(format!("{when}{dur}")).size(11.0).color(c.muted));
                    });
                    if !tool.summary.is_empty() {
                        ui.label(RichText::new(&tool.summary).monospace().size(11.0).color(c.text));
                    }
                    if tool.failed {
                        let msg = tool.error.clone().unwrap_or_default();
                        ui.label(RichText::new(format!("✕ {} {msg}", t("flight.tool_failed"))).size(11.0).color(fail));
                    }
                }
                Hover::Turn(i) => {
                    let turn = &tl.turns[*i];
                    let tk = &turn.tokens;
                    let range = format!("{} – {}", Self::clock(turn.start, secs), Self::clock(turn.end, secs));
                    ui.label(RichText::new(tf("flight.turn", &[("t", &range)])).size(11.0).color(c.accent));
                    ui.label(RichText::new(tf("flight.tok_total", &[("n", &fmt_tokens(tk.total()))])).strong().color(c.text));
                    let detail = tf(
                        "flight.tok_detail",
                        &[
                            ("in", &fmt_tokens(tk.input)),
                            ("out", &fmt_tokens(tk.output)),
                            ("read", &fmt_tokens(tk.cache_read)),
                            ("write", &fmt_tokens(tk.cache_write + tk.cache_write_1h)),
                        ],
                    );
                    ui.label(RichText::new(detail).size(11.0).color(c.muted));
                }
            }
        };
        if let Some((h, pos)) = &demo {
            egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), resp.id, *pos).show(|ui| detail(ui, h));
        }
        let mut clicked = None;
        let h = hover?;
        let resp = resp.on_hover_ui_at_pointer(|ui| detail(ui, &h));
        if let Hover::Prompt(i) = h {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            if resp.clicked() {
                let pr = &tl.prompts[i];
                clicked = Some((pr.text.clone(), pr.nth));
            }
        }
        clicked
    }

    fn flight_legend(&self, ui: &mut egui::Ui) {
        let c = &self.ui;
        ui.horizontal_wrapped(|ui| {
            let item = |ui: &mut egui::Ui, color: Color32, s: &str| {
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().rect_filled(r, CornerRadius::same(2), color);
                ui.label(RichText::new(s).size(11.0).color(c.muted));
                ui.add_space(8.0);
            };
            for phase in [Phase::Working, Phase::Waiting, Phase::Idle] {
                item(ui, self.phase_color(phase), Self::phase_name(phase));
            }
            item(ui, c.accent, t("flight.legend_prompt"));
            item(ui, self.theme.ansi[9], t("flight.tool_failed"));
            ui.add_space(12.0);
            ui.label(RichText::new(t("flight.hint")).size(11.0).color(c.muted));
        });
    }
}
