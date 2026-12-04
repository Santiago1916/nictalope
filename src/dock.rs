//! Docked panels around the terminals (browser, notes, system metrics): which egui panel each one
//! goes in, which ones share a panel as tabs, the order they are drawn in and how big they may get.
//!
//! This is the part decided without drawing; `app/workspace_view.rs` draws it. A new docked panel
//! is a [`Panel`] variant here plus its body there: the layout code does not change.

/// A panel that docks beside or below the terminals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    SystemMetrics,
    Browser,
    Notes,
}

/// The edge of the terminal area a panel docks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Bottom,
}

/// An open panel: where it docks and its preferred size (width beside, height below).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Open {
    pub panel: Panel,
    pub edge: Edge,
    pub size: f32,
}

/// One egui panel on an edge, holding one docked panel or several as tabs.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    /// The egui id. egui keeps the size the user dragged by id, so these are the ids the panels
    /// had before this module existed.
    pub id: &'static str,
    pub edge: Edge,
    /// The panels in it, in tab order, with their preferred size.
    pub tabs: Vec<(Panel, f32)>,
}

/// Size limits of a slot for the room left on its axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sizing {
    pub default: f32,
    pub min: f32,
    pub max: f32,
}

/// Smallest size beside the terminals.
const SIDE_MIN: f32 = 260.0;
/// Width always left to the terminals by a panel beside them.
const SIDE_KEEP: f32 = 360.0;
/// Smallest height below the terminals.
const BOTTOM_MIN: f32 = 160.0;
/// Smallest height a bottom panel opens with.
const BOTTOM_OPEN_MIN: f32 = 180.0;
/// Height always left to the terminals by a panel below them.
const BOTTOM_KEEP: f32 = 180.0;

impl Panel {
    /// Browser and notes share one panel per edge (the inspector) and show as tabs when both are
    /// open; system metrics always has a panel of its own.
    pub fn shares(self) -> bool {
        matches!(self, Panel::Browser | Panel::Notes)
    }
}

/// Groups the open panels into slots. `open` is in drawing order: egui gives the first panel drawn
/// the outer edge of the window, so the order of `open` decides who is outermost. Panels that
/// share go in the slot of the first one on their edge.
pub fn plan(open: &[Open]) -> Vec<Slot> {
    let mut slots: Vec<Slot> = Vec::new();
    for o in open {
        let id = slot_id(o.panel, o.edge);
        match slots.iter_mut().find(|s| s.id == id) {
            Some(s) => s.tabs.push((o.panel, o.size)),
            None => slots.push(Slot { id, edge: o.edge, tabs: vec![(o.panel, o.size)] }),
        }
    }
    slots
}

fn slot_id(panel: Panel, edge: Edge) -> &'static str {
    match (panel, edge) {
        (p, Edge::Right) if p.shares() => "side-inspector",
        // Only the browser docks below today; the id is the one it always had.
        (p, Edge::Bottom) if p.shares() => "browser-panel-bottom",
        (p, Edge::Left) if p.shares() => "side-inspector-left",
        (_, Edge::Left) => "sysmetrics-panel-left",
        (_, Edge::Right) => "sysmetrics-panel-right",
        (_, Edge::Bottom) => "sysmetrics-panel-bottom",
    }
}

