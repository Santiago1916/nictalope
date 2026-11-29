//! Orquestar varios agentes: mandar lo mismo a varios paneles, encolar prompts que salen cuando el
//! agente termina, y pasarle la última respuesta de un agente a otro.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use crate::layout::PaneId;

/// Cuánto espera el Enter después del pegado: si va pegado, la TUI lo toma como salto de línea.
pub const ENTER_DELAY: Duration = Duration::from_millis(600);
/// Respiro entre el `Stop` del agente y el siguiente prompt de la cola (que termine de cerrar el turno).
pub const QUEUE_DELAY: Duration = Duration::from_millis(800);
/// Tope de lo que se pasa en un relevo (una respuesta enorme no cabe bien en un prompt).
pub const RELAY_MAX_CHARS: usize = 30_000;

/// Lo que toca hacer en un panel cuando llega su hora.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Pegar el texto (y después mandar el Enter aparte).
    Paste(String),
    /// Lo mismo, pero sale de la cola, de un relevo o de la verificación (no de una acción tuya en
    /// ese momento): solo se pega si en el panel sigue corriendo un agente.
    Queued(String),
    Enter,
}

impl Step {
    /// El texto de un pegado (de cualquier origen).
    pub fn text(&self) -> Option<&str> {
        match self {
            Step::Paste(t) | Step::Queued(t) => Some(t),
            Step::Enter => None,
        }
    }
}

/// Envíos pendientes: el pegado y su Enter separado, para uno o varios paneles a la vez.
#[derive(Default)]
pub struct Outbox {
    items: Vec<(PaneId, Instant, Step)>,
}

impl Outbox {
    /// Pegar `text` en `pane` a partir de `at`; el Enter sale `ENTER_DELAY` después.
    pub fn paste_at(&mut self, pane: PaneId, text: String, at: Instant) {
        self.items.push((pane, at, Step::Paste(text)));
    }

    /// Como `paste_at`, para lo que sale de la cola, un relevo o la verificación (ver `Step::Queued`).
    pub fn paste_queued_at(&mut self, pane: PaneId, text: String, at: Instant) {
        self.items.push((pane, at, Step::Queued(text)));
    }

    pub fn enter_at(&mut self, pane: PaneId, at: Instant) {
        self.items.push((pane, at, Step::Enter));
    }

    /// Saca lo que ya venció, en el orden en que se pidió. Por cada pegado agenda su Enter.
    pub fn due(&mut self, now: Instant) -> Vec<(PaneId, Step)> {
        let mut out = Vec::new();
        let mut keep = Vec::new();
        for (pane, at, step) in std::mem::take(&mut self.items) {
            if at <= now {
                if step.text().is_some() {
                    keep.push((pane, now + ENTER_DELAY, Step::Enter));
                }
                out.push((pane, step));
            } else {
                keep.push((pane, at, step));
            }
        }
        self.items = keep;
        out
    }

    /// Cuándo hay que volver a mirar.
    pub fn next_wake(&self) -> Option<Instant> {
        self.items.iter().map(|(_, at, _)| *at).min()
    }

    /// Quita el último Enter agendado para `pane` (el de un pegado que quedó retenido).
    pub fn drop_latest_enter(&mut self, pane: PaneId) {
        let last = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, (p, _, s))| *p == pane && *s == Step::Enter)
            .max_by_key(|(_, (_, at, _))| *at)
            .map(|(i, _)| i);
        if let Some(i) = last {
            self.items.remove(i);
        }
    }

    pub fn forget(&mut self, pane: PaneId) {
        self.items.retain(|(p, _, _)| *p != pane);
    }
}

/// Cola por panel: «cuando termines, haz X». Sale uno por cada `Stop` del agente.
#[derive(Default)]
pub struct Queues {
    map: HashMap<PaneId, VecDeque<String>>,
}

impl Queues {
    pub fn push(&mut self, pane: PaneId, text: String) {
        self.map.entry(pane).or_default().push_back(text);
    }

    /// Devuelve un prompt al principio de la cola (salió y no se pudo pegar).
    pub fn push_front(&mut self, pane: PaneId, text: String) {
        self.map.entry(pane).or_default().push_front(text);
    }

    pub fn pop(&mut self, pane: PaneId) -> Option<String> {
        let q = self.map.get_mut(&pane)?;
        let next = q.pop_front();
        if q.is_empty() {
            self.map.remove(&pane);
        }
        next
    }

    pub fn len(&self, pane: PaneId) -> usize {
        self.map.get(&pane).map_or(0, VecDeque::len)
    }

    pub fn items(&self, pane: PaneId) -> Vec<String> {
        self.map.get(&pane).map(|q| q.iter().cloned().collect()).unwrap_or_default()
    }

    pub fn remove(&mut self, pane: PaneId, index: usize) {
        if let Some(q) = self.map.get_mut(&pane) {
            q.remove(index);
            if q.is_empty() {
                self.map.remove(&pane);
            }
        }
    }

    /// Vacía la cola de un panel (o la olvida, si el panel se cerró).
    pub fn clear(&mut self, pane: PaneId) {
        self.map.remove(&pane);
    }
}

/// Paneles elegidos en el sidebar (⌘ + clic), en el orden en que se eligieron.
#[derive(Default)]
pub struct Picked {
    ids: Vec<PaneId>,
}

