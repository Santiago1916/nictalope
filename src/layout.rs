//! Árbol de splits y arreglo de pestañas.

use eframe::egui;
use egui::{Pos2, Rect, pos2, vec2};

pub type PaneId = u64;

#[derive(Clone, Debug)]
pub struct Tab {
    pub root: Node,
    pub focused: PaneId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// Paneles lado a lado (divisor vertical).
    Row,
    /// Paneles uno encima del otro (divisor horizontal).
    Column,
}

/// Lado al que se acopla una pestaña o un panel al soltarlo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Left,
    Right,
    Top,
    Bottom,
}

impl Zone {
    /// Elige el borde más cercano dentro de `rect` en proporciones normalizadas.
    pub fn from_point(rect: Rect, pos: Pos2) -> Self {
        let w = rect.width().max(1.0);
        let h = rect.height().max(1.0);
        let fx = ((pos.x - rect.left()) / w).clamp(0.0, 1.0);
        let fy = ((pos.y - rect.top()) / h).clamp(0.0, 1.0);
        [(fx, Self::Left), (1.0 - fx, Self::Right), (fy, Self::Top), (1.0 - fy, Self::Bottom)]
            .into_iter()
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, z)| z)
            .unwrap_or(Self::Right)
    }

    /// Mitad de `rect` donde quedará el elemento al soltarlo.
    pub fn preview_rect(self, rect: Rect) -> Rect {
        match self {
            Self::Left => Rect::from_min_max(rect.min, pos2(rect.center().x, rect.bottom())),
            Self::Right => Rect::from_min_max(pos2(rect.center().x, rect.top()), rect.max),
            Self::Top => Rect::from_min_max(rect.min, pos2(rect.right(), rect.center().y)),
            Self::Bottom => Rect::from_min_max(pos2(rect.left(), rect.center().y), rect.max),
        }
    }

    pub fn split_dir(self) -> (Dir, bool) {
        match self {
            Self::Left => (Dir::Row, true),
            Self::Right => (Dir::Row, false),
            Self::Top => (Dir::Column, true),
            Self::Bottom => (Dir::Column, false),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Node {
    Leaf(PaneId),
    Split { dir: Dir, ratio: f32, a: Box<Node>, b: Box<Node> },
}

pub struct Divider {
    /// Zona sensible al arrastre.
    pub handle: Rect,
    /// Línea visible.
    pub line: Rect,
    /// Rect completo del split (para calcular el ratio).
    pub area: Rect,
    pub dir: Dir,
    /// Camino desde la raíz (false = a, true = b).
    pub path: Vec<bool>,
}

pub const GAP: f32 = 1.0;

impl Node {
    pub fn layout(&self, rect: Rect, panes: &mut Vec<(PaneId, Rect)>, dividers: &mut Vec<Divider>, path: &mut Vec<bool>) {
        match self {
            Node::Leaf(id) => panes.push((*id, rect)),
            Node::Split { dir, ratio, a, b } => {
                let (ra, rb, line) = match dir {
                    Dir::Row => {
                        let x = (rect.left() + rect.width() * ratio).round();
                        (
                            Rect::from_min_max(rect.min, pos2(x - GAP / 2.0, rect.bottom())),
                            Rect::from_min_max(pos2(x + GAP / 2.0, rect.top()), rect.max),
                            Rect::from_min_size(pos2(x - GAP / 2.0, rect.top()), vec2(GAP, rect.height())),
                        )
                    }
                    Dir::Column => {
                        let y = (rect.top() + rect.height() * ratio).round();
                        (
                            Rect::from_min_max(rect.min, pos2(rect.right(), y - GAP / 2.0)),
                            Rect::from_min_max(pos2(rect.left(), y + GAP / 2.0), rect.max),
                            Rect::from_min_size(pos2(rect.left(), y - GAP / 2.0), vec2(rect.width(), GAP)),
                        )
                    }
                };
                let handle = match dir {
                    Dir::Row => line.expand2(vec2(4.0, 0.0)),
                    Dir::Column => line.expand2(vec2(0.0, 4.0)),
                };
                dividers.push(Divider { handle, line, area: rect, dir: *dir, path: path.clone() });
                path.push(false);
                a.layout(ra, panes, dividers, path);
                path.pop();
                path.push(true);
                b.layout(rb, panes, dividers, path);
                path.pop();
            }
        }
    }

    pub fn leaves(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split { a, b, .. } => {
                a.leaves(out);
                b.leaves(out);
            }
        }
    }

    pub fn leaf_ids(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.leaves(&mut out);
        out
    }

    /// Divide el panel `target`, poniendo `new` a la derecha/abajo.
    pub fn split(&mut self, target: PaneId, new: PaneId, dir: Dir) -> bool {
        let zone = match dir {
            Dir::Row => Zone::Right,
            Dir::Column => Zone::Bottom,
        };
        self.insert_beside(target, Node::Leaf(new), zone)
    }

    /// Inserta `node` al lado del panel `target` en `zone`.
    pub fn insert_beside(&mut self, target: PaneId, node: Node, zone: Zone) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                let existing = Node::Leaf(*id);
                *self = existing.wrap(node, zone);
                true
            }
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => {
                if a.leaf_ids().contains(&target) {
                    a.insert_beside(target, node, zone)
                } else {
                    b.insert_beside(target, node, zone)
                }
            }
        }
    }

    /// Envuelve este subárbol poniendo `node` en `zone`.
    pub fn wrap(self, node: Node, zone: Zone) -> Node {
        let (dir, first) = zone.split_dir();
        let (a, b) = if first { (node, self) } else { (self, node) };
        Node::Split { dir, ratio: 0.5, a: Box::new(a), b: Box::new(b) }
    }

    /// Quita un panel. Devuelve `None` si el árbol queda vacío.
    pub fn remove(self, target: PaneId) -> Option<Node> {
        match self {
            Node::Leaf(id) => (id != target).then_some(Node::Leaf(id)),
            Node::Split { dir, ratio, a, b } => match (a.remove(target), b.remove(target)) {
                (Some(a), Some(b)) => Some(Node::Split { dir, ratio, a: Box::new(a), b: Box::new(b) }),
                (Some(x), None) | (None, Some(x)) => Some(x),
                (None, None) => None,
            },
        }
    }

    pub fn ratio_at(&mut self, path: &[bool]) -> Option<&mut f32> {
        match self {
            Node::Leaf(_) => None,
            Node::Split { ratio, a, b, .. } => match path.split_first() {
                None => Some(ratio),
                Some((false, rest)) => a.ratio_at(rest),
                Some((true, rest)) => b.ratio_at(rest),
            },
        }
    }
}