impl Slot {
    pub fn panels(&self) -> impl Iterator<Item = Panel> + '_ {
        self.tabs.iter().map(|(p, _)| *p)
    }

    pub fn has(&self, panel: Panel) -> bool {
        self.panels().any(|p| p == panel)
    }

    /// Whether its panels share it, so the app remembers which tab is in front.
    pub fn shared(&self) -> bool {
        self.panels().any(Panel::shares)
    }

    /// The tab in front: `preferred` when it is here, otherwise the first one.
    pub fn active(&self, preferred: Panel) -> Panel {
        if self.has(preferred) { preferred } else { self.tabs[0].0 }
    }

    /// Limits for the room left on its axis (width beside the terminals, height below), so a
    /// docked panel never squashes them. It opens at the preferred size of `active`.
    pub fn sizing(&self, active: Panel, room: f32) -> Sizing {
        let (min, open_min, keep) = match self.edge {
            Edge::Left | Edge::Right => (SIDE_MIN, SIDE_MIN, SIDE_KEEP),
            Edge::Bottom => (BOTTOM_MIN, BOTTOM_OPEN_MIN, BOTTOM_KEEP),
        };
        let max = (room - keep).max(min);
        let pref = self.tabs.iter().find(|(p, _)| *p == active).map_or(self.tabs[0].1, |(_, s)| *s);
        // `max(open_min).min(max)` rather than `clamp`: a very short window has `max < open_min`.
        Sizing { default: pref.max(open_min).min(max), min, max }
    }

    /// Whether another open panel shares this slot with `panel` (it is a tab, not the whole panel).
    pub fn shared_with_others(&self, panel: Panel) -> bool {
        self.has(panel) && self.tabs.len() > 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(panel: Panel, edge: Edge, size: f32) -> Open {
        Open { panel, edge, size }
    }

    #[test]
    fn browser_and_notes_share_the_inspector_as_tabs() {
        let slots = plan(&[open(Panel::Browser, Edge::Right, 520.0), open(Panel::Notes, Edge::Right, 400.0)]);
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].id, "side-inspector");
        assert_eq!(slots[0].panels().collect::<Vec<_>>(), [Panel::Browser, Panel::Notes]);
        assert!(slots[0].shared());
        assert!(slots[0].shared_with_others(Panel::Notes));
        assert!(!slots[0].shared_with_others(Panel::SystemMetrics));
    }

    #[test]
    fn system_metrics_stands_alone_and_outermost() {
        let slots = plan(&[
            open(Panel::SystemMetrics, Edge::Right, 400.0),
            open(Panel::Browser, Edge::Bottom, 300.0),
            open(Panel::Notes, Edge::Right, 400.0),
        ]);
        let ids: Vec<_> = slots.iter().map(|s| s.id).collect();
        assert_eq!(ids, ["sysmetrics-panel-right", "browser-panel-bottom", "side-inspector"]);
        assert!(!slots[0].shared());
        assert!(!slots[2].shared_with_others(Panel::Notes));
        let left = plan(&[open(Panel::SystemMetrics, Edge::Left, 400.0)]);
        assert_eq!((left[0].id, left[0].edge), ("sysmetrics-panel-left", Edge::Left));
    }

    #[test]
    fn the_preferred_tab_wins_when_it_is_open() {
        let both = &plan(&[open(Panel::Browser, Edge::Right, 520.0), open(Panel::Notes, Edge::Right, 400.0)])[0];
        assert_eq!(both.active(Panel::Notes), Panel::Notes);
        assert_eq!(both.active(Panel::Browser), Panel::Browser);
        let notes = &plan(&[open(Panel::Notes, Edge::Right, 400.0)])[0];
        assert_eq!(notes.active(Panel::Browser), Panel::Notes);
    }

    #[test]
    fn panels_never_squash_the_terminals() {
        let inspector = &plan(&[open(Panel::Browser, Edge::Right, 520.0), open(Panel::Notes, Edge::Right, 400.0)])[0];
        // Wide window: each tab opens at its own size; at most it leaves 360 px to the terminals.
        assert_eq!(inspector.sizing(Panel::Browser, 1200.0), Sizing { default: 520.0, min: 260.0, max: 840.0 });
        assert_eq!(inspector.sizing(Panel::Notes, 1200.0).default, 400.0);
        // Narrow window: never below 260 px, even if the terminals get less than 360.
        assert_eq!(inspector.sizing(Panel::Browser, 500.0), Sizing { default: 260.0, min: 260.0, max: 260.0 });
        let small = &plan(&[open(Panel::SystemMetrics, Edge::Right, 100.0)])[0];
        assert_eq!(small.sizing(Panel::SystemMetrics, 1200.0).default, 260.0);
    }

    #[test]
    fn bottom_panels_open_at_least_180_px_tall() {
        let bottom = &plan(&[open(Panel::Browser, Edge::Bottom, 100.0)])[0];
        assert_eq!(bottom.sizing(Panel::Browser, 800.0), Sizing { default: 180.0, min: 160.0, max: 620.0 });
        assert_eq!(bottom.sizing(Panel::Browser, 800.0).max, 620.0);
        let tall = &plan(&[open(Panel::Browser, Edge::Bottom, 700.0)])[0];
        assert_eq!(tall.sizing(Panel::Browser, 800.0).default, 620.0);
        // A very short window: the panel fits in what is left instead of failing.
        assert_eq!(tall.sizing(Panel::Browser, 300.0), Sizing { default: 160.0, min: 160.0, max: 160.0 });
    }
}
