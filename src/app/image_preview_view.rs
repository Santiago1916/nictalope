//! Miniaturas de las imágenes pegadas junto a su marcador (`[Image #1]`). La lógica está en pasted_images.rs.
//!
//! Camino de una imagen hasta el agente:
//! - ⌃V (macOS): la tecla va al agente (Claude Code y Codex leen el portapapeles ellos mismos) y
//!   nictalope, a la vez, lee la imagen del portapapeles y guarda su copia.
//! - ⌘V con solo una imagen en el portapapeles (y Ctrl+V en Linux/Windows): egui la entrega como
//!   `PasteImage`. Si el panel tiene un agente se le manda ⌃V para que la lea él; nictalope guarda la copia.
//! - Archivos soltados sobre el panel: se pega su ruta (el agente la convierte en `[Image #N]`) y
//!   nictalope copia los que son imágenes.

use super::*;
use crate::pasted_images::{self as pi, Loaded, Marker, Pasted, Shot};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};

/// De dónde sale la imagen que se registra.
pub(super) enum ImageSource {
    /// Leerla del portapapeles (⌃V: el agente también la lee).
    Clipboard,
    /// La que trajo el evento de pegar.
    Pasted(Arc<egui::ColorImage>),
    /// Un archivo soltado sobre el panel.
    File(PathBuf),
}

struct Done {
    pane: PaneId,
    generation: u64,
    idx: usize,
    result: Option<Loaded>,
}

struct PaneImages {
    store: Pasted,
    dir: PathBuf,
    /// Texturas activas por imagen: acotadas por LRU/inactividad y recargables desde el PNG en disco.
    tex: HashMap<usize, egui::TextureHandle>,
}

#[derive(Default)]
pub(super) struct Images {
    panes: HashMap<PaneId, PaneImages>,
    chan: Option<(Sender<Done>, Receiver<Done>)>,
    cleaned: bool,
    /// NICTALOPE_DEMO_PASTE_IMAGE: cuántas ya se pegaron.
    dev_done: usize,
}

/// Las filas visibles de un panel (un carácter por celda) y si el scroll está en el fondo (`display_offset == 0`).
fn screen_rows(p: &Pane) -> (Vec<String>, bool) {
    let term = p.term.lock();
    let grid = term.grid();
    let (rows, cols) = (term.screen_lines(), term.columns());
    let offset = grid.display_offset();
    let lines = (0..rows)
        .map(|vl| {
            let row = &grid[Line(vl as i32 - offset as i32)];
            (0..cols).map(|c| row[Column(c)].c).collect()
        })
        .collect();
    (lines, offset == 0)
}

fn ensure_tex(ctx: &egui::Context, st: &mut PaneImages, id: PaneId, idx: usize, now: Instant) -> Option<egui::TextureId> {
    if let Some(tex) = st.tex.get(&idx) {
        st.store.touch(idx, now);
        return Some(tex.id());
    }
    let t = st.store.ensure_thumb(idx, now)?;
    let img = egui::ColorImage::from_rgba_unmultiplied([t.w, t.h], &t.rgba);
    let handle = ctx.load_texture(format!("pasted-{id}-{idx}"), img, egui::TextureOptions::LINEAR);
    let tid = handle.id();
    st.tex.insert(idx, handle);
    st.store.release_rgba(idx);
    Some(tid)
}

#[allow(clippy::too_many_arguments)]
fn interact_thumb(
    ui: &mut egui::Ui,
    hit: Rect,
    id: Id,
    extra_hover: bool,
    n: &str,
    tex_id: egui::TextureId,
    thumb_size: (usize, usize),
    orig_size: (u32, u32),
    path: Option<&PathBuf>,
) -> Option<PathBuf> {
    let label = tf("images.alt", &[("n", n)]);
    let resp = ui.interact(hit, id, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(Role::Button, true, &label));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(if path.is_some() { CursorIcon::PointingHand } else { CursorIcon::Default });
    }
    if resp.hovered() || extra_hover {
        let (w, h) = (orig_size.0.to_string(), orig_size.1.to_string());
        let caption = if path.is_some() {
            tf("images.tip", &[("w", &w), ("h", &h)])
        } else {
            tf("images.too_big", &[("w", &w), ("h", &h)])
        };
        let big = fit_size(vec2(thumb_size.0 as f32, thumb_size.1 as f32), vec2(360.0, 260.0));
        resp.show_tooltip_ui(|ui| {
            ui.label(RichText::new(&label).strong());
            ui.image((tex_id, big));
            ui.label(RichText::new(caption).weak());
        });
    }
    if resp.clicked() { path.cloned() } else { None }
}