/// Reordena la pestaña `from` a la ranura `slot` (`0..=tabs.len()`), manteniendo la pestaña activa.
pub fn reorder_tabs(tabs: &mut Vec<Tab>, active: &mut usize, from: usize, slot: usize) -> bool {
    if from >= tabs.len() || slot > tabs.len() || slot == from || slot == from + 1 {
        return false;
    }
    let dest = if slot > from { slot - 1 } else { slot };
    let moved = tabs.remove(from);
    tabs.insert(dest, moved);
    if *active == from {
        *active = dest;
    } else if from < *active && dest >= *active {
        *active -= 1;
    } else if from > *active && dest <= *active {
        *active += 1;
    }
    true
}

/// Quita `id` de cualquier pestaña sin cerrarlo. Si su pestaña queda vacía, se elimina.
pub fn detach_pane_from_tabs(tabs: &mut Vec<Tab>, active: &mut usize, id: PaneId) -> bool {
    let Some(ti) = tabs.iter().position(|t| t.root.leaf_ids().contains(&id)) else { return false };
    let root = std::mem::replace(&mut tabs[ti].root, Node::Leaf(0));
    match root.remove(id) {
        Some(rest) => {
            let first = rest.leaf_ids()[0];
            let tab = &mut tabs[ti];
            tab.root = rest;
            if tab.focused == id {
                tab.focused = first;
            }
        }
        None => {
            tabs.remove(ti);
            if *active > ti || (*active >= tabs.len() && !tabs.is_empty()) {
                *active = active.saturating_sub(1);
            }
        }
    }
    true
}

/// Acopla `node` a la pestaña activa (al lado de `target` si pertenece a ella, o envolviendo la raíz).
pub fn attach_node_to_active(
    tabs: &mut Vec<Tab>,
    active: &mut usize,
    node: Node,
    target: Option<PaneId>,
    zone: Zone,
    focus: PaneId,
) {
    let Some(tab) = tabs.get_mut(*active) else {
        tabs.push(Tab { root: node, focused: focus });
        *active = tabs.len() - 1;
        return;
    };
    if let Some(target_id) = target
        && tab.root.leaf_ids().contains(&target_id)
        && tab.root.insert_beside(target_id, node.clone(), zone)
    {
        tab.focused = focus;
        return;
    }
    let old = std::mem::replace(&mut tab.root, Node::Leaf(0));
    tab.root = old.wrap(node, zone);
    tab.focused = focus;
}

