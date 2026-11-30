//! Distribuciones de la ventana: dónde va el sidebar (o si no hay), qué tan ancho es y cómo se
//! acomodan los paneles de una pestaña (un panel grande y dos apilados, columnas, mosaico, pila).
//!
//! La galería está en el panel de Ajustes (pestaña «Distribución», `app/distribution_view.rs`) y en
//! ⌘P. Elegir una cambia el chrome y rearma el árbol de splits de la pestaña actual con los paneles
//! que ya tiene: si faltan, se abren shells en la misma carpeta; si sobran, no se cierra ninguno
//! (entran en la misma forma). Lo del sidebar se guarda en `[sidebar] visible`, `side`, `width` y
//! `style` (`full` o `rail`, el riel de solo íconos de «Compacto»), y «Usar en pestañas nuevas» en
//! `[layout] default`.

use serde::Deserialize;

use crate::config::Config;
use crate::layout::{Dir, Node, PaneId};

/// Ancho del sidebar de fábrica (`[sidebar] width`).
pub const NORMAL_WIDTH: f32 = 250.0;
/// Hasta este ancho el sidebar normal cuenta como angosto (los filtros pasan a dos renglones, y
/// Clásico o Derecha lo devuelven al ancho de fábrica: así quedaba el «Compacto» de antes del riel).
pub const NARROW_MAX: f32 = 200.0;
/// Ancho fijo del riel de solo íconos (`[sidebar] style = "rail"`).
pub const RAIL_WIDTH: f32 = 56.0;
/// Lo que deja arrastrar el borde del sidebar.
pub const MIN_WIDTH: f32 = 160.0;
pub const MAX_WIDTH: f32 = 480.0;

/// `[layout]`: la distribución con que nacen las pestañas nuevas.
#[derive(Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct LayoutConfig {
    /// Id de una distribución (`destacado`, `mosaico`…); vacío = un panel, como siempre.
    pub default: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    /// `[sidebar] side`: "right" (o "derecha") pone el sidebar a la derecha; cualquier otra cosa, a la izquierda.
    pub fn parse(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "right" | "derecha" | "direita" => Side::Right,
            _ => Side::Left,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
        }
    }
}

/// `[sidebar] style`: "rail" (o "riel", "icons") es el riel de solo íconos; cualquier otra cosa, el normal.
pub fn parse_rail(s: &str) -> bool {
    matches!(s.trim().to_lowercase().as_str(), "rail" | "riel" | "trilho" | "icons" | "iconos" | "ícones")
}

/// Lo que va en `[sidebar] style`.
pub fn style_str(rail: bool) -> &'static str {
    if rail { "rail" } else { "full" }
}

/// Cómo está el sidebar: visible, de qué lado, con qué ancho y si es el riel de solo íconos (con el
/// riel, `width` es el ancho al que vuelve al expandirlo).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chrome {
    pub visible: bool,
    pub side: Side,
    pub width: f32,
    pub rail: bool,
}

impl Chrome {
    /// Lo que dice `[sidebar]` en la config.
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            visible: cfg.sidebar.visible,
            side: Side::parse(&cfg.sidebar.side),
            width: cfg.sidebar.width.clamp(MIN_WIDTH, MAX_WIDTH),
            rail: parse_rail(&cfg.sidebar.style),
        }
    }

    pub fn narrow(&self) -> bool {
        self.width <= NARROW_MAX
    }
}

/// El sidebar en la ventana: lado, ancho y estilo actuales. `epoch` cambia cada vez que se impone un
/// ancho, porque egui recuerda el ancho del panel por su id (y si no, el nuevo no se vería).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub side: Side,
    pub width: f32,
    /// El riel de solo íconos en vez del sidebar normal.
    pub rail: bool,
    pub epoch: u32,
}

impl Placement {
    pub fn from_config(cfg: &Config) -> Self {
        let c = Chrome::from_config(cfg);
        Self { side: c.side, width: c.width, rail: c.rail, epoch: 0 }
    }

    /// Riel o normal; devuelve si cambió (el ancho del normal se vuelve a imponer al expandir).
    pub fn set_rail(&mut self, rail: bool) -> bool {
        if self.rail == rail {
            return false;
        }
        self.rail = rail;
        self.epoch = self.epoch.wrapping_add(1);
        true
    }

