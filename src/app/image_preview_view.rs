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

/// Las filas visibles de un panel, un carácter por celda (así el índice es la columna).
fn screen_rows(p: &Pane) -> Vec<String> {
    let term = p.term.lock();
    let grid = term.grid();
    let (rows, cols) = (term.screen_lines(), term.columns());
    let offset = grid.display_offset() as i32;
    (0..rows)
        .map(|vl| {
            let row = &grid[Line(vl as i32 - offset)];
            (0..cols).map(|c| row[Column(c)].c).collect()
        })
        .collect()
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
            let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
            pi::save_rgba(dir, img.size[0], img.size[1], &rgba)
        }
        ImageSource::File(path) => pi::save_file(dir, &path),
    }
}

impl App {
    /// ¿Vale la pena guardar las imágenes de este panel? Solo si corre un agente (un shell no las numera).
    fn images_wanted(&self, id: PaneId) -> bool {
        self.cfg.terminal.image_previews
            && (self.procs.get(&id).and_then(|x| x.agent).is_some() || self.panes.get(&id).is_some_and(|p| p.hook.is_some()))
    }

    /// Se pegó (o se soltó) una imagen en el panel: se guarda su copia y queda esperando su marcador.
    pub(super) fn image_pasted(&mut self, id: PaneId, src: ImageSource) {
        if !self.images_wanted(id) {
            return;
        }
        let Some(p) = self.panes.get(&id) else { return };
        // El número más alto que ya se ve: el marcador de esta imagen tendrá uno mayor.
        let visible_max = screen_rows(p).iter().flat_map(|r| pi::find_markers(r)).filter_map(|m| m.number).max().unwrap_or(0);
        let key = session_key(p);
        let session = p.session_id.clone();
        let base = pi::base_dir(&config::data_dir());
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
                st.dir = pi::session_dir(&pi::base_dir(&config::data_dir()), s);
            }
        } else if st.store.session.is_none() {
            st.store.session = session.map(str::to_string);
        }
    }

    /// Al cerrar el panel se sueltan sus texturas (las copias en disco quedan hasta la limpieza).
    pub(super) fn images_forget(&mut self, id: PaneId) {
        self.images.panes.remove(&id);
    }

    fn images_drain(&mut self) {
        let Some((_, rx)) = &self.images.chan else { return };
        for d in rx.try_iter().collect::<Vec<_>>() {
            if let Some(st) = self.images.panes.get_mut(&d.pane)
                && st.store.generation == d.generation
            {
                st.store.finish(d.idx, d.result);
            }
        }
    }

    /// Dibuja la miniatura de cada marcador visible (encima de su línea) con su tooltip y el clic que la abre.
    pub(super) fn paint_pasted_images(&mut self, ui: &mut egui::Ui, panes: &[(PaneId, Rect, Rect)]) {
        self.images_dev();
        self.images_drain();
        if self.images.panes.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut open = None;
        if self.cfg.terminal.image_previews {
            let (cell, accent, bg) = (self.cell, self.ui.accent, self.theme.bg);
            for (id, _, inner) in panes {
                let Some(st) = self.images.panes.get_mut(id) else { continue };
                // Sin imágenes registradas no se mira la pantalla.
                if st.store.is_empty() {
                    continue;
                }
                let Some(p) = self.panes.get(id) else { continue };
                let mut found: Vec<(usize, Marker)> = Vec::new();
                for (vl, row) in screen_rows(p).iter().enumerate() {
                    found.extend(st.store.markers(row).iter().map(|m| (vl, m.clone())));
                }
                let all: Vec<Marker> = found.iter().map(|(_, m)| m.clone()).collect();
                st.store.bind(&all, now);
                // Mientras espera su marcador (o que venza), se vuelve a mirar aunque la pantalla no cambie.
                if st.store.pending() > 0 {
                    ui.ctx().request_repaint_after(Duration::from_millis(500));
                }
                // Si hubiera más marcadores visibles que el tope por panel, se priorizan los más cercanos al fondo
                // para no recargar y expulsar en bucle entre cuadros.
                if found.len() > pi::MAX_CACHED_PER_PANE {
                    found.drain(..found.len() - pi::MAX_CACHED_PER_PANE);
                }
                let painter = ui.painter_at(*inner);
                for (vl, m) in found {
                    let Some(idx) = st.store.shot_for(&m) else { continue };
                    let tex_id = if let Some(tex) = st.tex.get(&idx) {
                        st.store.touch(idx, now);
                        tex.id()
                    } else {
                        let Some(t) = st.store.ensure_thumb(idx, now) else { continue };
                        let img = egui::ColorImage::from_rgba_unmultiplied([t.w, t.h], &t.rgba);
                        let handle = ui.ctx().load_texture(format!("pasted-{id}-{idx}"), img, egui::TextureOptions::LINEAR);
                        let tid = handle.id();
                        st.tex.insert(idx, handle);
                        st.store.release_rgba(idx);
                        tid
                    };
                    let Some(Shot::Ready(l)) = st.store.shots.get(idx) else { continue };
                    let (tw_px, th_px) = l.thumb_size;
                    let row_top = inner.top() + vl as f32 * cell.y;
                    let marker = Rect::from_min_size(
                        egui::pos2(inner.left() + m.cols.start as f32 * cell.x, row_top),
                        vec2(m.cols.len() as f32 * cell.x, cell.y),
                    );
                    // La miniatura va justo encima de la línea (o debajo si es la primera): no tapa lo que se escribe.
                    let th = (cell.y * 2.2).clamp(22.0, 56.0);
                    let aspect = tw_px as f32 / th_px.max(1) as f32;
                    let tw = (th * aspect).clamp(th * 0.6, th * 3.0);
                    let y = if row_top - th - 3.0 >= inner.top() { row_top - th - 3.0 } else { row_top + cell.y + 3.0 };
                    let mut thumb = Rect::from_min_size(egui::pos2(marker.left(), y), vec2(tw, th));
                    thumb = thumb.translate(vec2((inner.right() - thumb.right() - 2.0).min(0.0), 0.0));
                    let fit = fit_rect(thumb, aspect);
                    painter.rect_filled(thumb.expand(2.0), CornerRadius::same(4), bg);
                    painter.image(tex_id, fit, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                    painter.rect_stroke(
                        thumb.expand(2.0),
                        CornerRadius::same(4),
                        Stroke::new(1.0, accent),
                        egui::StrokeKind::Inside,
                    );
                    painter.line_segment(
                        [marker.left_bottom() - vec2(0.0, 1.0), marker.right_bottom() - vec2(0.0, 1.0)],
                        Stroke::new(1.0, accent.gamma_multiply(0.7)),
                    );
                    let n = m.number.map(|n| n.to_string()).unwrap_or_else(|| (idx + 1).to_string());
                    let label = tf("images.alt", &[("n", &n)]);
                    let resp = ui.interact(thumb.intersect(*inner), Id::unique(("pasted-image", *id, idx, vl)), Sense::click());
                    resp.widget_info(|| egui::WidgetInfo::labeled(Role::Button, true, &label));
                    let on_marker = ui.rect_contains_pointer(marker);
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(if l.path.is_some() { CursorIcon::PointingHand } else { CursorIcon::Default });
                    }
                    if resp.hovered() || on_marker {
                        let (w, h) = (l.size.0.to_string(), l.size.1.to_string());
                        let caption = if l.path.is_some() {
                            tf("images.tip", &[("w", &w), ("h", &h)])
                        } else {
                            tf("images.too_big", &[("w", &w), ("h", &h)])
                        };
                        let big = fit_size(vec2(tw_px as f32, th_px as f32), vec2(360.0, 260.0));
                        resp.show_tooltip_ui(|ui| {
                            ui.label(RichText::new(&label).strong());
                            ui.image((tex_id, big));
                            ui.label(RichText::new(caption).weak());
                        });
                    }
                    if resp.clicked()
                        && let Some(path) = &l.path
                    {
                        open = Some(path.clone());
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
