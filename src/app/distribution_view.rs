//! Distribuciones en la interfaz: la pestaña «Distribución» del panel de Ajustes (tarjetas que
//! dibujan el esquema), la vista previa del sidebar al pasar el ratón, el rearmado de los paneles de
//! la pestaña al hacer clic (que Cancelar deshace) y las líneas de ⌘P. La lógica está en
//! distribution.rs.

use super::*;
use crate::distribution::{self, Chrome, DISTRIBUTIONS, Distribution, Saved, Shape, Side, Sidebar};

/// La sección «Distribución» mientras el panel de Ajustes está abierto.
pub(super) struct LayoutPick {
    /// El sidebar al abrir (para Cancelar y como base de cada distribución).
    before: Chrome,
    /// La que se ve como elegida: la de ahora al abrir, o la del último clic.
    draft: Option<&'static str>,
    /// Se hizo clic en alguna: solo entonces se guarda el sidebar.
    picked: bool,
    /// La que está bajo el ratón (su sidebar se previsualiza).
    hover: Option<&'static str>,
    /// El sidebar que está puesto ahora.
    shown: Chrome,
    /// «Usar en pestañas nuevas» (`[layout] default`).
    new_tabs: bool,
    before_new_tabs: bool,
    /// Lo que se rearmó con los clics (para Cancelar).
    arranged: Option<Arranged>,
    /// Ganchos de demo: una vista previa sostenida sin ratón y un clic pendiente.
    dev_hover: Option<&'static str>,
    pub(super) dev_click: Option<&'static str>,
}

impl LayoutPick {
    /// Lo que va a config.toml al guardar (`None` si no se tocó nada de la distribución).
    pub(super) fn saved(&self, file: &Saved) -> Option<Saved> {
        let draft = self.draft.and_then(distribution::find);
        let chrome = match draft {
            Some(d) if self.picked && d.sidebar != Sidebar::Keep => d.chrome(&self.before),
            _ => file.chrome,
        };
        let default = match (self.new_tabs, draft) {
            (false, _) => String::new(),
            (true, Some(d)) => d.id.to_string(),
            (true, None) => file.default.clone(),
        };
        (self.picked || self.new_tabs != self.before_new_tabs).then_some(Saved { chrome, default })
    }

    /// Se eligió una distribución o se cambió «Usar en pestañas nuevas» (hay algo por guardar).
    pub(super) fn touched(&self) -> bool {
        self.picked || self.new_tabs != self.before_new_tabs
    }

    /// Fuera de la sección no hay tarjeta bajo el ratón.
    pub(super) fn left_section(&mut self) {
        self.hover = None;
    }

    /// `NICTALOPE_DEMO_SETTINGS=layout:hover=<id>:pick=<id>:newtabs` (ver settings_dev_hooks).
    pub(super) fn dev_hook(&mut self, part: &str) {
        let id = |p: &str| distribution::find(p).map(|d| d.id);
        if let Some(p) = part.strip_prefix("hover=") {
            self.dev_hover = id(p);
        } else if let Some(p) = part.strip_prefix("pick=") {
            self.dev_click = id(p);
        } else if part == "newtabs" {
            self.new_tabs = true;
        }
    }
}

/// Una pestaña rearmada: cómo estaba y los shells que se abrieron para llenarla.
struct Arranged {
    tab: usize,
    original: Node,
    focused: PaneId,
    spawned: Vec<PaneId>,
}

impl App {
    /// El sidebar tal como se ve.
    fn live_chrome(&self) -> Chrome {
        let p = self.sidebar_place;
        Chrome { visible: self.sidebar_visible, side: p.side, width: p.width, rail: p.rail }
    }

    fn set_chrome(&mut self, c: Chrome) {
        self.sidebar_visible = c.visible;
        self.sidebar_place.set(c.side, c.width);
        self.sidebar_place.set_rail(c.rail);
    }

