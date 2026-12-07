//! Grabar un panel en asciicast y la tarjeta PNG para compartir una sesión de agente.

use super::*;
use crate::record::{Header, Recorder};
use crate::share::{self, Card, Job};

/// Tamaño de la tarjeta en puntos (1200×630 px en pantallas retina, el tamaño de las vistas previas).
const CARD: Vec2 = vec2(600.0, 315.0);

/// Acciones extra de los menús de un panel (se aplican después de dibujar).
#[derive(Clone, Copy, Debug)]
pub(super) enum PaneExtra {
    Record(PaneId),
    Share(PaneId),
    RemoteControl(PaneId),
}

impl App {
    pub(super) fn is_recording(&self, id: PaneId) -> bool {
        self.panes.get(&id).is_some_and(|p| p.rec.active())
    }

    /// Punto rojo que late mientras el panel graba.
    pub(super) fn paint_rec_dot(&self, painter: &egui::Painter, center: egui::Pos2, radius: f32) {
        let k = if self.cfg.ui.animations {
            let t = self.ctx.input(|i| i.time) as f32;
            self.ctx.request_repaint_after(Duration::from_millis(80));
            0.6 + 0.4 * (t * 2.5).sin().abs()
        } else {
            1.0
        };
        painter.circle_filled(center, radius, ui_kit::REC_RED.gamma_multiply(k));
    }

    /// Empieza o detiene la grabación del panel `id`.
    pub(super) fn toggle_recording(&mut self, id: PaneId) {
        let name = self.display_name(id);
        let Some(p) = self.panes.get(&id) else { return };
        if let Some(res) = p.rec.stop() {
            match res {
                Ok(path) => self.toast(tf("rec.saved", &[("path", &short_path(&path))])),
                Err(e) => self.toast(tf("rec.error", &[("e", &e.to_string())])),
            }
            return;
        }
        let header = Header {
            width: p.cols as u16,
            height: p.rows as u16,
            timestamp: crate::record::unix_now(),
            term: std::env::var("TERM").ok().filter(|t| !t.is_empty()),
            shell: Some(p.shell.clone()),
            title: Some(name.clone()),
        };
        let path = crate::record::unique_path(&self.cfg.recording.folder(), &name, "cast");
        match Recorder::start(&path, &header, self.cfg.recording.input) {
            Ok(rec) => {
                p.rec.start(rec);
                self.toast(tf("rec.started", &[("path", &short_path(&path))]));
            }
            Err(e) => self.toast(tf("rec.error", &[("e", &e.to_string())])),
        }
    }

    /// Al cerrar nictalope: cada grabación se cierra y queda válida.
    pub(super) fn stop_recordings(&mut self) {
        for p in self.panes.values() {
            let _ = p.rec.stop();
        }
    }

    /// Botones de grabar y compartir para el menú contextual de un panel.
    pub(super) fn pane_menu_extras(&self, ui: &mut egui::Ui, id: PaneId, out: &mut Option<PaneExtra>) {
        let rec = if self.is_recording(id) { "act.record_stop" } else { "act.record" };
        if ui.button(t(rec)).clicked() {
            *out = Some(PaneExtra::Record(id));
            ui.close();
        }
        if ui.button(t("act.share")).clicked() {
            *out = Some(PaneExtra::Share(id));
            ui.close();
        }
        if self.procs.get(&id).and_then(|p| p.agent) == Some("claude")
            && ui.button(t("act.remote_control")).on_hover_text(t("rc.hint")).clicked()
        {
            *out = Some(PaneExtra::RemoteControl(id));
            ui.close();
        }
    }

    pub(super) fn apply_pane_extra(&mut self, e: PaneExtra) {
        match e {
            PaneExtra::Record(id) => self.toggle_recording(id),
            PaneExtra::Share(id) => self.share_session(id),
            PaneExtra::RemoteControl(id) => self.remote_control(id),
        }
    }