    /// Pone lado y ancho; devuelve si cambió algo.
    pub fn set(&mut self, side: Side, width: f32) -> bool {
        if self.side == side && (self.width - width).abs() < 0.5 {
            return false;
        }
        self.side = side;
        self.width = width;
        self.epoch = self.epoch.wrapping_add(1);
        true
    }
}

/// Cómo se acomodan los paneles de la pestaña.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// No se tocan: los paneles quedan como están.
    Keep,
    /// Uno grande a la izquierda (el enfocado) y el resto apilados a la derecha.
    Featured,
    /// Todos lado a lado, del mismo ancho.
    Columns,
    /// Cuadrícula: 2×2 con cuatro, 3 columnas con cinco o seis…
    Grid,
    /// Todos uno encima del otro, del mismo alto.
    Stack,
}

/// Lo que ocupa el panel grande de «Destacado».
pub const FEATURED_RATIO: f32 = 0.6;

impl Shape {
    /// Paneles que pide la forma; con menos, se abren shells hasta llegar.
    pub fn min_panes(self) -> usize {
        match self {
            Shape::Keep => 1,
            Shape::Featured | Shape::Columns | Shape::Stack => 3,
            Shape::Grid => 4,
        }
    }

    /// Cuántos shells hay que abrir para una pestaña con `n` paneles.
    pub fn missing(self, n: usize) -> usize {
        match self {
            Shape::Keep => 0,
            s => s.min_panes().saturating_sub(n),
        }
    }

    /// El árbol de la forma con estos paneles, en este orden (en «Destacado», el primero es el
    /// grande). `None` con `Keep` o sin paneles.
    pub fn arrange(self, ids: &[PaneId]) -> Option<Node> {
        if ids.is_empty() || self == Shape::Keep {
            return None;
        }
        let leaf = |id: &PaneId| Node::Leaf(*id);
        Some(match self {
            Shape::Keep => unreachable!(),
            Shape::Columns => chain(Dir::Row, ids.iter().map(leaf).collect()),
            Shape::Stack => chain(Dir::Column, ids.iter().map(leaf).collect()),
            Shape::Featured if ids.len() == 1 => leaf(&ids[0]),
            Shape::Featured => Node::Split {
                dir: Dir::Row,
                ratio: FEATURED_RATIO,
                a: Box::new(leaf(&ids[0])),
                b: Box::new(chain(Dir::Column, ids[1..].iter().map(leaf).collect())),
            },
            Shape::Grid => {
                let cols = grid_columns(ids.len());
                let rows = ids.chunks(cols).map(|row| chain(Dir::Row, row.iter().map(leaf).collect())).collect();
                chain(Dir::Column, rows)
            }
        })
    }

    /// El árbol ya tiene esta forma (con sus paneles en su orden y con los tamaños de fábrica).
    pub fn fits(self, tree: &Node) -> bool {
        let ids = leaves(tree);
        if self == Shape::Keep || ids.len() < self.min_panes() {
            return false;
        }
        self.arrange(&ids).is_some_and(|want| same_shape(tree, &want))
    }
}

/// Columnas de la cuadrícula para `n` paneles: la raíz redondeada para arriba (4 → 2, 5 y 6 → 3).
pub fn grid_columns(n: usize) -> usize {
    let mut c = 1;
    while c * c < n {
        c += 1;
    }
    c
}

/// Hijos en fila (o columna) del mismo tamaño, como splits binarios encadenados: con 3, 1/3 y 1/2.
fn chain(dir: Dir, mut nodes: Vec<Node>) -> Node {
    if nodes.len() == 1 {
        return nodes.remove(0);
    }
    let ratio = 1.0 / nodes.len() as f32;
    let first = nodes.remove(0);
    Node::Split { dir, ratio, a: Box::new(first), b: Box::new(chain(dir, nodes)) }
}

fn leaves(n: &Node) -> Vec<PaneId> {
    let mut v = Vec::new();
    n.leaves(&mut v);
    v
}

/// Mismos splits, mismos paneles y casi los mismos tamaños.
fn same_shape(a: &Node, b: &Node) -> bool {
    match (a, b) {
        (Node::Leaf(x), Node::Leaf(y)) => x == y,
        (Node::Split { dir: d1, ratio: r1, a: a1, b: b1 }, Node::Split { dir: d2, ratio: r2, a: a2, b: b2 }) => {
            d1 == d2 && (r1 - r2).abs() < 0.03 && same_shape(a1, a2) && same_shape(b1, b2)
        }
        _ => false,
    }
}

