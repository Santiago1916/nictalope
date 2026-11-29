//! Grabar un panel en asciicast y la tarjeta PNG para compartir una sesión de agente.

use super::*;
use crate::record::{Header, Recorder};
use crate::share::{self, Card, Job};

/// Rojo del punto de grabación (igual en todos los temas: es la convención).
pub(super) const REC_RED: Color32 = Color32::from_rgb(235, 72, 72);
/// Tamaño de la tarjeta en puntos (1200×630 px en pantallas retina, el tamaño de las vistas previas).
const CARD: Vec2 = vec2(600.0, 315.0);

/// Acciones extra de los menús de un panel (se aplican después de dibujar).
#[derive(Clone, Copy, Debug)]
pub(super) enum PaneExtra {
    Record(PaneId),
    Share(PaneId),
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
        painter.circle_filled(center, radius, REC_RED.gamma_multiply(k));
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
    }

    pub(super) fn apply_pane_extra(&mut self, e: PaneExtra) {
        match e {
            PaneExtra::Record(id) => self.toggle_recording(id),
            PaneExtra::Share(id) => self.share_session(id),
        }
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
            tokens: claude.map(|c| c.total_tokens).filter(|n| *n > 0),
            cost: hook.and_then(|h| h.quota.cost_usd),
            files: hook.map(|h| share::file_names(&h.files)).unwrap_or_default(),
            pet: self.pets.first().map(|p| p.species.name.clone()),
        };
        self.share = Some(Job::new(card));
    }

    /// Pinta la tarjeta encima de todo, pide la captura y avisa dónde quedó.
    pub(super) fn share_ui(&mut self, ui: &mut egui::Ui) {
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
        self.paint_card(&painter, rect, &job.card);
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
