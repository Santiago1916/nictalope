//! El modo revisión: la lista de archivos que cambiaron y su diff, con comentarios por línea que
//! se le mandan al agente del panel como un prompt.

use super::*;
use crate::review::{self, Comment, FileStatus, LineKind, Review};

impl App {
    /// Abre la revisión del panel `id`: la base es el commit de cuando arrancó su sesión (si sigue
    /// en el mismo repo); si no, lo que no está commiteado contra `HEAD`.
    pub(super) fn open_review(&mut self, id: PaneId) {
        let Some(p) = self.panes.get(&id) else { return };
        let hook = p.hook.as_ref();
        let agent_files = hook.map(|h| h.files.clone()).unwrap_or_default();
        let session = hook.and_then(|h| h.base.clone());
        let here = self.procs.get(&id).and_then(|x| x.cwd.as_deref()).and_then(review::repo_root);
        let (root, base) = match (session, here) {
            (Some((r, b)), Some(h)) if r == h => (r, b),
            (_, Some(h)) => {
                let b = review::head(&h);
                (h, b)
            }
            (Some((r, b)), None) => (r, b),
            (None, None) => {
                self.toast(t("review.no_repo"));
                return;
            }
        };
        match Review::open(id, root, base, agent_files) {
            Ok(r) if r.files.is_empty() => self.toast(t("review.empty")),
            Ok(mut r) => {
                self.reader = None;
                if let Some((pane, comments)) = self.review_kept.take() {
                    if pane == id {
                        r.comments = comments;
                    } else {
                        self.review_kept = Some((pane, comments));
                    }
                }
                self.hints = None;
                self.term_search.close();
                self.review = Some(r);
            }
            Err(e) => self.toast(tf("review.error", &[("e", &e)])),
        }
    }

    /// Manda los comentarios al agente: se pegan como un solo bloque y el Enter va aparte.
    pub(super) fn send_review(&mut self, r: &mut Review) {
        if r.comments.is_empty() {
            return;
        }
        let text = review::prompt(&r.comments, t("review.intro"), t("review.removed"));
        let name = self.display_name(r.pane);
        // Trae un secreto: se manda al confirmar; los comentarios siguen aquí por si se cancela.
        if self.hold_send(vec![r.pane], &text, None) {
            return;
        }
        if let Some(p) = self.panes.get_mut(&r.pane) {
            p.paste(&text);
            self.orch.outbox.enter_at(r.pane, Instant::now() + crate::orchestrate::ENTER_DELAY);
            r.comments.clear();
            self.toast(tf("review.sent", &[("agent", &name)]));
        }
    }