/// Qué hace una distribución con el sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sidebar {
    /// No se toca: queda donde está y con el ancho que tiene.
    Keep,
    /// Sin sidebar (lado y ancho quedan guardados para volver con ⌘B).
    Hidden,
    /// Visible, de este lado (`None`: del que esté) y como riel de solo íconos o normal.
    Shown { side: Option<Side>, rail: bool },
}

/// Una distribución de la galería.
pub struct Distribution {
    /// Clave estable (`[layout] default`); el nombre y la descripción salen de i18n.
    pub id: &'static str,
    name: &'static str,
    desc: &'static str,
    pub sidebar: Sidebar,
    pub shape: Shape,
}

macro_rules! dist {
    ($id:literal, $sidebar:expr, $shape:ident) => {
        Distribution {
            id: $id,
            name: concat!("dist.", $id),
            desc: concat!("dist.", $id, ".desc"),
            sidebar: $sidebar,
            shape: Shape::$shape,
        }
    };
}

/// La galería. La primera es la de fábrica.
pub const DISTRIBUTIONS: &[Distribution] = &[
    dist!("clasico", Sidebar::Shown { side: Some(Side::Left), rail: false }, Keep),
    dist!("enfoque", Sidebar::Hidden, Keep),
    dist!("compacto", Sidebar::Shown { side: None, rail: true }, Keep),
    dist!("derecha", Sidebar::Shown { side: Some(Side::Right), rail: false }, Keep),
    dist!("destacado", Sidebar::Keep, Featured),
    dist!("columnas", Sidebar::Keep, Columns),
    dist!("mosaico", Sidebar::Keep, Grid),
    dist!("pila", Sidebar::Keep, Stack),
];

pub fn find(id: &str) -> Option<&'static Distribution> {
    let id = id.trim();
    DISTRIBUTIONS.iter().find(|d| d.id.eq_ignore_ascii_case(id))
}

impl Distribution {
    pub fn name_key(&self) -> &'static str {
        self.name
    }

    pub fn desc_key(&self) -> &'static str {
        self.desc
    }

    /// El sidebar que deja esta distribución partiendo de `now`. Las formas de paneles no lo
    /// tocan; sin sidebar, lado, ancho y estilo quedan como estaban (para cuando lo vuelvas a
    /// mostrar con ⌘B). «Compacto» es el riel en el lado que ya tenía el sidebar. Un ancho propio se
    /// respeta, salvo el angosto (el compacto de antes del riel), que vuelve al de fábrica.
    pub fn chrome(&self, now: &Chrome) -> Chrome {
        match self.sidebar {
            Sidebar::Keep => *now,
            Sidebar::Hidden => Chrome { visible: false, ..*now },
            Sidebar::Shown { side, rail } => {
                let width = if now.narrow() { NORMAL_WIDTH } else { now.width };
                Chrome { visible: true, side: side.unwrap_or(now.side), width, rail }
            }
        }
    }

    /// El sidebar `c` es compatible con esta distribución.
    pub fn chrome_matches(&self, c: &Chrome) -> bool {
        match self.sidebar {
            Sidebar::Keep => true,
            Sidebar::Hidden => !c.visible,
            Sidebar::Shown { side, rail } => c.visible && side.is_none_or(|s| s == c.side) && c.rail == rail,
        }
    }

    /// Lo que se ve es esta distribución: el sidebar y, si la forma acomoda paneles, la pestaña.
    pub fn matches(&self, c: &Chrome, tree: &Node) -> bool {
        self.chrome_matches(c) && (self.shape == Shape::Keep || self.shape.fits(tree))
    }
}

/// La distribución que se ve ahora. Primero las que acomodan paneles (son más precisas) y después
/// las que solo cambian el sidebar.
pub fn current(c: &Chrome, tree: &Node) -> Option<&'static Distribution> {
    let shaped = DISTRIBUTIONS.iter().filter(|d| d.shape != Shape::Keep);
    let plain = DISTRIBUTIONS.iter().filter(|d| d.shape == Shape::Keep);
    shaped.chain(plain).find(|d| d.matches(c, tree))
}