fn session_key(p: &Pane) -> String {
    p.session_id.clone().unwrap_or_else(|| {
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        format!("panel-{}-{ms}", p.id)
    })
}

/// El trabajo pesado (leer el portapapeles, codificar el PNG, achicar) va en otro hilo.
fn load(dir: &std::path::Path, src: ImageSource) -> Option<Loaded> {
    match src {
        ImageSource::Clipboard => {
            let img = arboard::Clipboard::new().ok()?.get_image().ok()?;
            pi::save_rgba(dir, img.width, img.height, &img.bytes)
        }
        ImageSource::Pasted(img) => {
            let rgba: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
            pi::save_rgba(dir, img.width(), img.height(), &rgba)
        }
        ImageSource::File(path) => pi::save_file(dir, &path),
    }
}

impl App {
    /// ¿Vale la pena guardar las imágenes de este panel? Solo si hay vistas previas o tira inferior activas
    /// y corre un agente (o el modo demo de pegado está activo).
    fn images_wanted(&self, id: PaneId) -> bool {
        static DEMO_PASTE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let demo =
            self.dev.started.is_some() && *DEMO_PASTE.get_or_init(|| std::env::var_os("NICTALOPE_DEMO_PASTE_IMAGE").is_some());
        (self.cfg.terminal.image_previews || self.cfg.terminal.image_strip)
            && (self.procs.get(&id).and_then(|x| x.agent).is_some()
                || self.panes.get(&id).is_some_and(|p| p.hook.is_some())
                || demo)
    }

    /// Alto reservado al pie del panel mientras tenga imágenes pegadas sin enviar en el prompt.
    pub(super) fn image_strip_height(&self, id: PaneId) -> f32 {
        if !self.cfg.terminal.image_strip {
            return 0.0;
        }
        if self.images.panes.get(&id).is_some_and(|st| st.store.has_unsubmitted()) {
            (self.cell.y * 2.0 + 10.0).clamp(32.0, 48.0)
        } else {
            0.0
        }
    }

    /// El turno se envió (o se canceló): limpia las imágenes pendientes de envío de ese panel.
    pub(super) fn images_submitted(&mut self, id: PaneId) {
        if let Some(st) = self.images.panes.get_mut(&id) {
            st.store.submit();
        }
    }

