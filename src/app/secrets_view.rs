//! Seguridad de pegado y guardia de secretos: lo que se copia, se pega o se manda a un agente pasa
//! por aquí. Si son varias líneas para un shell, o trae una API key, se pide confirmación (con la
//! opción de mandarlo tapado). La detección vive en `secrets_guard.rs`.

use super::*;
use crate::secrets_guard::{self, Found};
use std::collections::{HashSet, VecDeque};

/// Cuánto se muestran los secretos tapados con ⌘⌥V o ⌘ + clic.
pub(super) const REVEAL: Duration = Duration::from_secs(10);

/// Adónde iba el texto retenido.
#[derive(PartialEq, Eq)]
pub(super) enum Sink {
    /// Al portapapeles.
    Copy,
    /// Pegado en un panel, sin Enter.
    Paste(PaneId),
    /// A uno o varios agentes: pegado y su Enter aparte.
    Send(Vec<PaneId>),
    /// Al Claude conectado por el IDE (⌘⌥K, «mandar a Claude»), como selección del terminal `PaneId`.
    Ide(PaneId),
}

/// Un texto esperando confirmación.
pub(super) struct Held {
    sink: Sink,
    text: String,
    /// Varias líneas que irían a un shell (cada una se ejecuta al pegarse).
    multiline: bool,
    found: Vec<Found>,
    /// Borrador del compositor que se borra si se termina mandando.
    draft: Option<PaneId>,
}

#[derive(Default)]
pub(super) struct Guard {
    /// Lo que espera confirmación (la terminal rápida tiene su propia fila y la intercambia al dibujarse).
    pub(super) held: VecDeque<Held>,
    pub screen: secrets_guard::Screen,
    /// Textos que ya se confirmaron (su huella): no se vuelve a preguntar por ellos.
    approved: HashSet<u64>,
    /// El gancho de demo ya corrió.
    dev_done: bool,
    /// Demo: la respuesta del diálogo (`anyway`, `masked`, `cancel`) y desde cuándo darla.
    dev_choice: Option<(Instant, String)>,
}

/// Saca de la fila lo que iba a un panel que ya no existe (una copia al portapapeles sigue valiendo).
pub(super) fn forget_pane(held: &mut VecDeque<Held>, dead: PaneId) {
    held.retain_mut(|h| match &mut h.sink {
        Sink::Copy => true,
        // Una selección que iba a Claude como de ese panel ya no tiene de dónde salir.
        Sink::Paste(id) | Sink::Ide(id) => *id != dead,
        Sink::Send(ids) => {
            ids.retain(|id| *id != dead);
            !ids.is_empty()
        }
    });
}