/// Los paneles de `tree` en el orden en que entran a la forma: en «Destacado» el enfocado va
/// primero (es el grande); en las demás, el orden de siempre (de izquierda a derecha, de arriba abajo).
pub fn order(shape: Shape, tree: &Node, focused: PaneId) -> Vec<PaneId> {
    let mut ids = leaves(tree);
    if shape == Shape::Featured
        && let Some(i) = ids.iter().position(|id| *id == focused)
    {
        let f = ids.remove(i);
        ids.insert(0, f);
    }
    ids
}

// ------------------------------------------------------------------ guardar en config.toml

/// Lo de la distribución que va en config.toml.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub chrome: Chrome,
    /// `[layout] default` (vacío = ninguna).
    pub default: String,
}

impl Saved {
    pub fn from_config(cfg: &Config) -> Self {
        Self { chrome: Chrome::from_config(cfg), default: cfg.layout.default.trim().to_string() }
    }
}

/// Escribe en el texto de config.toml lo que cambió respecto de `file`, con el mismo cuidado que el
/// resto del panel (comentarios y columnas en su lugar). `None` si no hay nada que cambiar.
pub fn write_changes(text: &str, new: &Saved, file: &Saved) -> Result<Option<String>, String> {
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("config.toml: {e}"))?;
    let mut changed = false;
    let (n, f) = (&new.chrome, &file.chrome);
    if n.visible != f.visible {
        crate::settings::set(&mut doc, Some("sidebar"), "visible", n.visible.into())?;
        changed = true;
    }
    if n.side != f.side {
        crate::settings::set(&mut doc, Some("sidebar"), "side", n.side.as_str().into())?;
        changed = true;
    }
    if (n.width - f.width).abs() >= 0.5 {
        crate::settings::set(&mut doc, Some("sidebar"), "width", f64::from(n.width.round()).into())?;
        changed = true;
    }
    if n.rail != f.rail {
        crate::settings::set(&mut doc, Some("sidebar"), "style", style_str(n.rail).into())?;
        changed = true;
    }
    if new.default != file.default {
        crate::settings::set(&mut doc, Some("layout"), "default", new.default.as_str().into())?;
        changed = true;
    }
    Ok(changed.then(|| doc.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(n: &Node) -> Vec<PaneId> {
        leaves(n)
    }

    /// El árbol como texto, para comparar formas: `R(1,C(2,3))`.
    fn sketch(n: &Node) -> String {
        match n {
            Node::Leaf(id) => id.to_string(),
            Node::Split { dir, a, b, .. } => {
                let d = if *dir == Dir::Row { 'R' } else { 'C' };
                format!("{d}({},{})", sketch(a), sketch(b))
            }
        }
    }

    /// Las áreas de cada panel en un rectángulo de 1200×600.
    fn areas(n: &Node) -> Vec<(PaneId, eframe::egui::Rect)> {
        use eframe::egui::{Rect, pos2};
        let mut out = Vec::new();
        n.layout(Rect::from_min_max(pos2(0.0, 0.0), pos2(1200.0, 600.0)), &mut out, &mut Vec::new(), &mut Vec::new());
        out
    }

    #[test]
    fn featured_puts_the_focused_pane_big_on_the_left() {
        let tree = Shape::Columns.arrange(&[1, 2, 3]).unwrap();
        let order = order(Shape::Featured, &tree, 2);
        assert_eq!(order, vec![2, 1, 3]);
        let t = Shape::Featured.arrange(&order).unwrap();
        assert_eq!(sketch(&t), "R(2,C(1,3))");
        let a = areas(&t);
        assert!((a[0].1.width() - 720.0).abs() < 2.0, "{:?}", a[0].1);
        assert!((a[1].1.height() - a[2].1.height()).abs() < 2.0);
        // Con cinco, el grande y cuatro apilados.
        assert_eq!(sketch(&Shape::Featured.arrange(&[1, 2, 3, 4, 5]).unwrap()), "R(1,C(2,C(3,C(4,5))))");
        assert!(Shape::Featured.fits(&t));
        assert!(!Shape::Columns.fits(&t));
    }

    #[test]
    fn columns_and_stack_are_equal() {
        let t = Shape::Columns.arrange(&[1, 2, 3]).unwrap();
        let w: Vec<f32> = areas(&t).iter().map(|(_, r)| r.width()).collect();
        assert!(w.iter().all(|x| (x - 400.0).abs() < 2.0), "{w:?}");
        let t = Shape::Stack.arrange(&[1, 2, 3, 4]).unwrap();
        let h: Vec<f32> = areas(&t).iter().map(|(_, r)| r.height()).collect();
        assert!(h.iter().all(|x| (x - 150.0).abs() < 2.0), "{h:?}");
        assert_eq!(sketch(&t), "C(1,C(2,C(3,4)))");
        assert!(Shape::Stack.fits(&t) && !Shape::Grid.fits(&t));
    }

    #[test]
    fn grid_with_four_five_and_seven() {
        assert_eq!(sketch(&Shape::Grid.arrange(&[1, 2, 3, 4]).unwrap()), "C(R(1,2),R(3,4))");
        let five = Shape::Grid.arrange(&[1, 2, 3, 4, 5]).unwrap();
        assert_eq!(sketch(&five), "C(R(1,R(2,3)),R(4,5))");
        let a = areas(&five);
        assert!((a[0].1.width() - 400.0).abs() < 2.0 && (a[3].1.width() - 600.0).abs() < 2.0);
        assert_eq!(ids(&Shape::Grid.arrange(&[1, 2, 3, 4, 5, 6, 7]).unwrap()), vec![1, 2, 3, 4, 5, 6, 7]);
        assert_eq!([1, 2, 4, 5, 9, 10].map(grid_columns), [1, 2, 2, 3, 3, 4]);
        assert!(Shape::Grid.fits(&five));
    }

    #[test]
    fn missing_panes_are_counted_and_none_are_dropped() {
        assert_eq!(Shape::Featured.missing(1), 2);
        assert_eq!(Shape::Grid.missing(1), 3);
        assert_eq!(Shape::Grid.missing(6), 0);
        assert_eq!(Shape::Keep.missing(1), 0);
        // Con más paneles que la forma, entran todos.
        for shape in [Shape::Featured, Shape::Columns, Shape::Grid, Shape::Stack] {
            let all: Vec<PaneId> = (1..=8).collect();
            assert_eq!(ids(&shape.arrange(&all).unwrap()), all, "{shape:?}");
        }
        assert!(Shape::Keep.arrange(&[1, 2]).is_none());
        assert!(Shape::Grid.arrange(&[]).is_none());
    }

    #[test]
    fn a_plain_split_is_not_a_shape() {
        let mut t = Node::Leaf(1);
        t.split(1, 2, Dir::Row);
        t.split(2, 3, Dir::Row);
        // ⌘D dos veces: 1/2 y 1/4, no tres columnas iguales.
        assert!(!Shape::Columns.fits(&t));
        assert!(!Shape::Featured.fits(&Node::Leaf(1)));
    }

    /// Ancho angosto del sidebar normal (el «Compacto» de antes del riel).
    const NARROW: f32 = 180.0;

    fn full(side: Side, width: f32) -> Chrome {
        Chrome { visible: true, side, width, rail: false }
    }

    #[test]
    fn chrome_of_each_distribution() {
        let now = full(Side::Left, 300.0);
        let get = |id| find(id).unwrap().chrome(&now);
        assert_eq!(get("enfoque"), Chrome { visible: false, ..now });
        // Compacto es el riel y guarda el ancho para cuando se expanda.
        assert_eq!(get("compacto"), Chrome { rail: true, ..now });
        assert_eq!(get("derecha"), full(Side::Right, 300.0));
        // Un ancho propio se respeta; el angosto vuelve al de fábrica en Clásico, Derecha y Compacto.
        assert_eq!(get("clasico"), full(Side::Left, 300.0));
        let right_narrow = full(Side::Right, NARROW);
        assert_eq!(find("clasico").unwrap().chrome(&right_narrow), full(Side::Left, NORMAL_WIDTH));
        assert_eq!(find("derecha").unwrap().chrome(&right_narrow), full(Side::Right, NORMAL_WIDTH));
        // El riel se queda del lado en que estaba el sidebar.
        assert_eq!(
            find("compacto").unwrap().chrome(&right_narrow),
            Chrome { visible: true, side: Side::Right, width: NORMAL_WIDTH, rail: true }
        );
        assert_eq!(find("enfoque").unwrap().chrome(&right_narrow), Chrome { visible: false, ..right_narrow });
        // Desde el riel, Clásico y Derecha vuelven al sidebar normal con su ancho.
        let rail = Chrome { visible: true, side: Side::Right, width: 320.0, rail: true };
        assert_eq!(find("clasico").unwrap().chrome(&rail), full(Side::Left, 320.0));
        assert_eq!(find("derecha").unwrap().chrome(&rail), full(Side::Right, 320.0));
        assert_eq!(find("compacto").unwrap().chrome(&rail), rail);
        // Sin sidebar, el riel queda guardado para ⌘B.
        assert_eq!(find("enfoque").unwrap().chrome(&rail), Chrome { visible: false, ..rail });
    }

    #[test]
    fn pane_shapes_preserve_sidebar_side_and_width() {
        let rail = |side| Chrome { visible: true, side, width: NORMAL_WIDTH, rail: true };
        let states = [
            full(Side::Left, NORMAL_WIDTH),
            full(Side::Left, NARROW),
            full(Side::Left, 300.0),
            full(Side::Right, NORMAL_WIDTH),
            full(Side::Right, NARROW),
            full(Side::Right, 300.0),
            rail(Side::Left),
            rail(Side::Right),
            Chrome { visible: false, ..full(Side::Right, NARROW) },
            Chrome { visible: false, ..rail(Side::Right) },
        ];
        for state in states {
            for id in ["destacado", "columnas", "mosaico", "pila"] {
                let d = find(id).unwrap();
                assert_eq!(d.sidebar, Sidebar::Keep, "{id}");
                assert_eq!(d.chrome(&state), state, "{id} con {state:?}");
                assert!(d.chrome_matches(&state), "{id} debe aceptar {state:?}");
            }
            for d in DISTRIBUTIONS {
                assert!(d.chrome_matches(&d.chrome(&state)), "{} desde {state:?}", d.id);
            }
        }
        // Guardar tras elegir una forma con el riel a la derecha no toca `[sidebar]`.
        let text = "[sidebar]\nside = \"right\"\nstyle = \"rail\"\n";
        let file = Saved::from_config(&toml::from_str(text).unwrap());
        let picked = Saved { chrome: find("mosaico").unwrap().chrome(&file.chrome), default: String::new() };
        assert_eq!(write_changes(text, &picked, &file).unwrap(), None);
        let with_default = Saved { default: "mosaico".into(), ..picked };
        let out = write_changes(text, &with_default, &file).unwrap().unwrap();
        let saved = Saved::from_config(&toml::from_str(&out).unwrap());
        assert_eq!(saved.chrome, rail(Side::Right));
        assert_eq!(saved.default, "mosaico");
    }

    #[test]
    fn the_current_distribution_is_recognized() {
        let c = full(Side::Left, NORMAL_WIDTH);
        let hidden = Chrome { visible: false, ..c };
        let rail = Chrome { rail: true, ..c };
        let right = Chrome { side: Side::Right, ..c };
        let right_rail = Chrome { side: Side::Right, rail: true, ..c };

        assert_eq!(current(&c, &Node::Leaf(1)).map(|d| d.id), Some("clasico"));
        assert_eq!(current(&hidden, &Node::Leaf(1)).map(|d| d.id), Some("enfoque"));
        assert_eq!(current(&rail, &Node::Leaf(1)).map(|d| d.id), Some("compacto"));
        assert_eq!(current(&right_rail, &Node::Leaf(1)).map(|d| d.id), Some("compacto"));
        assert_eq!(current(&right, &Node::Leaf(1)).map(|d| d.id), Some("derecha"));
        // Un sidebar normal angosto (el compacto de antes) cuenta como Clásico.
        assert_eq!(current(&Chrome { width: NARROW, ..c }, &Node::Leaf(1)).map(|d| d.id), Some("clasico"));

        let shapes = [
            ("destacado", Shape::Featured.arrange(&[1, 2, 3]).unwrap()),
            ("columnas", Shape::Columns.arrange(&[1, 2, 3]).unwrap()),
            ("mosaico", Shape::Grid.arrange(&[1, 2, 3, 4]).unwrap()),
            ("pila", Shape::Stack.arrange(&[1, 2, 3]).unwrap()),
        ];
        for (expected, tree) in &shapes {
            for state in [c, right, rail, right_rail, hidden] {
                assert_eq!(current(&state, tree).map(|d| d.id), Some(*expected), "{expected} con {state:?}");
            }
        }

        assert_eq!(find("MOSAICO").map(|d| d.id), Some("mosaico"));
        assert!(find("otra").is_none());
    }

    #[test]
    fn distributions_have_names_in_every_language() {
        let mut seen = std::collections::HashSet::new();
        for lang in crate::i18n::Lang::ALL {
            crate::i18n::set(lang);
            for d in DISTRIBUTIONS {
                for k in [d.name_key(), d.desc_key()] {
                    assert_ne!(crate::i18n::t(k), k, "falta la traducción {k}");
                }
                seen.insert(d.id);
            }
        }
        crate::i18n::set(crate::i18n::Lang::Es);
        assert_eq!(seen.len(), DISTRIBUTIONS.len());
        assert!((6..=8).contains(&DISTRIBUTIONS.len()));
    }

    #[test]
    fn sidebar_side_and_default_come_from_the_config() {
        let cfg: Config = toml::from_str("[sidebar]\nside = \"right\"\nwidth = 900\n[layout]\ndefault = \"mosaico\"\n").unwrap();
        let s = Saved::from_config(&cfg);
        assert_eq!(s.chrome.side, Side::Right);
        assert_eq!(s.chrome.width, MAX_WIDTH);
        assert_eq!(s.default, "mosaico");
        let d = Saved::from_config(&Config::default());
        assert_eq!(d.chrome, full(Side::Left, NORMAL_WIDTH));
        assert!(d.default.is_empty());
        assert_eq!(Side::parse(" Derecha "), Side::Right);
        assert_eq!(Side::parse("arriba"), Side::Left);
        let rail: Config = toml::from_str("[sidebar]\nstyle = \" Riel \"\n").unwrap();
        assert!(Saved::from_config(&rail).chrome.rail);
        assert!(!parse_rail("full") && !parse_rail("") && parse_rail("rail"));
        assert_eq!((style_str(true), style_str(false)), ("rail", "full"));
    }

    #[test]
    fn saving_keeps_the_template_comments() {
        let text = crate::config::TEMPLATE;
        let cfg: Config = toml::from_str(text).unwrap();
        let file = Saved::from_config(&cfg);
        assert_eq!(write_changes(text, &file, &file).unwrap(), None);
        let new = Saved { chrome: find("derecha").unwrap().chrome(&file.chrome), default: "destacado".into() };
        let out = write_changes(text, &new, &file).unwrap().unwrap();
        let back = Saved::from_config(&toml::from_str(&out).unwrap());
        assert_eq!(back, new);
        // Solo cambió la línea del lado; `[layout]` ya estaba en la plantilla.
        let diff = text.lines().zip(out.lines()).filter(|(a, b)| a != b).count();
        assert_eq!(diff, 2, "{out}");
        assert_eq!(text.lines().count(), out.lines().count());
        let old = text.lines().find(|l| l.starts_with("side =")).unwrap();
        let line = out.lines().find(|l| l.starts_with("side =")).unwrap();
        assert_eq!(line.find('#'), old.find('#'));
        // Compacto (el riel) en la plantilla: solo cambia la línea de `style`, con su comentario en su lugar.
        let rail = Saved { chrome: find("compacto").unwrap().chrome(&file.chrome), default: String::new() };
        let out = write_changes(text, &rail, &file).unwrap().unwrap();
        assert_eq!(Saved::from_config(&toml::from_str(&out).unwrap()), rail);
        assert_eq!(text.lines().zip(out.lines()).filter(|(a, b)| a != b).count(), 1, "{out}");
        let old = text.lines().find(|l| l.starts_with("style =")).unwrap();
        let line = out.lines().find(|l| l.starts_with("style =")).unwrap();
        assert!(line.starts_with("style = \"rail\""), "{line}");
        assert_eq!(line.find('#'), old.find('#'));
        // Riel y sin sidebar, en una config sin esas tablas.
        let small = "# mía\n[font]\nsize = 14.0\n";
        let f = Saved::from_config(&toml::from_str(small).unwrap());
        let n = Saved { chrome: Chrome { visible: false, rail: true, ..f.chrome }, default: String::new() };
        let out = write_changes(small, &n, &f).unwrap().unwrap();
        assert!(out.starts_with("# mía\n[font]\nsize = 14.0\n"), "{out}");
        assert_eq!(Saved::from_config(&toml::from_str(&out).unwrap()), n);
    }
}