    /// Se pegó (o se soltó) una imagen en el panel: se guarda su copia y queda esperando su marcador.
    pub(super) fn image_pasted(&mut self, id: PaneId, src: ImageSource) {
        if !self.images_wanted(id) {
            return;
        }
        let Some(p) = self.panes.get(&id) else { return };
        // El número más alto que ya se ve: el marcador de esta imagen tendrá uno mayor.
        let (rows, _) = screen_rows(p);
        let visible_max = rows.iter().flat_map(|r| pi::find_markers(r)).filter_map(|m| m.number).max().unwrap_or(0);
        let key = session_key(p);
        let session = p.session_id.clone();
        let base = pi::base_dir(&crate::paths::data_dir());
        let st = self.images.panes.entry(id).or_insert_with(|| PaneImages {
            store: Pasted::new(session),
            dir: pi::session_dir(&base, &key),
            tex: HashMap::new(),
        });
        let idx = st.store.begin(visible_max, Instant::now());
        let (generation, dir) = (st.store.generation, st.dir.clone());
        if !self.images.cleaned {
            self.images.cleaned = true;
            let keep = dir.clone();
            std::thread::spawn(move || pi::cleanup(&base, std::time::SystemTime::now(), Some(&keep)));
        }
        let tx = self.images.chan.get_or_insert_with(mpsc::channel).0.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let result = load(&dir, src);
            let _ = tx.send(Done { pane: id, generation, idx, result });
            ctx.request_repaint();
        });
    }

    /// Archivos soltados sobre el panel: se registran los que son imágenes.
    pub(super) fn images_dropped(&mut self, id: PaneId, paths: &[PathBuf]) {
        for path in paths.iter().filter(|p| pi::is_image_path(p)) {
            self.image_pasted(id, ImageSource::File(path.clone()));
        }
    }

    /// SessionStart del agente: si es otra conversación (o `/clear`), la numeración vuelve a empezar.
    pub(super) fn images_session(&mut self, id: PaneId, session: Option<&str>, source: Option<&str>) {
        let Some(st) = self.images.panes.get_mut(&id) else { return };
        let changed = match (&st.store.session, session) {
            (Some(old), Some(new)) => old != new,
            _ => false,
        };
        if changed || source == Some("clear") {
            st.store.reset(session.map(str::to_string));
            st.tex.clear();
            if let Some(s) = session {
                st.dir = pi::session_dir(&pi::base_dir(&crate::paths::data_dir()), s);
            }
        } else if st.store.session.is_none() {
            st.store.session = session.map(str::to_string);
        }
    }

    /// Al cerrar el panel se sueltan sus texturas (las copias en disco quedan hasta la limpieza).
    pub(super) fn images_forget(&mut self, id: PaneId) {
        self.images.panes.remove(&id);
    }

    pub(super) fn images_drain(&mut self) {
        let Some((_, rx)) = &self.images.chan else { return };
        for d in rx.try_iter().collect::<Vec<_>>() {
            if let Some(st) = self.images.panes.get_mut(&d.pane)
                && st.store.generation == d.generation
            {
                st.store.finish(d.idx, d.result);
            }
        }
    }

    /// Dibuja las miniaturas junto a cada marcador visible (`image_previews`) y la tira inferior
    /// de imágenes sin enviar (`image_strip`), ambas con el mismo tooltip ampliado y clic para abrir.
    pub(super) fn paint_pasted_images(&mut self, ui: &mut egui::Ui, panes: &[(PaneId, Rect, Rect)]) {
        self.images_dev();
        self.images_drain();
        if self.images.panes.is_empty() {
            return;
        }
        let show_previews = self.cfg.terminal.image_previews;
        let show_strip = self.cfg.terminal.image_strip;
        let now = Instant::now();
        let mut open = None;
        if show_previews || show_strip {
            let (cell, accent, bg, surface, text_col, muted) =
                (self.cell, self.ui.accent, self.theme.bg, self.ui.surface, self.ui.text, self.ui.muted);
            let strip_target_h = (cell.y * 2.0 + 10.0).clamp(32.0, 48.0);
            let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            for (id, full_rect, inner) in panes {
                let Some(st) = self.images.panes.get_mut(id) else { continue };
                // Sin imágenes registradas no se mira la pantalla.
                if st.store.is_empty() {
                    continue;
                }
                let Some(p) = self.panes.get(id) else { continue };
                let (rows, at_bottom) = screen_rows(p);
                let mut found: Vec<(usize, Marker)> = Vec::new();
                for (vl, row) in rows.iter().enumerate() {
                    found.extend(st.store.markers(row).iter().map(|m| (vl, m.clone())));
                }
                let all: Vec<Marker> = found.iter().map(|(_, m)| m.clone()).collect();
                let had_strip = st.store.has_unsubmitted();
                st.store.bind_at(&all, at_bottom, now);
                if had_strip != st.store.has_unsubmitted() {
                    ui.ctx().request_repaint();
                }
                // Mientras espera su marcador (o que venza), se vuelve a mirar aunque la pantalla no cambie.
                if st.store.pending() > 0 {
                    ui.ctx().request_repaint_after(Duration::from_millis(500));
                }

                let strip_items = if show_strip { st.store.unsubmitted().to_vec() } else { Vec::new() };
                let strip_ready =
                    strip_items.iter().filter(|u| matches!(st.store.shots.get(u.idx), Some(Shot::Ready(_)))).count();

                if show_previews {
                    let strip_ids: Vec<usize> = strip_items.iter().map(|u| u.idx).collect();
                    let resolved: Vec<(usize, Marker, usize)> =
                        found.into_iter().filter_map(|(vl, m)| st.store.shot_for(&m).map(|idx| (vl, m, idx))).collect();
                    let mut groups = pi::group_inline_markers(resolved, &strip_ids);
                    let inline_cap = pi::MAX_CACHED_PER_PANE.saturating_sub(strip_ready).clamp(2, pi::MAX_CACHED_PER_PANE);
                    if groups.len() > inline_cap {
                        groups.drain(..groups.len() - inline_cap);
                    }
                    let painter = ui.painter_at(*inner);
                    for g in groups {
                        let idx = g.idx;
                        let Some(tex_id) = ensure_tex(ui.ctx(), st, *id, idx, now) else { continue };
                        let Some(Shot::Ready(l)) = st.store.shots.get(idx) else { continue };
                        let (tw_px, th_px) = l.thumb_size;
                        let orig_size = l.size;
                        let path = l.path.clone();

                        // Subraya todas las apariciones del grupo (`❯ [Image #2]` y `⎿ [Image #2]`) y activa
                        // el tooltip ampliado al pasar por cualquiera de ellas.
                        let mut any_marker_hovered = false;
                        let mut primary_rect = Rect::NOTHING;
                        for (i, (vl, cols)) in g.spans.iter().enumerate() {
                            let r_top = inner.top() + *vl as f32 * cell.y;
                            let mr = Rect::from_min_size(
                                egui::pos2(inner.left() + cols.start as f32 * cell.x, r_top),
                                vec2(cols.len() as f32 * cell.x, cell.y),
                            );
                            if i == 0 {
                                primary_rect = mr;
                            }
                            painter.line_segment(
                                [mr.left_bottom() - vec2(0.0, 1.0), mr.right_bottom() - vec2(0.0, 1.0)],
                                Stroke::new(1.0, accent.gamma_multiply(0.7)),
                            );
                            if ui.rect_contains_pointer(mr) {
                                any_marker_hovered = true;
                            }
                        }

                        let n = g.number.map(|n| n.to_string()).unwrap_or_else(|| (idx + 1).to_string());
                        let (vl, _) = g.primary;
                        if g.floating {
                            // Una sola miniatura flotante por grupo, justo encima de la primera línea del marcador.
                            let row_top = primary_rect.top();
                            let th = (cell.y * 2.2).clamp(22.0, 56.0);
                            let aspect = tw_px as f32 / th_px.max(1) as f32;
                            let tw = (th * aspect).clamp(th * 0.6, th * 3.0);
                            let y = if row_top - th - 3.0 >= inner.top() { row_top - th - 3.0 } else { row_top + cell.y + 3.0 };
                            let mut thumb = Rect::from_min_size(egui::pos2(primary_rect.left(), y), vec2(tw, th));
                            thumb = thumb.translate(vec2((inner.right() - thumb.right() - 2.0).min(0.0), 0.0));
                            let fit = fit_rect(thumb, aspect);
                            painter.rect_filled(thumb.expand(2.0), CornerRadius::same(4), bg);
                            painter.image(tex_id, fit, uv, Color32::WHITE);
                            painter.rect_stroke(
                                thumb.expand(2.0),
                                CornerRadius::same(4),
                                Stroke::new(1.0, accent),
                                egui::StrokeKind::Inside,
                            );
                            if let Some(p) = interact_thumb(
                                ui,
                                thumb.intersect(*inner),
                                Id::unique(("pasted-image", *id, idx, vl)),
                                any_marker_hovered,
                                &n,
                                tex_id,
                                (tw_px, th_px),
                                orig_size,
                                path.as_ref(),
                            ) {
                                open = Some(p);
                            }
                        } else if any_marker_hovered
                            && let Some(p) = interact_thumb(
                                ui,
                                primary_rect.intersect(*inner),
                                Id::unique(("pasted-image-marker", *id, idx, vl)),
                                true,
                                &n,
                                tex_id,
                                (tw_px, th_px),
                                orig_size,
                                path.as_ref(),
                            )
                        {
                            open = Some(p);
                        }
                    }
                }

                if show_strip && st.store.has_unsubmitted() {
                    let strip_top = (full_rect.bottom() - strip_target_h).max(inner.bottom());
                    let strip_rect = Rect::from_min_max(egui::pos2(full_rect.left(), strip_top), full_rect.max);
                    if strip_rect.height() >= 16.0 {
                        let sp = ui.painter_at(strip_rect);
                        sp.rect_filled(strip_rect, 0.0, surface);
                        sp.line_segment(
                            [strip_rect.left_top(), strip_rect.right_top()],
                            Stroke::new(1.0, muted.gamma_multiply(0.32)),
                        );
                        let th = (strip_rect.height() - 10.0).clamp(18.0, 36.0);
                        let cy = strip_rect.center().y;
                        let mut x = strip_rect.left() + 8.0;
                        let badge_font = ui_kit::bold_font(9.5);
                        let start = strip_items.len().saturating_sub(pi::MAX_CACHED_PER_PANE);
                        for (pos, u) in strip_items[start..].iter().enumerate() {
                            let n_str = u.number().to_string();
                            let badge_text = format!("#{n_str}");
                            match st.store.shots.get(u.idx) {
                                Some(Shot::Loading) => {
                                    ui.ctx().request_repaint_after(Duration::from_millis(80));
                                    let pw = (th * 1.35).max(32.0);
                                    if x + pw > strip_rect.right() - 8.0 {
                                        break;
                                    }
                                    let pill = Rect::from_min_size(egui::pos2(x, cy - th * 0.5), vec2(pw, th));
                                    sp.rect_filled(pill, CornerRadius::same(4), bg);
                                    sp.rect_stroke(
                                        pill,
                                        CornerRadius::same(4),
                                        Stroke::new(1.0, muted.gamma_multiply(0.45)),
                                        egui::StrokeKind::Inside,
                                    );
                                    sp.text(
                                        pill.center(),
                                        Align2::CENTER_CENTER,
                                        format!("{badge_text} …"),
                                        FontId::proportional(ui_kit::TEXT_TINY),
                                        muted,
                                    );
                                    x = pill.right() + 6.0;
                                }
                                Some(Shot::Ready(_)) => {
                                    let Some(tex_id) = ensure_tex(ui.ctx(), st, *id, u.idx, now) else { continue };
                                    let Some(Shot::Ready(l)) = st.store.shots.get(u.idx) else { continue };
                                    let (tw_px, th_px) = l.thumb_size;
                                    let orig_size = l.size;
                                    let path = l.path.clone();
                                    let aspect = tw_px as f32 / th_px.max(1) as f32;
                                    let tw = (th * aspect).clamp(th * 0.85, th * 2.5);
                                    if x + tw > strip_rect.right() - 8.0 {
                                        let rem = strip_items.len() - start - pos;
                                        sp.text(
                                            egui::pos2(x + 2.0, cy),
                                            Align2::LEFT_CENTER,
                                            format!("+{rem}"),
                                            FontId::proportional(ui_kit::TEXT_TINY),
                                            muted,
                                        );
                                        break;
                                    }
                                    let item = Rect::from_min_size(egui::pos2(x, cy - th * 0.5), vec2(tw, th));
                                    let fit = fit_rect(item, aspect);
                                    sp.rect_filled(item.expand(1.5), CornerRadius::same(4), bg);
                                    sp.image(tex_id, fit, uv, Color32::WHITE);
                                    sp.rect_stroke(
                                        item.expand(1.5),
                                        CornerRadius::same(4),
                                        Stroke::new(1.0, accent.gamma_multiply(0.85)),
                                        egui::StrokeKind::Inside,
                                    );
                                    let bw = (badge_text.len() as f32 * 5.8 + 6.0).min(item.width() - 2.0);
                                    let badge = Rect::from_min_size(item.left_top() + vec2(1.5, 1.5), vec2(bw, 13.0));
                                    sp.rect_filled(badge, CornerRadius::same(3), bg.gamma_multiply(0.85));
                                    sp.text(badge.center(), Align2::CENTER_CENTER, badge_text, badge_font.clone(), text_col);
                                    if let Some(p) = interact_thumb(
                                        ui,
                                        item.intersect(strip_rect),
                                        Id::unique(("pasted-strip", *id, u.idx)),
                                        false,
                                        &n_str,
                                        tex_id,
                                        (tw_px, th_px),
                                        orig_size,
                                        path.as_ref(),
                                    ) {
                                        open = Some(p);
                                    }
                                    x = item.right() + 7.0;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        for (id, idx) in pi::evict_all(self.images.panes.iter_mut().map(|(&id, st)| (id, &mut st.store)), now) {
            if let Some(st) = self.images.panes.get_mut(&id) {
                st.tex.remove(&idx);
            }
        }
        if let Some(wait) = self.images.panes.values().filter_map(|st| st.store.next_idle_evict(now)).min() {
            ui.ctx().request_repaint_after(wait.max(Duration::from_secs(1)));
        }
        if let Some(path) = open {
            platform::open(&path.to_string_lossy());
        }
    }

    /// NICTALOPE_DEMO_PASTE_IMAGE="ctrl:/ruta/a.png|cmd:/ruta/b.png": a los NICTALOPE_DEMO_PASTE_IMAGE_MS
    /// (y cada NICTALOPE_DEMO_PASTE_IMAGE_GAP_MS, 2,5 s por defecto) pone esa imagen en el portapapeles y aprieta ⌃V o ⌘V en el panel enfocado.
    fn images_dev(&mut self) {
        let Some(started) = self.dev.started else { return };
        let Ok(spec) = std::env::var("NICTALOPE_DEMO_PASTE_IMAGE") else { return };
        let items: Vec<&str> = spec.split('|').filter(|s| !s.is_empty()).collect();
        let Some(item) = items.get(self.images.dev_done) else { return };
        let ms: u64 = std::env::var("NICTALOPE_DEMO_PASTE_IMAGE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(12000);
        let gap: u64 = std::env::var("NICTALOPE_DEMO_PASTE_IMAGE_GAP_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(2500);
        let at = Duration::from_millis(ms + gap * self.images.dev_done as u64);
        if started.elapsed() < at {
            self.ctx.request_repaint_after(Duration::from_millis(200));
            return;
        }
        self.images.dev_done += 1;
        let (kind, path) = item.split_once(':').unwrap_or(("ctrl", item));
        let Ok((w, h, rgba)) = std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| pi::decode_png(&b)) else {
            eprintln!("demo paste image: no se pudo leer {path}");
            return;
        };
        let data = arboard::ImageData { width: w as usize, height: h as usize, bytes: rgba.clone().into() };
        if let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set_image(data)) {
            eprintln!("demo paste image: portapapeles: {e}");
            return;
        }
        let ev = if kind == "cmd" {
            let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            egui::Event::PasteImage(Arc::new(img))
        } else {
            let modifiers = egui::Modifiers { ctrl: true, ..Default::default() };
            egui::Event::Key { key: Key::V, physical_key: None, pressed: true, repeat: false, modifiers }
        };
        self.dev.raw.push(ev);
        self.ctx.request_repaint();
    }
}

/// El rectángulo de la imagen dentro de `r` sin deformarla.
fn fit_rect(r: Rect, aspect: f32) -> Rect {
    let size = fit_size(vec2(aspect, 1.0), r.size());
    Rect::from_center_size(r.center(), size)
}

fn fit_size(img: Vec2, max: Vec2) -> Vec2 {
    let s = (max.x / img.x.max(1e-3)).min(max.y / img.y.max(1e-3));
    img * s
}