    /// Al recargar la config: el lado, el ancho o el estilo nuevos del archivo se ponen en la ventana.
    pub(super) fn sidebar_place_reload(&mut self, new: &Config) {
        let c = Chrome::from_config(new);
        if new.sidebar.side != self.cfg.sidebar.side || (new.sidebar.width - self.cfg.sidebar.width).abs() > 0.1 {
            self.sidebar_place.set(c.side, c.width);
        }
        if distribution::parse_rail(&new.sidebar.style) != distribution::parse_rail(&self.cfg.sidebar.style) {
            self.sidebar_place.set_rail(c.rail);
        }
    }

    /// El sidebar va a la derecha (los botones de la ventana quedan sobre las pestañas).
    pub(super) fn sidebar_on_right(&self) -> bool {
        self.sidebar_place.side == Side::Right
    }

    fn distribution_now(&self) -> Option<&'static Distribution> {
        let tab = self.tabs.get(self.active)?;
        distribution::current(&self.live_chrome(), &tab.root)
    }

    pub(super) fn layout_pick(&self) -> LayoutPick {
        let now = self.live_chrome();
        let new_tabs = distribution::find(&self.cfg.layout.default).is_some();
        LayoutPick {
            before: now,
            draft: self.distribution_now().map(|d| d.id),
            picked: false,
            hover: None,
            shown: now,
            new_tabs,
            before_new_tabs: new_tabs,
            arranged: None,
            dev_hover: None,
            dev_click: None,
        }
    }

    /// Cancelar: el sidebar como estaba y la pestaña con sus paneles de antes (se cierran los shells
    /// que se abrieron para llenarla).
    pub(super) fn layout_cancel(&mut self, lp: LayoutPick) {
        if let Some(a) = lp.arranged {
            self.restore_tab(a);
        }
        if self.live_chrome() != lp.before {
            self.set_chrome(lp.before);
        }
    }

    /// Después de dibujar: el sidebar que toca (el de la tarjeta bajo el ratón, o el elegido) y el clic.
    pub(super) fn layout_frame(&mut self, lp: &mut LayoutPick, clicked: Option<&'static str>) {
        if let Some(d) = clicked.and_then(distribution::find) {
            lp.draft = Some(d.id);
            lp.picked = true;
            self.arrange_for_panel(lp, d.shape);
        }
        let pick = |id: Option<&'static str>| id.and_then(distribution::find).map(|d| d.chrome(&lp.before));
        let target =
            pick(lp.hover.or(lp.dev_hover)).or_else(|| if lp.picked { pick(lp.draft) } else { None }).unwrap_or(lp.before);
        if target != lp.shown {
            lp.shown = target;
            self.set_chrome(target);
        }
    }

    /// El clic de una tarjeta: la pestaña toma la forma partiendo de cómo estaba al abrir el panel.
    /// Los shells abiertos por un clic anterior se reutilizan (o se cierran si ya no hacen falta).
    fn arrange_for_panel(&mut self, lp: &mut LayoutPick, shape: Shape) {
        let a = match lp.arranged.take() {
            Some(a) if a.tab < self.tabs.len() => a,
            other => {
                if let Some(a) = other {
                    for id in a.spawned {
                        self.close_pane(id);
                    }
                }
                let Some(t) = self.tabs.get(self.active) else { return };
                Arranged { tab: self.active, original: t.root.clone(), focused: t.focused, spawned: Vec::new() }
            }
        };
        let mut a = a;
        let Some(base) = self.alive(a.original.clone()) else { return };
        a.spawned.retain(|id| self.panes.contains_key(id));
        let need = shape.missing(leaves(&base).len());
        while a.spawned.len() > need {
            if let Some(id) = a.spawned.pop() {
                self.close_pane(id);
            }
        }
        let have = a.spawned.len();
        a.spawned.extend(self.open_shells(a.tab, need - have, None));
        self.shape_tab(a.tab, base, a.focused, &a.spawned, shape);
        lp.arranged = Some(a);
    }

    /// El árbol sin los paneles que se cerraron mientras tanto.
    fn alive(&self, mut tree: Node) -> Option<Node> {
        for id in leaves(&tree) {
            if !self.panes.contains_key(&id) {
                tree = tree.remove(id)?;
            }
        }
        Some(tree)
    }

    /// Abre `n` shells en la carpeta (y con el perfil) del panel enfocado de la pestaña; si todavía
    /// no se sabe en qué carpeta está ningún panel, en `fallback`.
    fn open_shells(&mut self, tab: usize, n: usize, fallback: Option<PathBuf>) -> Vec<PaneId> {
        let Some(t) = self.tabs.get(tab) else { return Vec::new() };
        let focused = t.focused;
        let others = leaves(&t.root);
        let cwd =
            std::iter::once(focused).chain(others).find_map(|id| self.procs.get(&id).and_then(|p| p.cwd.clone())).or(fallback);
        let profile = self.panes.get(&focused).and_then(|p| p.profile.clone());
        let size = self.grid_size(self.last_area);
        (0..n).filter_map(|_| self.spawn_pane(cwd.clone(), None, size, profile.clone())).collect()
    }

    /// Pone en la pestaña `base` (sus paneles) más `extra` con la forma `shape`.
    fn shape_tab(&mut self, tab: usize, base: Node, focused: PaneId, extra: &[PaneId], shape: Shape) {
        let mut ids = distribution::order(shape, &base, focused);
        ids.extend_from_slice(extra);
        let root = shape.arrange(&ids).unwrap_or(base);
        let Some(t) = self.tabs.get_mut(tab) else { return };
        let all = leaves(&root);
        t.focused = if all.contains(&focused) { focused } else { all[0] };
        t.root = root;
    }

    fn restore_tab(&mut self, a: Arranged) {
        for id in &a.spawned {
            self.close_pane(*id);
        }
        let Some(root) = self.alive(a.original) else { return };
        let Some(t) = self.tabs.get_mut(a.tab) else { return };
        let all = leaves(&root);
        t.focused = if all.contains(&a.focused) { a.focused } else { all[0] };
        t.root = root;
    }

    /// Desde ⌘P: se aplica ya (sidebar y pestaña), sin escribir config.toml.
    pub(super) fn apply_distribution(&mut self, id: &str) {
        let Some(d) = distribution::find(id) else { return };
        let chrome = d.chrome(&self.live_chrome());
        self.set_chrome(chrome);
        self.arrange_active(d.shape, None);
        self.toast(tf("dist.applied", &[("name", t(d.name_key()))]));
    }

    /// La pestaña activa con la forma, abriendo los shells que falten.
    fn arrange_active(&mut self, shape: Shape, cwd: Option<PathBuf>) {
        let Some(t) = self.tabs.get(self.active) else { return };
        let (base, focused) = (t.root.clone(), t.focused);
        let extra = self.open_shells(self.active, shape.missing(leaves(&base).len()), cwd);
        self.shape_tab(self.active, base, focused, &extra, shape);
    }

    /// ⌘T: una pestaña nueva y, con `[layout] default`, en esa distribución.
    pub(super) fn new_tab_distributed(&mut self) {
        // La carpeta del panel nuevo todavía no se conoce: los shells extra van a la del de antes.
        let cwd = self.focused_cwd();
        self.new_tab(None);
        if let Some(d) = distribution::find(&self.cfg.layout.default)
            && d.shape != Shape::Keep
        {
            self.arrange_active(d.shape, cwd);
        }
    }

    /// Las líneas «Distribución: …» de ⌘P.
    pub(super) fn distribution_items(&self, items: &mut Vec<Item>) {
        let now = self.distribution_now().map(|d| d.id);
        for d in DISTRIBUTIONS {
            items.push(Item {
                choice: Choice::Distribution(d.id),
                title: tf("act.distribution", &[("name", t(d.name_key()))]),
                detail: if now == Some(d.id) { "✓".into() } else { t(d.desc_key()).into() },
                cat: "cat.layout",
            });
        }
    }

    // ------------------------------------------------------------ la sección del panel

    /// La galería. Devuelve la tarjeta en la que se hizo clic; la de bajo el ratón queda en `lp.hover`.
    pub(super) fn settings_layouts(&self, ui: &mut egui::Ui, lp: &mut LayoutPick) -> Option<&'static str> {
        let muted = self.ui.muted;
        ui.label(RichText::new(t("settings.layout_hint")).size(ui_kit::TEXT_SMALL).color(muted));
        ui.add_space(6.0);
        let gap = 10.0;
        let w = ((ui.available_width() - gap) / 2.0).floor();
        let (mut hovered, mut clicked) = (None, None);
        let gallery = ui.vertical(|ui| {
            for row in DISTRIBUTIONS.chunks(2) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for d in row {
                        let r = self.distribution_card(ui, d, lp.before, w, lp.draft == Some(d.id));
                        if r.hovered() {
                            hovered = Some(d.id);
                        }
                        if r.clicked() {
                            clicked = Some(d.id);
                        }
                    }
                });
                ui.add_space(gap);
            }
        });
        // Entre una tarjeta y otra se sigue viendo la última: así la ventana no salta.
        let inside = ui.rect_contains_pointer(gallery.response.rect);
        lp.hover = hovered.or(if inside { lp.hover } else { None });

        ui.label(RichText::new(t("settings.layout_note")).size(ui_kit::TEXT_TINY).color(muted));
        ui.add_space(8.0);
        let can = lp.draft.is_some();
        let k = self.kit();
        ui.add_enabled_ui(can, |ui| {
            k.toggle(ui, &mut lp.new_tabs, t("settings.layout_new_tabs"), None);
        });
        k.toggle_hint(ui, t("settings.layout_new_tabs_hint"));
        clicked
    }

    fn distribution_card(&self, ui: &mut egui::Ui, d: &Distribution, base: Chrome, w: f32, selected: bool) -> egui::Response {
        let (text, muted, accent, surface, bg) = (self.ui.text, self.ui.muted, self.ui.accent, self.ui.surface, self.ui.bg);
        let preview_h = (w * 0.56).round();
        let (rect, resp) = ui.allocate_exact_size(vec2(w, preview_h + 40.0), Sense::click());
        let name = t(d.name_key());
        let desc = t(d.desc_key());
        a11y_view::name_node(ui.ctx(), resp.id, Some(Role::RadioButton), || format!("{name}: {desc}"), Some(selected));
        let preview = Rect::from_min_size(rect.min, vec2(w, preview_h));
        let p = ui.painter();
        p.rect_filled(preview, CornerRadius::same(10), if resp.hovered() { lift(surface, 0.03) } else { surface });
        let ink = if selected { accent } else { muted };
        paint_scheme(p, preview.shrink(10.0), d, base, ink, bg);
        let stroke = if selected {
            Stroke::new(2.0, accent)
        } else if resp.hovered() {
            Stroke::new(1.5, muted)
        } else {
            Stroke::new(1.0, muted.gamma_multiply(0.25))
        };
        p.rect_stroke(preview, CornerRadius::same(10), stroke, egui::StrokeKind::Inside);
        let y = preview.bottom() + 6.0;
        let title = if selected { format!("✓ {name}") } else { name.to_string() };
        let color = if selected { accent } else { text };
        p.text(egui::pos2(rect.left() + 2.0, y), Align2::LEFT_TOP, &title, ui_kit::bold_font(12.5), color);
        let desc = truncate(desc, (w / 5.6) as usize);
        p.text(egui::pos2(rect.left() + 2.0, y + 17.0), Align2::LEFT_TOP, desc, FontId::proportional(ui_kit::TEXT_TINY), muted);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        resp
    }
}

