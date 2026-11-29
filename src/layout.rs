//! Árbol de splits de una pestaña.

use eframe::egui;
use egui::{Rect, pos2, vec2};

pub type PaneId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// Paneles lado a lado (divisor vertical).
    Row,
    /// Paneles uno encima del otro (divisor horizontal).
    Column,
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

    /// Divide el panel `target`, poniendo `new` a la derecha/abajo.
    pub fn split(&mut self, target: PaneId, new: PaneId, dir: Dir) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                *self = Node::Split { dir, ratio: 0.5, a: Box::new(Node::Leaf(target)), b: Box::new(Node::Leaf(new)) };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => a.split(target, new, dir) || b.split(target, new, dir),
        }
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