impl Picked {
    pub fn toggle(&mut self, id: PaneId) {
        match self.ids.iter().position(|x| *x == id) {
            Some(i) => {
                self.ids.remove(i);
            }
            None => self.ids.push(id),
        }
    }

    pub fn contains(&self, id: PaneId) -> bool {
        self.ids.contains(&id)
    }

    /// Quita los que ya no existen.
    pub fn retain(&mut self, alive: impl Fn(PaneId) -> bool) {
        self.ids.retain(|id| alive(*id));
    }

    pub fn ids(&self) -> &[PaneId] {
        &self.ids
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn clear(&mut self) {
        self.ids.clear();
    }
}

/// El prompt del relevo: un encabezado corto y la respuesta del otro agente (recortada si es enorme).
pub fn relay_prompt(header: &str, answer: &str, cut_note: &str) -> String {
    let answer = answer.trim();
    let body: String = answer.chars().take(RELAY_MAX_CHARS).collect();
    if body.len() < answer.len() { format!("{header}\n\n{body}\n\n{cut_note}") } else { format!("{header}\n\n{body}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_latest_enter_keeps_older_ones() {
        let mut o = Outbox::default();
        let now = Instant::now();
        o.enter_at(1, now);
        o.paste_at(1, "x".into(), now);
        o.paste_at(2, "y".into(), now);
        let due = o.due(now);
        assert_eq!(due.len(), 3);
        // Quedan los Enter de los dos pegados; se quita el del panel 1 y el del 2 sigue.
        o.drop_latest_enter(1);
        let later = o.due(now + ENTER_DELAY);
        assert_eq!(later, vec![(2, Step::Enter)]);
    }

    #[test]
    fn queued_pastes_keep_their_origin_and_get_their_enter() {
        let t0 = Instant::now();
        let mut o = Outbox::default();
        o.paste_queued_at(4, "siguiente".into(), t0);
        o.paste_at(5, "ls".into(), t0);
        let due = o.due(t0);
        assert_eq!(due, vec![(4, Step::Queued("siguiente".into())), (5, Step::Paste("ls".into()))]);
        assert_eq!(due[0].1.text(), Some("siguiente"));
        assert_eq!(Step::Enter.text(), None);
        assert_eq!(o.due(t0 + ENTER_DELAY), vec![(4, Step::Enter), (5, Step::Enter)]);
    }

    #[test]
    fn a_prompt_that_could_not_go_returns_first() {
        let mut q = Queues::default();
        q.push(3, "b".into());
        q.push_front(3, "a".into());
        assert_eq!(q.pop(3).as_deref(), Some("a"));
        assert_eq!(q.pop(3).as_deref(), Some("b"));
        assert_eq!(q.len(3), 0);
    }

    #[test]
    fn outbox_pastes_then_enters_each_pane() {
        let t0 = Instant::now();
        let mut o = Outbox::default();
        o.paste_at(1, "git pull".into(), t0);
        o.paste_at(2, "git pull".into(), t0);
        o.paste_at(3, "/compact".into(), t0 + Duration::from_secs(5));
        assert_eq!(o.due(t0), vec![(1, Step::Paste("git pull".into())), (2, Step::Paste("git pull".into()))]);
        // Los Enter quedan para después, no en el mismo cuadro que el pegado.
        assert!(o.due(t0).is_empty());
        assert_eq!(o.next_wake(), Some(t0 + ENTER_DELAY));
        assert_eq!(o.due(t0 + ENTER_DELAY), vec![(1, Step::Enter), (2, Step::Enter)]);
        o.forget(3);
        assert_eq!(o.next_wake(), None);
    }

    #[test]
    fn queue_drains_one_per_stop() {
        let mut q = Queues::default();
        q.push(7, "corre los tests".into());
        q.push(7, "haz commit".into());
        assert_eq!(q.len(7), 2);
        assert_eq!(q.pop(7).as_deref(), Some("corre los tests"));
        assert_eq!(q.len(7), 1);
        assert_eq!(q.pop(7).as_deref(), Some("haz commit"));
        assert_eq!(q.pop(7), None);
        assert_eq!(q.len(7), 0);
        q.push(7, "a".into());
        q.push(7, "b".into());
        q.remove(7, 0);
        assert_eq!(q.items(7), vec!["b".to_string()]);
        q.clear(7);
        assert_eq!(q.len(7), 0);
    }

    #[test]
    fn picked_keeps_order_and_toggles() {
        let mut p = Picked::default();
        p.toggle(3);
        p.toggle(1);
        p.toggle(5);
        p.toggle(1);
        assert_eq!(p.ids(), &[3, 5]);
        p.retain(|id| id != 5);
        assert_eq!(p.ids(), &[3]);
        assert!(p.contains(3) && !p.contains(5));
    }

    #[test]
    fn relay_has_header_and_cuts_huge_answers() {
        assert_eq!(relay_prompt("Otro agente respondió esto:", "  hola\n", "(recortado)"), "Otro agente respondió esto:\n\nhola");
        let big = "ñ".repeat(RELAY_MAX_CHARS + 10);
        let p = relay_prompt("H", &big, "(recortado)");
        assert!(p.ends_with("(recortado)"));
        assert_eq!(p.chars().filter(|c| *c == 'ñ').count(), RELAY_MAX_CHARS);
    }
}