/// El esquema de una distribución con bloques redondeados: sidebar (con dos tarjetas), pestañas,
/// los paneles en su forma y la barra de estado. `ink` es el color de los bloques (el acento en la
/// elegida) y `bg` el fondo de la mini ventana.
fn paint_scheme(p: &egui::Painter, rect: Rect, d: &Distribution, base: Chrome, ink: Color32, bg: Color32) {
    let r = |x: f32| CornerRadius::same(x.round() as u8);
    p.rect_filled(rect, r(6.0), bg);
    let win = rect.shrink(4.0);
    let gap = 3.0;
    let soft = ink.gamma_multiply(0.35);
    let solid = ink.gamma_multiply(0.8);
    let chrome = d.chrome(&base);
    let mut body = win;
    if chrome.visible {
        let rail = chrome.rail;
        let sw = (win.width() * if rail { 0.09 } else { 0.27 }).round();
        let side = match chrome.side {
            Side::Left => Rect::from_min_size(win.min, vec2(sw, win.height())),
            Side::Right => Rect::from_min_max(egui::pos2(win.right() - sw, win.top()), win.max),
        };
        p.rect_filled(side, r(4.0), soft);
        // Dos tarjetas de agente; en el riel, una columna de íconos (el primero con su punto de
        // aviso) y el engranaje abajo.
        if rail {
            let x = side.center().x;
            let d = (side.width() * 0.32).clamp(2.0, 4.0);
            for i in 0..4 {
                let c = egui::pos2(x, side.top() + 7.0 + i as f32 * (2.0 * d + 4.0));
                p.circle_filled(c, d, if i == 0 { solid } else { ink.gamma_multiply(0.6) });
            }
            p.circle_filled(egui::pos2(x + d * 0.8, side.top() + 7.0 - d * 0.8), 1.4, bg);
            p.circle_filled(egui::pos2(x, side.bottom() - 5.0), d * 0.7, solid);
        } else {
            for i in 0..2 {
                let top = side.top() + 5.0 + i as f32 * 12.0;
                let card = Rect::from_min_size(egui::pos2(side.left() + 3.0, top), vec2(side.width() - 6.0, 9.0));
                p.rect_filled(card, r(2.5), solid);
            }
        }
        body = match chrome.side {
            Side::Left => Rect::from_min_max(egui::pos2(side.right() + gap, win.top()), win.max),
            Side::Right => Rect::from_min_max(win.min, egui::pos2(side.left() - gap, win.bottom())),
        };
    }
    // Pestañas arriba y barra de estado abajo.
    let tabs = Rect::from_min_size(body.min, vec2(body.width(), 7.0));
    p.rect_filled(Rect::from_min_size(tabs.min, vec2(tabs.width() * 0.28, tabs.height())), r(2.5), solid);
    p.rect_filled(
        Rect::from_min_size(tabs.min + vec2(tabs.width() * 0.31, 0.0), vec2(tabs.width() * 0.2, tabs.height())),
        r(2.5),
        soft,
    );
    let status = Rect::from_min_max(egui::pos2(body.left(), body.bottom() - 4.0), body.max);
    p.rect_filled(status, r(2.0), soft);
    let panes = Rect::from_min_max(egui::pos2(body.left(), tabs.bottom() + gap), egui::pos2(body.right(), status.top() - gap));
    let ids: Vec<PaneId> = (1..=d.shape.min_panes() as PaneId).collect();
    let tree = d.shape.arrange(&ids).unwrap_or(Node::Leaf(1));
    let mut rects = Vec::new();
    tree.layout(panes, &mut rects, &mut Vec::new(), &mut Vec::new());
    for (i, (_, pr)) in rects.iter().enumerate() {
        let block = pr.shrink(gap / 2.0);
        p.rect_filled(block, r(3.5), if i == 0 { solid } else { ink.gamma_multiply(0.6) });
        // Dos líneas de «texto» dentro de cada panel.
        for k in 0..2 {
            let line = Rect::from_min_size(
                block.min + vec2(4.0, 4.0 + k as f32 * 5.0),
                vec2((block.width() - 8.0).max(0.0) * if k == 0 { 0.6 } else { 0.4 }, 2.0),
            );
            if line.width() > 2.0 && line.bottom() < block.bottom() - 2.0 {
                p.rect_filled(line, r(1.0), bg.gamma_multiply(0.7));
            }
        }
    }
}