/// Acopla la pestaña `tab_idx` (sea inactiva o la propia activa si hay al menos 2 pestañas) en `zone`.
pub fn attach_tab(tabs: &mut Vec<Tab>, active: &mut usize, tab_idx: usize, target: Option<PaneId>, zone: Zone) -> bool {
    if tab_idx >= tabs.len() || tabs.len() < 2 {
        return false;
    }
    let was_active = tab_idx == *active;
    let moved = tabs.remove(tab_idx);
    if was_active {
        // Se empareja con la pestaña vecina (la anterior si existía, o la que quedó en 0).
        *active = tab_idx.saturating_sub(1).min(tabs.len() - 1);
    } else if tab_idx < *active {
        *active -= 1;
    }
    let target = if was_active { None } else { target };
    attach_node_to_active(tabs, active, moved.root, target, zone, moved.focused);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf_tab(id: PaneId) -> Tab {
        Tab { root: Node::Leaf(id), focused: id }
    }

    #[test]
    fn split_and_remove() {
        let mut n = Node::Leaf(1);
        assert!(n.split(1, 2, Dir::Row));
        assert!(n.split(2, 3, Dir::Column));
        let mut l = Vec::new();
        n.leaves(&mut l);
        assert_eq!(l, vec![1, 2, 3]);
        let n = n.remove(2).unwrap();
        let mut l = Vec::new();
        n.leaves(&mut l);
        assert_eq!(l, vec![1, 3]);
        assert!(Node::Leaf(1).remove(1).is_none());
    }

    #[test]
    fn reorder_tabs_updates_order_and_active() {
        let mut tabs = vec![leaf_tab(10), leaf_tab(20), leaf_tab(30)];
        let mut active = 0;
        assert!(!reorder_tabs(&mut tabs, &mut active, 0, 0));
        assert!(!reorder_tabs(&mut tabs, &mut active, 0, 1));
        assert!(reorder_tabs(&mut tabs, &mut active, 0, 3));
        assert_eq!(tabs.iter().map(|t| t.focused).collect::<Vec<_>>(), vec![20, 30, 10]);
        assert_eq!(active, 2);

        // Mover una pestaña delante de la activa corre el índice activo sin cambiar qué pestaña se ve.
        assert!(reorder_tabs(&mut tabs, &mut active, 0, 3));
        assert_eq!(tabs.iter().map(|t| t.focused).collect::<Vec<_>>(), vec![30, 10, 20]);
        assert_eq!(active, 1);
        assert_eq!(tabs[active].focused, 10);
    }

    #[test]
    fn attach_active_and_inactive_tabs_to_side() {
        // Arrastrar la pestaña ACTIVA (índice 1) al lado derecho la deja a la derecha junto a la 0.
        let mut tabs = vec![leaf_tab(1), leaf_tab(2)];
        let mut active = 1;
        assert!(attach_tab(&mut tabs, &mut active, 1, None, Zone::Right));
        assert_eq!(tabs.len(), 1);
        assert_eq!(active, 0);
        assert_eq!(tabs[0].focused, 2);
        assert_eq!(tabs[0].root.leaf_ids(), vec![1, 2]);

        // Arrastrar la pestaña ACTIVA (índice 0) al lado izquierdo la deja a la izquierda junto a la 1.
        let mut tabs = vec![leaf_tab(1), leaf_tab(2)];
        let mut active = 0;
        assert!(attach_tab(&mut tabs, &mut active, 0, None, Zone::Left));
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].focused, 1);
        assert_eq!(tabs[0].root.leaf_ids(), vec![1, 2]);

        // Con una sola pestaña no hay otra pestaña con qué dividir.
        let mut single = vec![leaf_tab(1)];
        let mut active = 0;
        assert!(!attach_tab(&mut single, &mut active, 0, None, Zone::Right));
    }

    #[test]
    fn attach_tab_targets_specific_pane_in_split() {
        let mut root = Node::Leaf(1);
        root.split(1, 2, Dir::Row);
        let mut tabs = vec![Tab { root, focused: 1 }, leaf_tab(3)];
        let mut active = 0;
        // Soltar la pestaña 3 a la izquierda del panel 2 deja [1, 3, 2].
        assert!(attach_tab(&mut tabs, &mut active, 1, Some(2), Zone::Left));
        assert_eq!(tabs[0].root.leaf_ids(), vec![1, 3, 2]);
        assert_eq!(tabs[0].focused, 3);
    }
}