    /// Claude's Remote Control for this session (`/remote-control`): follow it and answer it from
    /// the Claude app or claude.ai/code, from anywhere. It goes through Anthropic and needs a
    /// claude.ai login; nictalope's own remote (`[remote]`) stays on your network and works with
    /// any program.
    pub(super) fn remote_control(&mut self, id: PaneId) {
        if self.procs.get(&id).and_then(|p| p.agent) != Some("claude") {
            self.toast(t("rc.not_claude"));
            return;
        }
        if self.panes.get(&id).and_then(|p| p.hook.as_ref()).is_some_and(|h| h.working) {
            self.toast(t("rc.busy"));
            return;
        }
        self.orch.outbox.paste_at(id, "/remote-control".to_string(), Instant::now());
        self.toast(tf("rc.sent", &[("name", &self.display_name(id))]));
    }

    /// Arma la tarjeta del panel `id` y la pone en pantalla para capturarla.
    pub(super) fn share_session(&mut self, id: PaneId) {
        let Some(p) = self.panes.get(&id) else { return };
        let proc = self.procs.get(&id);
        let Some(agent) = proc.and_then(|x| x.agent) else {
            self.toast(t("share.no_agent"));
            return;
        };
        let claude = proc.and_then(|x| x.claude.as_ref());
        let hook = p.hook.as_ref();
        let card = Card {
            name: self.display_name(id),
            agent: agent.to_string(),
            model: claude.and_then(|c| c.model.clone()).or_else(|| hook.and_then(|h| h.quota.model.clone())),
            duration: p.created.elapsed(),
            tokens: claude
                .map(|c| c.total_tokens)
                .filter(|n| *n > 0)
                .or_else(|| hook.and_then(|h| h.quota.total_tokens).filter(|n| *n > 0)),
            cost: hook.and_then(|h| h.quota.cost_usd),
            files: hook.map(|h| share::file_names(&h.files)).unwrap_or_default(),
            pet: self.pets.first().map(|p| p.species.name.clone()),
        };
        self.share = Some(Job::new(card));
    }

    /// The weekly summary card (the last 7 days of usage). If usage is still being indexed, it
    /// opens once that is done.
    pub(super) fn share_week(&mut self) {
        let wake = self.wake.clone();
        let indexer = crate::metrics::shared_indexer(&self.cfg, &wake);
        if indexer.roots.is_empty() {
            self.toast(t("metrics.empty"));
            return;
        }
        let ready = indexer.shared.lock().map(|s| s.done_once).unwrap_or(false);
        if !ready {
            self.toast(t("week.loading"));
            self.week_wait = Some(indexer);
            return;
        }
        self.week_wait = None;
        let snap = indexer.shared.lock().map(|s| s.snapshot.clone()).unwrap_or_default();
        let now = crate::metrics::now();
        let summary = crate::metrics::week_summary(&snap, now, &self.cfg.metrics.prices, &crate::metrics::local_offset);
        if summary.tokens.total() == 0 {
            self.toast(t("week.empty"));
            return;
        }
        let last = summary.days.last().map(|d| d.0).unwrap_or_default();
        let name = format!("{}-{}", t("week.file"), crate::metrics::day_label(last));
        self.share = Some(Job::week(summary, name, self.pets.first().map(|p| p.species.name.clone())));
    }