fn fingerprint(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// «Esto parece una API key de GitHub.» (y cuántos hay, si son varios).
fn describe(found: &[Found]) -> String {
    let Some(f) = found.first() else { return String::new() };
    let mut s = match (f.kind.provider(), f.kind) {
        (Some(p), _) => tf("secrets.found.provider", &[("kind", p)]),
        (None, secrets_guard::Kind::PrivateKey) => t("secrets.found.private_key").to_string(),
        (None, secrets_guard::Kind::Jwt) => t("secrets.found.jwt").to_string(),
        (None, _) => tf("secrets.found.assignment", &[("name", &f.name)]),
    };
    if found.len() > 1 {
        s.push(' ');
        s.push_str(&tf("secrets.more", &[("n", &found.len().to_string())]));
    }
    s
}

impl App {
    /// Los secretos por los que hay que preguntar (ninguno si el aviso está apagado o ya se aceptó).
    fn secrets_to_confirm(&self, text: &str) -> Vec<Found> {
        if !self.cfg.secrets.warn || self.guard.approved.contains(&fingerprint(text)) {
            return Vec::new();
        }
        secrets_guard::find(text)
    }

    fn hold(&mut self, sink: Sink, text: String, multiline: bool, found: Vec<Found>, draft: Option<PaneId>) {
        // Lo mismo, al mismo lugar, ya está esperando (dos ⌘⌥K seguidos, un programa que repite su OSC 52).
        if self.guard.held.iter().any(|h| h.sink == sink && h.text == text) {
            return;
        }
        self.guard.held.push_back(Held { sink, text, multiline, found, draft });
        self.ctx.request_repaint();
    }

    /// Copia al portapapeles, salvo que traiga un secreto: entonces pregunta (y devuelve `false`).
    pub(super) fn copy_guarded(&mut self, text: String) -> bool {
        let found = self.secrets_to_confirm(&text);
        if found.is_empty() {
            self.ctx.copy_text(text);
            true
        } else {
            self.hold(Sink::Copy, text, false, found, None);
            false
        }
    }

    /// Pega en el panel. Pregunta antes si son varias líneas para un shell (`shell_lines`) o trae un secreto.
    pub(super) fn paste_guarded(&mut self, id: PaneId, text: String, shell_lines: bool) {
        let found = self.secrets_to_confirm(&text);
        if found.is_empty() && !shell_lines {
            if let Some(p) = self.panes.get_mut(&id) {
                p.paste(&text);
            }
        } else {
            self.hold(Sink::Paste(id), text, shell_lines, found, None);
        }
    }

    /// Si lo que va a los agentes trae un secreto, queda retenido hasta que se confirme: `true`.
    pub(super) fn hold_send(&mut self, ids: Vec<PaneId>, text: &str, draft: Option<PaneId>) -> bool {
        let found = self.secrets_to_confirm(text);
        if found.is_empty() {
            return false;
        }
        self.hold(Sink::Send(ids), text.to_string(), false, found, draft);
        true
    }

    /// Lo mismo, para un pegado sin Enter (`nictalope send` sin `--enter`).
    pub(super) fn hold_paste(&mut self, id: PaneId, text: &str) -> bool {
        let found = self.secrets_to_confirm(text);
        if found.is_empty() {
            return false;
        }
        self.hold(Sink::Paste(id), text.to_string(), false, found, None);
        true
    }

    /// Lo mismo, para la selección que va al Claude del IDE (⌘⌥K).
    pub(super) fn hold_ide(&mut self, source: PaneId, text: &str) -> bool {
        let found = self.secrets_to_confirm(text);
        if found.is_empty() {
            return false;
        }
        self.hold(Sink::Ide(source), text.to_string(), false, found, None);
        true
    }

    fn deliver(&mut self, h: Held, text: String) {
        match h.sink {
            Sink::Ide(source) => self.ide_select(source, &text),
            Sink::Copy => self.ctx.copy_text(text),
            Sink::Paste(id) => {
                if let Some(p) = self.panes.get_mut(&id) {
                    p.paste(&text);
                }
            }
            Sink::Send(ids) => {
                let enter = Instant::now() + crate::orchestrate::ENTER_DELAY;
                for id in ids {
                    // Confirmado el secreto, el freno de gasto sigue mandando: retenido, va a su cola.
                    if self.budget_gate_send(id, &text) {
                        continue;
                    }
                    if let Some(p) = self.panes.get_mut(&id) {
                        p.paste(&text);
                        self.orch.outbox.enter_at(id, enter);
                    }
                }
                if let Some(d) = h.draft {
                    self.drafts.remove(&d);
                    self.prompt_history.push(&text);
                }
            }
        }
    }

    /// ⌘⌥V: los secretos tapados se ven unos segundos (otra vez: se tapan de nuevo).
    pub(super) fn toggle_reveal_secrets(&mut self) {
        if self.guard.screen.revealed().is_some() {
            self.guard.screen.hide();
            self.toast(t("secrets.hidden"));
        } else {
            self.reveal_secrets();
        }
    }

    pub(super) fn reveal_secrets(&mut self) {
        self.guard.screen.reveal(REVEAL);
        self.ctx.request_repaint_after(REVEAL);
        self.toast(tf("secrets.revealed", &[("s", &REVEAL.as_secs().to_string())]));
    }

    /// La confirmación: varias líneas para un shell (lo que se va a correr) y/o los secretos que trae.
    pub(super) fn paste_confirm(&mut self, ui: &mut egui::Ui) {
        let Some(h) = self.guard.held.front() else { return };
        let text = h.text.clone();
        let lines: Vec<&str> = text.lines().collect();
        let risky = h.multiline
            && ["sudo ", "rm -rf", "| sh", "| bash", "|sh", "|bash", "curl ", "chmod 777", "mkfs", "dd if="]
                .iter()
                .any(|k| text.contains(k));
        let secret = !h.found.is_empty();
        // Lo que se muestra va tapado: el diálogo no debe dejar a la vista lo que protege.
        let preview = if secret { secrets_guard::redact(&text) } else { text.clone() };
        let (anyway, masked, ask, body) = match &h.sink {
            Sink::Copy => ("secrets.copy_anyway", "secrets.copy_masked", "secrets.ask.copy", "secrets.body.copy"),
            Sink::Paste(_) if h.multiline => ("paste.ok", "secrets.paste_masked", "secrets.ask.paste", "paste.body"),
            Sink::Paste(_) => ("secrets.paste_anyway", "secrets.paste_masked", "secrets.ask.paste", "secrets.body.paste"),
            Sink::Send(_) | Sink::Ide(_) => {
                ("secrets.send_anyway", "secrets.send_masked", "secrets.ask.send", "secrets.body.send")
            }
        };
        let targets = match &h.sink {
            Sink::Send(ids) if ids.len() > 1 => {
                let names: Vec<String> = ids.iter().map(|id| self.display_name(*id)).collect();
                Some(tf("secrets.targets", &[("list", &names.join(", "))]))
            }
            _ => None,
        };
        let title = if h.multiline {
            tf("paste.title", &[("n", &lines.len().to_string())])
        } else {
            format!("{} {}", describe(&h.found), t(ask))
        };
        let warning = (h.multiline && secret).then(|| describe(&h.found));
        let danger = self.kit().danger;
        let mut choice: Option<Option<bool>> = None;
        let frame = egui::Frame::new()
            .fill(self.ui.bg)
            .stroke(Stroke::new(1.0, if risky || secret { danger } else { self.ui.accent.gamma_multiply(0.5) }))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(18));
        let resp = egui::Modal::new(Id::unique("paste-confirm")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(460.0);
            ui.label(ui_kit::bold(title, ui_kit::TEXT_HEADING).color(self.ui.text));
            ui.label(RichText::new(t(body)).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
            if risky {
                ui.label(RichText::new(t("paste.risky")).size(ui_kit::TEXT_SMALL).color(danger));
            }
            if let Some(w) = warning {
                ui.label(RichText::new(w).size(ui_kit::TEXT_SMALL).color(danger));
            }
            if let Some(tg) = targets {
                ui.label(RichText::new(tg).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
            }
            ui.add_space(8.0);
            egui::Frame::new().fill(self.theme.bg).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(
                ui,
                |ui| {
                    let lines: Vec<&str> = preview.lines().collect();
                    for l in lines.iter().take(8) {
                        ui.label(RichText::new(*l).monospace().size(ui_kit::TEXT_SMALL).color(self.theme.fg));
                    }
                    if lines.len() > 8 {
                        ui.label(
                            RichText::new(tf("paste.more", &[("n", &(lines.len() - 8).to_string())]))
                                .size(ui_kit::TEXT_SMALL)
                                .color(self.ui.muted),
                        );
                    }
                },
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new(RichText::new(t(anyway)).size(ui_kit::TEXT_BODY)).fill(lift(self.ui.surface, 0.05)))
                    .clicked()
                {
                    choice = Some(Some(false));
                }
                if secret
                    && ui
                        .add(
                            egui::Button::new(RichText::new(t(masked)).size(ui_kit::TEXT_BODY)).fill(lift(self.ui.surface, 0.05)),
                        )
                        .clicked()
                {
                    choice = Some(Some(true));
                }
                if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                    choice = Some(None);
                }
            });
        });
        if resp.should_close() && choice.is_none() {
            choice = Some(None);
        }
        if let Some((at, c)) = self.guard.dev_choice.take_if(|(at, _)| Instant::now() >= *at) {
            let _ = at;
            choice = Some(match c.as_str() {
                "anyway" => Some(false),
                "masked" => Some(true),
                _ => None,
            });
        }
        // None: cancelar; Some(false): tal cual; Some(true): con los secretos tapados.
        let Some(choice) = choice else { return };
        let Some(h) = self.guard.held.pop_front() else { return };
        match choice {
            None => {
                if let Some(d) = h.draft {
                    self.toast(tf("secrets.kept_draft", &[("agent", &self.display_name(d))]));
                }
            }
            Some(false) => {
                self.guard.approved.insert(fingerprint(&h.text));
                let text = h.text.clone();
                self.deliver(h, text);
            }
            Some(true) => {
                let text = secrets_guard::redact(&h.text);
                self.deliver(h, text);
            }
        }
    }

    /// NICTALOPE_DEMO_SECRETS="select:1,copy" a los NICTALOPE_DEMO_SECRETS_MS (4000): selecciona
    /// la fila 1 de la pantalla y la copia como ⌘C (pasa por el teclado real). También
    /// `paste:texto` (como ⌘V), `reveal` y `choose:anyway|masked|cancel` (responde el diálogo
    /// NICTALOPE_DEMO_SECRETS_CHOICE_MS después, 800 por defecto). Para probar el aviso y las capturas.
    pub(super) fn secrets_dev_hooks(&mut self, t: Duration) {
        let ms = std::env::var("NICTALOPE_DEMO_SECRETS_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(4000);
        if self.guard.dev_done || t < Duration::from_millis(ms) {
            return;
        }
        self.guard.dev_done = true;
        let Ok(spec) = std::env::var("NICTALOPE_DEMO_SECRETS") else { return };
        let mut events = Vec::new();
        for step in spec.split(',') {
            match step {
                "copy" => events.push(egui::Event::Copy),
                "reveal" => self.reveal_secrets(),
                s if s.starts_with("choose:") => {
                    let ms = std::env::var("NICTALOPE_DEMO_SECRETS_CHOICE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(800);
                    let at = Instant::now() + Duration::from_millis(ms);
                    self.guard.dev_choice = Some((at, s["choose:".len()..].to_string()));
                    self.ctx.request_repaint_after(Duration::from_millis(ms));
                }
                s if s.starts_with("paste:") => events.push(egui::Event::Paste(s["paste:".len()..].to_string())),
                s if s.starts_with("select:") => {
                    use alacritty_terminal::grid::Dimensions;
                    use alacritty_terminal::index::{Column, Line, Point, Side};
                    use alacritty_terminal::selection::{Selection, SelectionType};
                    let Ok(row) = s["select:".len()..].parse::<i32>() else { continue };
                    let Some(p) = self.focused_id().and_then(|id| self.panes.get(&id)) else { continue };
                    let mut term = p.term.lock();
                    let line = Line(row - term.grid().display_offset() as i32);
                    let last = Column(term.columns().saturating_sub(1));
                    let mut sel = Selection::new(SelectionType::Lines, Point::new(line, Column(0)), Side::Left);
                    sel.update(Point::new(line, last), Side::Right);
                    term.selection = Some(sel);
                }
                _ => {}
            }
        }
        self.ctx.input_mut(|i| i.events.extend(events));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(sink: Sink) -> Held {
        Held { sink, text: "x".into(), multiline: false, found: Vec::new(), draft: None }
    }

    #[test]
    fn a_dead_pane_loses_what_was_held_for_it() {
        let mut q: VecDeque<Held> = [
            held(Sink::Paste(3)),
            held(Sink::Copy),
            held(Sink::Paste(4)),
            held(Sink::Send(vec![3, 5])),
            held(Sink::Send(vec![3])),
            held(Sink::Ide(3)),
            held(Sink::Ide(4)),
        ]
        .into();
        forget_pane(&mut q, 3);
        let left: Vec<String> = q
            .iter()
            .map(|h| match &h.sink {
                Sink::Copy => "copy".to_string(),
                Sink::Paste(id) => format!("paste {id}"),
                Sink::Send(ids) => format!("send {ids:?}"),
                Sink::Ide(id) => format!("ide {id}"),
            })
            .collect();
        assert_eq!(left, ["copy", "paste 4", "send [5]", "ide 4"]);
    }
}