    pub(super) fn review_ui(&mut self, ui: &mut egui::Ui) {
        let Some(mut r) = self.review.take() else { return };
        if !self.panes.contains_key(&r.pane) {
            return;
        }
        let name = self.display_name(r.pane);
        let (mut close, mut send, mut copy, mut reload) = (false, false, false, false);
        let mut open_line: Option<(String, Option<u32>)> = None;
        // Línea que se le pone a Claude como @archivo#L (si está conectado a nictalope).
        let mut mention: Option<(String, Option<u32>)> = None;
        let can_mention = self.ide.connected(r.pane) || !self.ide.recent.is_empty();
        let c = &self.ui;
        let (text, muted, accent, surface, bg) = (c.text, c.muted, c.accent, c.surface, c.bg);
        let radius = CornerRadius::same(self.cfg.ui.corner_radius);

        egui::Panel::top("review-head")
            .exact_size(40.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(bg).inner_margin(Margin::symmetric(14, 8)))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(RichText::new(tf("review.title", &[("agent", &name)])).size(14.0).strong().color(text));
                    ui.label(RichText::new(tf("review.since", &[("base", r.short_base())])).size(11.5).monospace().color(muted))
                        .on_hover_text(format!("{}\n{}", t("review.since_hint"), short_path(&r.root)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(RichText::new("✕").size(13.0)).on_hover_text(t("review.close")).clicked() {
                            close = true;
                        }
                        if ui.button(RichText::new("↻").size(13.0)).on_hover_text(t("review.reload")).clicked() {
                            reload = true;
                        }
                        if r.files.iter().any(|f| f.by_agent) && r.files.iter().any(|f| !f.by_agent) {
                            let before = r.only_agent;
                            ui.checkbox(&mut r.only_agent, RichText::new(t("review.only_agent")).size(11.5).color(muted));
                            if before != r.only_agent {
                                r.selected = r.visible().first().copied().unwrap_or(0);
                                r.scroll_to_top = true;
                            }
                        }
                    });
                });
            });

        egui::Panel::bottom("review-foot")
            .exact_size(40.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(bg).inner_margin(Margin::symmetric(14, 7)))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(RichText::new(t("review.hint")).size(11.0).color(muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let n = r.comments.len();
                        let send_btn =
                            egui::Button::new(RichText::new(t("review.send")).size(12.5).color(if n > 0 { bg } else { muted }))
                                .fill(if n > 0 { accent } else { surface });
                        if ui.add_enabled(n > 0, send_btn).clicked() {
                            send = true;
                        }
                        if ui.add_enabled(n > 0, egui::Button::new(RichText::new(t("review.copy")).size(12.0))).clicked() {
                            copy = true;
                        }
                        if n > 0 {
                            ui.label(RichText::new(tf("review.count", &[("n", &n.to_string())])).size(11.5).color(text));
                        }
                    });
                });
            });

        // Lista de archivos.
        let visible = r.visible();
        // Si no se sabe qué tocó el agente (no es Claude), ninguno se ve apagado.
        let any_agent = r.files.iter().any(|f| f.by_agent);
        egui::Panel::left("review-files")
            .resizable(true)
            .default_size(260.0)
            .size_range(160.0..=480.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(bg).inner_margin(Margin::symmetric(8, 4)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("review-files").auto_shrink([false, false]).show(ui, |ui| {
                    for &i in &visible {
                        let f = &r.files[i];
                        let selected = i == r.selected;
                        let notes = r.comments.iter().filter(|c| c.file == f.path).count();
                        let resp = self.diff_file_row(ui, f, selected, !(f.by_agent || !any_agent), notes);
                        if resp.clicked() && !selected {
                            r.selected = i;
                            r.draft = None;
                            r.scroll_to_top = true;
                        }
                    }
                });
            });

        // El diff del archivo elegido.
        let m = self.diff_metrics(ui);
        let (cw, row_h, gutter) = (m.cw, m.row_h, m.gutter);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(self.theme.bg)).show(ui, |ui| {
            let Some(fi) = visible.contains(&r.selected).then_some(r.selected).or(visible.first().copied()) else {
                ui.centered_and_justified(|ui| ui.label(RichText::new(t("review.empty")).color(muted)));
                return;
            };
            r.selected = fi;
            let f = r.files[fi].clone();
            let mut area = egui::ScrollArea::both().id_salt(("review-diff", fi)).auto_shrink([false, false]);
            if std::mem::take(&mut r.scroll_to_top) {
                area = area.vertical_scroll_offset(0.0);
            }
            area.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if let FileStatus::Renamed(from) = &f.status {
                    ui.label(RichText::new(tf("review.renamed", &[("from", from)])).size(11.0).color(muted));
                }
                if f.binary {
                    ui.add_space(20.0);
                    ui.label(RichText::new(t("review.binary")).color(muted));
                    return;
                }
                let longest = f.lines.iter().map(|l| l.text.chars().count()).max().unwrap_or(0);
                let width = (gutter + cw * (longest as f32 + 4.0)).max(ui.available_width());
                for (li, l) in f.lines.iter().enumerate() {
                    let (rect, resp) = ui.allocate_exact_size(vec2(width, row_h), Sense::click());
                    if !ui.is_rect_visible(rect) && r.draft.as_ref().is_none_or(|d| d.1 != li) {
                        // Fuera de la vista: no se pinta, pero los comentarios se siguen mostrando abajo.
                        self.review_notes(ui, &mut r, &f.path, l, width);
                        continue;
                    }
                    let commented = r.comments.iter().any(|c| c.is_on(&f.path, l));
                    let hot = resp.hovered() && l.kind != LineKind::Hunk;
                    let marked = commented || r.draft.as_ref().is_some_and(|d| d.0 == fi && d.1 == li);
                    self.diff_line(ui.painter(), rect, l, &m, hot, marked);
                    if hot {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    if resp.double_clicked() && l.kind != LineKind::Hunk && f.status != FileStatus::Deleted {
                        open_line = Some((f.path.clone(), l.new.or(l.old)));
                        r.draft = None;
                    } else if resp.clicked() && l.kind != LineKind::Hunk {
                        r.draft = Some((fi, li, String::new()));
                    }
                    self.review_notes(ui, &mut r, &f.path, l, width);
                    // El comentario que se está escribiendo, justo debajo de su línea.
                    if r.draft.as_ref().is_some_and(|d| d.0 == fi && d.1 == li) {
                        let mut done = None;
                        egui::Frame::new()
                            .fill(surface)
                            .corner_radius(radius)
                            .inner_margin(Margin::same(8))
                            .outer_margin(Margin { left: gutter.min(120.0) as i8, right: 12, top: 4, bottom: 6 })
                            .show(ui, |ui| {
                                ui.set_max_width(560.0);
                                let d = r.draft.as_mut().expect("draft");
                                let edit = ui.add(
                                    egui::TextEdit::multiline(&mut d.2)
                                        .id(Id::unique("review-draft"))
                                        .hint_text(t("review.comment_hint"))
                                        .desired_rows(2)
                                        .desired_width(540.0),
                                );
                                if !edit.has_focus() && !edit.lost_focus() {
                                    edit.request_focus();
                                }
                                let submit = edit.has_focus()
                                    && ui.input(|i| i.key_pressed(Key::Enter) && (i.modifiers.command || i.modifiers.ctrl));
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    let ok = ui
                                        .add(egui::Button::new(RichText::new(t("review.add")).size(12.0).color(bg)).fill(accent));
                                    if ok.clicked() || submit {
                                        done = Some(true);
                                    }
                                    if ui.button(RichText::new(t("review.cancel")).size(12.0)).clicked() {
                                        done = Some(false);
                                    }
                                    if can_mention
                                        && ui
                                            .button(RichText::new(t("ide.mention")).size(12.0))
                                            .on_hover_text(t("ide.mention_hint"))
                                            .clicked()
                                    {
                                        mention = Some((f.path.clone(), l.new.or(l.old)));
                                        done = Some(false);
                                    }
                                });
                            });
                        match done {
                            Some(true) => {
                                let d = r.draft.take().expect("draft");
                                if !d.2.trim().is_empty() {
                                    let removed = l.kind == LineKind::Removed;
                                    r.comments.push(Comment {
                                        file: f.path.clone(),
                                        line: if removed { l.old } else { l.new }.unwrap_or(0),
                                        removed,
                                        code: l.text.clone(),
                                        text: d.2.trim().to_string(),
                                    });
                                }
                            }
                            Some(false) => r.draft = None,
                            None => {}
                        }
                    }
                }
                if f.truncated {
                    ui.add_space(8.0);
                    ui.label(RichText::new(t("review.truncated")).size(11.0).color(muted));
                }
                ui.add_space(24.0);
            });
        });

        if let Some((file, line)) = open_line {
            let path = r.root.join(&file);
            platform::open_at(&path, line, None, self.cfg.terminal.editor.as_deref());
        }
        if let Some((file, line)) = mention {
            self.ide_mention(r.pane, &r.root.join(&file), line);
        }
        if reload && let Err(e) = r.reload() {
            self.toast(tf("review.error", &[("e", &e)]));
        }
        if copy {
            // Con un secreto adentro (líneas quitadas del diff, por ejemplo), la guardia pregunta antes.
            if self.copy_guarded(review::prompt(&r.comments, t("review.intro"), t("review.removed"))) {
                self.toast(t("review.copied"));
            }
        }
        if send {
            self.send_review(&mut r);
            close = true;
        }
        if close {
            // Los comentarios sin mandar se conservan si se vuelve a abrir el mismo panel.
            let pane = r.pane;
            self.review_kept = (!r.comments.is_empty()).then_some((pane, r.comments));
            if self.tabs.iter().any(|tab| leaves(&tab.root).contains(&pane)) {
                self.focus_pane(pane);
            }
        } else {
            self.review = Some(r);
        }
    }

    /// Medidas del diff (las comparte la comparación de intentos).
    pub(super) fn diff_metrics(&self, ui: &egui::Ui) -> DiffMetrics {
        let mono = FontId::monospace((self.font_size - 1.0).clamp(9.0, 22.0));
        let (cw, row_h) = ui.ctx().fonts_mut(|f| (f.glyph_width(&mono, 'M'), f.row_height(&mono)));
        DiffMetrics { mono, cw, row_h: (row_h + 3.0).round(), gutter: cw * 10.0 + 12.0 }
    }

    /// Una fila de la lista de archivos: nombre, carpeta, +/− y los comentarios que tiene.
    pub(super) fn diff_file_row(
        &self,
        ui: &mut egui::Ui,
        f: &review::FileDiff,
        selected: bool,
        dim: bool,
        notes: usize,
    ) -> egui::Response {
        let c = &self.ui;
        let (text, muted, accent, surface) = (c.text, c.muted, c.accent, c.surface);
        let (green, red) = (self.theme.ansi[2], self.theme.ansi[1]);
        let radius = CornerRadius::same(self.cfg.ui.corner_radius);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
        let painter = ui.painter();
        if selected || resp.hovered() {
            painter.rect_filled(rect, radius, if selected { surface } else { surface.gamma_multiply(0.5) });
        }
        if selected {
            let bar = Rect::from_min_size(rect.left_top() + vec2(0.0, 7.0), vec2(2.0, 22.0));
            painter.rect_filled(bar, CornerRadius::same(1), accent);
        }
        let path = std::path::Path::new(&f.path);
        let file = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or(f.path.clone());
        let dir = path.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        let mark = match f.status {
            FileStatus::Added => "+ ",
            FileStatus::Deleted => "− ",
            FileStatus::Renamed(_) => "→ ",
            FileStatus::Modified => "",
        };
        let max = ((rect.width() - 80.0) / 6.8).max(6.0) as usize;
        painter.text(
            rect.left_top() + vec2(10.0, 5.0),
            Align2::LEFT_TOP,
            truncate(&format!("{mark}{file}"), max),
            FontId::proportional(12.5),
            if dim { muted } else { text },
        );
        painter.text(
            rect.left_top() + vec2(10.0, 21.0),
            Align2::LEFT_TOP,
            truncate(&dir, max + 6),
            FontId::proportional(10.0),
            muted,
        );
        let counts = if f.binary { "bin".to_string() } else { format!("+{} −{}", f.added, f.removed) };
        let g = painter.text(
            rect.right_top() + vec2(-8.0, 5.0),
            Align2::RIGHT_TOP,
            counts,
            FontId::monospace(10.5),
            if f.added >= f.removed { green } else { red },
        );
        if notes > 0 {
            painter.text(
                g.right_bottom() + vec2(0.0, 2.0),
                Align2::RIGHT_TOP,
                format!("✎ {notes}"),
                FontId::proportional(10.0),
                accent,
            );
        }
        if f.by_agent {
            painter.circle_filled(rect.left_top() + vec2(5.0, 12.0), 2.0, accent);
        }
        resp.on_hover_text(&f.path)
    }

    /// Una línea del diff: fondo según el tipo, números viejo y nuevo, signo y texto.
    pub(super) fn diff_line(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        l: &review::Line,
        m: &DiffMetrics,
        hot: bool,
        marked: bool,
    ) {
        let (muted, accent, surface) = (self.ui.muted, self.ui.accent, self.ui.surface);
        let (green, red) = (self.theme.ansi[2], self.theme.ansi[1]);
        let (mono, cw) = (&m.mono, m.cw);
        let (fill, sign, color) = match l.kind {
            LineKind::Added => (green.gamma_multiply(0.16), "+", self.theme.fg),
            LineKind::Removed => (red.gamma_multiply(0.16), "−", self.theme.fg),
            LineKind::Hunk => (surface.gamma_multiply(0.6), "", muted),
            LineKind::Context => (Color32::TRANSPARENT, "", self.theme.fg.gamma_multiply(0.8)),
        };
        painter.rect_filled(rect, 0.0, if hot { fill.gamma_multiply(1.8).max_alpha(accent, 0.10) } else { fill });
        if marked {
            painter.rect_filled(Rect::from_min_size(rect.left_top(), vec2(3.0, m.row_h)), 0.0, accent);
        }
        let y = rect.center().y;
        let num = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
        if l.kind != LineKind::Hunk {
            let faint = muted.gamma_multiply(0.7);
            painter.text(egui::pos2(rect.left() + cw * 4.5, y), Align2::RIGHT_CENTER, num(l.old), mono.clone(), faint);
            painter.text(egui::pos2(rect.left() + cw * 9.0, y), Align2::RIGHT_CENTER, num(l.new), mono.clone(), faint);
            let sign_c = if l.kind == LineKind::Added { green } else { red };
            painter.text(egui::pos2(rect.left() + cw * 9.6, y), Align2::LEFT_CENTER, sign, mono.clone(), sign_c);
        }
        let shown = if l.kind == LineKind::Hunk { l.text.clone() } else { l.text.replace('\t', "    ") };
        painter.text(egui::pos2(rect.left() + m.gutter, y), Align2::LEFT_CENTER, shown, mono.clone(), color);
    }

    /// Los comentarios ya hechos sobre la línea `l`, cada uno con su ✕.
    fn review_notes(&self, ui: &mut egui::Ui, r: &mut Review, file: &str, l: &review::Line, width: f32) {
        let mut drop = None;
        for (ci, c) in r.comments.iter().enumerate().filter(|(_, c)| c.is_on(file, l)) {
            egui::Frame::new()
                .fill(self.ui.surface)
                .corner_radius(CornerRadius::same(self.cfg.ui.corner_radius))
                .inner_margin(Margin::symmetric(10, 6))
                .outer_margin(Margin { left: 40, right: 12, top: 3, bottom: 4 })
                .show(ui, |ui| {
                    ui.set_max_width((width - 60.0).min(620.0));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("✎").color(self.ui.accent));
                        ui.label(RichText::new(&c.text).size(12.5).color(self.ui.text));
                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                            if ui.small_button("✕").accessible_name(t("a11y.close")).clicked() {
                                drop = Some(ci);
                            }
                        });
                    });
                });
        }
        if let Some(ci) = drop {
            r.comments.remove(ci);
        }
    }
}

/// Medidas de una línea de diff con la fuente actual.
pub(super) struct DiffMetrics {
    pub(super) mono: FontId,
    pub(super) cw: f32,
    pub(super) row_h: f32,
    pub(super) gutter: f32,
}

trait MaxAlpha {
    fn max_alpha(self, tint: Color32, a: f32) -> Color32;
}

impl MaxAlpha for Color32 {
    /// Si el fondo es transparente (líneas de contexto), el hover usa un tinte del acento.
    fn max_alpha(self, tint: Color32, a: f32) -> Color32 {
        if self.a() == 0 { tint.gamma_multiply(a) } else { self }
    }
}