    /// Pinta la tarjeta encima de todo, pide la captura y avisa dónde quedó.
    pub(super) fn share_ui(&mut self, ui: &mut egui::Ui) {
        if self.share.is_none()
            && let Some(ix) = &self.week_wait
            && ix.shared.lock().map(|s| s.done_once).unwrap_or(false)
        {
            self.share_week();
        }
        let Some(job) = self.share.as_ref() else { return };
        if let Some(outcome) = job.result.lock().ok().and_then(|mut r| r.take()) {
            self.share = None;
            match outcome {
                Ok((path, true)) => self.toast(tf("share.saved_copied", &[("path", &short_path(&path))])),
                Ok((path, false)) => self.toast(tf("share.saved", &[("path", &short_path(&path))])),
                Err(e) => self.toast(tf("share.error", &[("e", &e)])),
            }
            return;
        }
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let size = vec2(CARD.x.min(screen.width() - 16.0), CARD.y.min(screen.height() - 16.0));
        let rect = Rect::from_center_size(screen.center(), size);
        // Fondo atenuado (queda fuera del recorte) y la tarjeta en la capa más alta.
        let back = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("share-back")));
        back.rect_filled(screen, 0.0, Color32::from_black_alpha(150));
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("share-card")));
        match &job.week {
            Some(week) => self.paint_week_card(&painter, rect, week, job.card.pet.as_deref()),
            None => self.paint_card(&painter, rect, &job.card),
        }
        ctx.request_repaint();

        // Se espera un momento para que fuentes y animaciones estén quietas antes de capturar.
        if !job.requested && job.opened.elapsed() > Duration::from_millis(250) {
            let ppp = ctx.pixels_per_point();
            let px = Rect::from_min_max((rect.min.to_vec2() * ppp).to_pos2(), (rect.max.to_vec2() * ppp).to_pos2());
            let out = job.result.clone();
            let dir = self.cfg.recording.share_folder();
            let name = job.card.name.clone();
            let waker = ctx.clone();
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                let res = share::save(&img, px, &dir, &name);
                if let Ok(mut slot) = out.lock() {
                    *slot = Some(res);
                }
                waker.request_repaint();
            })));
            if let Some(j) = self.share.as_mut() {
                j.requested = true;
            }
        }
    }

    /// The weekly summary: totals against the week before, a bar per day and the top projects.
    fn paint_week_card(&self, painter: &egui::Painter, rect: Rect, w: &crate::metrics::WeekSummary, pet_name: Option<&str>) {
        let (bg, surface, text, muted, accent) = (self.ui.bg, self.ui.surface, self.ui.text, self.ui.muted, self.ui.accent);
        let pad = 28.0;
        let left = rect.left() + pad;
        painter.rect_filled(rect, 0.0, bg);
        painter.rect_filled(Rect::from_min_size(rect.min, vec2(rect.width(), 4.0)), 0.0, accent);
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0, surface), egui::StrokeKind::Inside);
        let mut y = rect.top() + 22.0;
        painter.text(egui::pos2(left, y), Align2::LEFT_TOP, "✻", FontId::proportional(13.0), accent);
        painter.text(egui::pos2(left + 16.0, y), Align2::LEFT_TOP, "nictalope", FontId::proportional(12.0), muted);
        y += 26.0;
        painter.text(egui::pos2(left, y), Align2::LEFT_TOP, t("week.title"), FontId::proportional(26.0), text);
        y += 36.0;
        let range = match (w.days.first(), w.days.last()) {
            (Some(a), Some(b)) => format!("{} → {}", crate::metrics::day_label(a.0), crate::metrics::day_label(b.0)),
            _ => String::new(),
        };
        let who = match &w.model {
            Some(m) => format!("{range} · {m}"),
            None => range,
        };
        painter.text(egui::pos2(left, y), Align2::LEFT_TOP, who, FontId::proportional(14.0), accent);
        y += 30.0;

        // Four figures; tokens and cost say how they compare with the week before.
        let change = |now: f64, before: f64| -> Option<String> {
            (before > 0.0).then(|| {
                let pct = ((now - before) / before * 100.0).round();
                if pct >= 0.0 { format!("+{pct}%") } else { format!("−{}%", -pct) }
            })
        };
        let stats = [
            (t("share.tokens"), fmt_tokens(w.tokens.total()), change(w.tokens.total() as f64, w.prev_tokens as f64)),
            (t("share.cost"), share::fmt_cost(w.cost), change(w.cost, w.prev_cost)),
            (t("week.days"), format!("{}/7", w.active_days()), None),
            (t("week.hours"), w.hours.to_string(), None),
        ];
        let gap = 10.0;
        let bw = (rect.width() - 2.0 * pad - gap * 3.0) / 4.0;
        for (i, (label, value, delta)) in stats.iter().enumerate() {
            let r = Rect::from_min_size(egui::pos2(left + i as f32 * (bw + gap), y), vec2(bw, 58.0));
            painter.rect_filled(r, CornerRadius::same(8), surface);
            painter.text(r.left_top() + vec2(12.0, 9.0), Align2::LEFT_TOP, *label, FontId::proportional(11.0), muted);
            painter.text(r.left_top() + vec2(12.0, 26.0), Align2::LEFT_TOP, value, FontId::proportional(20.0), text);
            if let Some(d) = delta {
                painter.text(r.right_top() + vec2(-10.0, 9.0), Align2::RIGHT_TOP, d, FontId::proportional(11.0), accent);
            }
        }
        y += 58.0 + 16.0;

        // A bar per day (by cost when there is one, else by tokens), with the weekday under it.
        let by_cost = w.cost > 0.0;
        let value = |d: &(i64, crate::metrics::Tokens, f64)| if by_cost { d.2 } else { d.1.total() as f64 };
        let top = w.days.iter().map(value).fold(0.0, f64::max).max(f64::MIN_POSITIVE);
        let names: Vec<&str> = t("week.weekdays").split(' ').collect();
        let (chart_h, bar_w, bar_gap) = (62.0, 22.0, 8.0);
        for (i, d) in w.days.iter().enumerate() {
            let x = left + i as f32 * (bar_w + bar_gap);
            let h = ((value(d) / top) as f32 * chart_h).max(if value(d) > 0.0 { 3.0 } else { 1.0 });
            let bar = Rect::from_min_max(egui::pos2(x, y + chart_h - h), egui::pos2(x + bar_w, y + chart_h));
            let color = if value(d) > 0.0 { accent } else { surface };
            painter.rect_filled(bar, CornerRadius::same(3), color);
            let label = names.get(crate::metrics::weekday(d.0)).copied().unwrap_or("");
            painter.text(
                egui::pos2(x + bar_w / 2.0, y + chart_h + 4.0),
                Align2::CENTER_TOP,
                label,
                FontId::proportional(10.5),
                muted,
            );
        }

        // Top projects next to the chart; the pet in the corner.
        let px = left + 7.0 * (bar_w + bar_gap) + 18.0;
        let species = pet_name
            .and_then(|n| pet::resolve(&[n.to_string()], &self.cfg.pet.custom).into_iter().next())
            .or_else(|| pet::builtin("buho"));
        let mut list_right = rect.right() - pad;
        if let Some(sp) = &species {
            let scale = 6.0;
            let size = sp.size(scale);
            sp.paint_still(painter, rect.right_bottom() - size - vec2(pad, pad - 6.0), scale);
            list_right -= size.x + 16.0;
        }
        painter.text(egui::pos2(px, y), Align2::LEFT_TOP, t("week.projects"), FontId::proportional(11.0), muted);
        let chars = ((list_right - px) / 7.5).max(8.0) as usize;
        for (i, (name, tokens, cost)) in w.projects.iter().enumerate() {
            let row = y + 18.0 + i as f32 * 20.0;
            let figure = if *cost > 0.0 { share::fmt_cost(*cost) } else { fmt_tokens(*tokens) };
            let name = truncate(name, chars.saturating_sub(figure.len() + 2));
            painter.text(egui::pos2(px, row), Align2::LEFT_TOP, name, FontId::monospace(12.0), text);
            painter.text(egui::pos2(list_right, row), Align2::RIGHT_TOP, figure, FontId::monospace(12.0), muted);
        }
        painter.text(
            rect.left_bottom() + vec2(pad, -18.0),
            Align2::LEFT_BOTTOM,
            "github.com/Santiago1916/nictalope",
            FontId::proportional(10.5),
            muted,
        );
    }

    fn paint_card(&self, painter: &egui::Painter, rect: Rect, card: &Card) {
        let (bg, surface, text, muted, accent) = (self.ui.bg, self.ui.surface, self.ui.text, self.ui.muted, self.ui.accent);
        let pad = 28.0;
        let left = rect.left() + pad;
        painter.rect_filled(rect, 0.0, bg);
        painter.rect_filled(Rect::from_min_size(rect.min, vec2(rect.width(), 4.0)), 0.0, accent);
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0, surface), egui::StrokeKind::Inside);

        // Marca, nombre de la sesión y agente · modelo.
        let mut y = rect.top() + 22.0;
        painter.text(egui::pos2(left, y), Align2::LEFT_TOP, "✻", FontId::proportional(13.0), accent);
        painter.text(egui::pos2(left + 16.0, y), Align2::LEFT_TOP, "nictalope", FontId::proportional(12.0), muted);
        y += 26.0;
        let name = truncate(&card.name, ((rect.width() - 2.0 * pad) / 14.0) as usize);
        painter.text(egui::pos2(left, y), Align2::LEFT_TOP, name, FontId::proportional(26.0), text);
        y += 36.0;
        let who = match &card.model {
            Some(m) => format!("{} · {m}", card.agent),
            None => card.agent.clone(),
        };
        painter.text(egui::pos2(left, y), Align2::LEFT_TOP, who, FontId::proportional(14.0), accent);
        y += 30.0;

        // Cifras en cuatro cajas.
        let dash = || "—".to_string();
        let stats = [
            (t("share.duration"), share::fmt_duration(card.duration)),
            (t("share.tokens"), card.tokens.map(fmt_tokens).unwrap_or_else(dash)),
            (t("share.cost"), card.cost.map(share::fmt_cost).unwrap_or_else(dash)),
            (t("share.files"), card.files.len().to_string()),
        ];
        let gap = 10.0;
        let w = (rect.width() - 2.0 * pad - gap * 3.0) / 4.0;
        for (i, (label, value)) in stats.iter().enumerate() {
            let r = Rect::from_min_size(egui::pos2(left + i as f32 * (w + gap), y), vec2(w, 58.0));
            painter.rect_filled(r, CornerRadius::same(8), surface);
            painter.text(r.left_top() + vec2(12.0, 9.0), Align2::LEFT_TOP, *label, FontId::proportional(11.0), muted);
            painter.text(r.left_top() + vec2(12.0, 26.0), Align2::LEFT_TOP, value, FontId::proportional(20.0), text);
        }
        y += 58.0 + 18.0;

        // Mascota abajo a la derecha; los archivos ocupan el resto del ancho.
        let species = card
            .pet
            .as_deref()
            .and_then(|n| pet::resolve(&[n.to_string()], &self.cfg.pet.custom).into_iter().next())
            .or_else(|| pet::builtin("buho"));
        let mut files_w = rect.width() - 2.0 * pad;
        if let Some(sp) = &species {
            let scale = 6.0;
            let size = sp.size(scale);
            let origin = rect.right_bottom() - size - vec2(pad, pad - 6.0);
            sp.paint_still(painter, origin, scale);
            files_w -= size.x + 16.0;
        }
        painter.text(egui::pos2(left, y), Align2::LEFT_TOP, t("share.files_title"), FontId::proportional(11.0), muted);
        y += 18.0;
        let list = if card.files.is_empty() {
            t("share.no_files").to_string()
        } else {
            let (shown, rest) = share::shown_files(&card.files, 8);
            let mut s = shown.join("  ·  ");
            if rest > 0 {
                s = format!("{s}  ·  {}", tf("share.more", &[("n", &rest.to_string())]));
            }
            s
        };
        let mut job = egui::text::LayoutJob::single_section(list, egui::TextFormat::simple(FontId::monospace(12.0), text));
        job.wrap = egui::text::TextWrapping { max_width: files_w, max_rows: 3, ..Default::default() };
        let galley = painter.layout_job(job);
        painter.galley(egui::pos2(left, y), galley, text);

        painter.text(
            rect.left_bottom() + vec2(pad, -18.0),
            Align2::LEFT_BOTTOM,
            "github.com/Santiago1916/nictalope",
            FontId::proportional(10.5),
            muted,
        );
    }
}
