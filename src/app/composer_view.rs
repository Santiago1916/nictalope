//! El compositor flotante: escribir un prompt largo con el ratón, `@archivos`, biblioteca e historial.

use super::*;
use crate::composer::{self, Composer, Source};
use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;

const TEXT_ID: &str = "composer-text";

impl App {
    /// Abre el compositor para el panel enfocado (o lo cierra, guardando el borrador).
    pub(super) fn toggle_composer(&mut self) {
        if let Some(c) = self.composer.take() {
            self.keep_draft(c);
            return;
        }
        let Some(id) = self.focused_id() else { return };
        let cwd = self.procs.get(&id).and_then(|x| x.cwd.clone());
        let mut text = self.drafts.remove(&id).unwrap_or_default();
        // Si había algo seleccionado en el terminal (un error, por ejemplo), entra como contexto.
        if let Some(sel) = self.panes.get(&id).and_then(|p| p.selection_text()).filter(|s| !s.trim().is_empty()) {
            let quoted = format!("```\n{}\n```\n\n", sel.trim_end());
            text = if text.is_empty() { quoted } else { format!("{text}\n\n{quoted}") };
        }
        self.hints = None;
        self.term_search.close();
        self.composer = Some(Composer::new(id, cwd, text));
    }

    fn keep_draft(&mut self, c: Composer) {
        if !self.panes.contains_key(&c.pane) || c.text.trim().is_empty() {
            self.drafts.remove(&c.pane);
        } else {
            self.drafts.insert(c.pane, c.text);
        }
    }

    pub(super) fn close_composer(&mut self) {
        if let Some(c) = self.composer.take() {
            let pane = c.pane;
            self.keep_draft(c);
            self.focus_pane(pane);
        }
    }

    /// Pega el prompt en el panel; el Enter va aparte para que la TUI no lo tome como salto de línea.
    pub(super) fn send_composer(&mut self) {
        let Some(c) = self.composer.take() else { return };
        let text = c.text.trim_end().to_string();
        if text.trim().is_empty() {
            self.composer = Some(c);
            return;
        }
        let name = self.display_name(c.pane);
        // Trae un secreto: el borrador queda guardado mientras se confirma.
        if self.hold_send(vec![c.pane], &text, Some(c.pane)) {
            self.drafts.insert(c.pane, text);
            self.focus_pane(c.pane);
            return;
        }
        if let Some(p) = self.panes.get_mut(&c.pane) {
            p.paste(&text);
            self.orch.outbox.enter_at(c.pane, Instant::now() + crate::orchestrate::ENTER_DELAY);
            self.prompt_history.push(&text);
            self.drafts.remove(&c.pane);
            self.toast(tf("compose.sent", &[("agent", &name)]));
            self.focus_pane(c.pane);
        }
    }

    /// Los archivos de `cwd` que mejor coinciden con `@consulta` (rutas relativas, hasta 8).
    pub(super) fn mention_matches(&mut self, cwd: &std::path::Path, q: &str) -> Vec<String> {
        let mut scored: Vec<(i32, String)> = self
            .palette
            .files(cwd)
            .iter()
            .filter_map(|p| {
                let rel = p.strip_prefix(cwd).unwrap_or(p).to_string_lossy().replace('\\', "/");
                crate::palette::score(q, &rel).map(|s| (s, rel))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.len().cmp(&b.1.len())));
        scored.into_iter().take(8).map(|(_, r)| r).collect()
    }

    pub(super) fn composer_ui(&mut self, ctx: &egui::Context) {
        let Some(mut c) = self.composer.take() else { return };
        if !self.panes.contains_key(&c.pane) {
            return;
        }
        let name = self.display_name(c.pane);
        let text_id = Id::unique(TEXT_ID);
        let (text_c, muted, accent, surface, bg) = (self.ui.text, self.ui.muted, self.ui.accent, self.ui.surface, self.ui.bg);
        let radius = CornerRadius::same(self.cfg.ui.corner_radius);

        // Dónde está el cursor (del cuadro anterior) y si hay una @mención abierta.
        let cursor = TextEditState::load(ctx, text_id)
            .and_then(|s| s.cursor.char_range())
            .map(|r| r.primary.index.0)
            .unwrap_or_else(|| c.text.chars().count());
        let mention = composer::mention_at(&c.text, cursor);
        let matches: Vec<String> = match (&mention, &c.cwd) {
            (Some((_, q)), Some(cwd)) => self.mention_matches(&cwd.clone(), q),
            _ => Vec::new(),
        };
        c.pick = c.pick.min(matches.len().saturating_sub(1));

        // Teclas que son del compositor y no del cuadro de texto.
        let mut send = false;
        let mut accept = None;
        // Con el agente trabajando se puede encolar (⌘⇧⏎): sale cuando termine.
        let (busy, queued) = (self.is_busy(c.pane), self.queued(c.pane));
        let mut queue = false;
        ctx.input_mut(|i| {
            if busy && i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::Enter) {
                queue = true;
            }
            if i.consume_key(egui::Modifiers::COMMAND, Key::Enter) {
                send = true;
            }
            if !matches.is_empty() {
                if i.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
                    c.pick = (c.pick + 1) % matches.len();
                }
                if i.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
                    c.pick = (c.pick + matches.len() - 1) % matches.len();
                }
                if i.consume_key(egui::Modifiers::NONE, Key::Enter) || i.consume_key(egui::Modifiers::NONE, Key::Tab) {
                    accept = Some(c.pick);
                }
            }
        });

        let area = self.last_area;
        let w = (area.width() - 32.0).clamp(320.0, 820.0);
        let pos = egui::pos2(area.center().x - w / 2.0, area.bottom() - 14.0);
        let mut close = false;
        let mut insert: Option<String> = None;
        let mut replace: Option<String> = None;
        let mut click_mention = None;
        let mut save_now = false;
        let mut open_dir = false;
        let history: Vec<String> = self.prompt_history.items.iter().take(20).cloned().collect();
        let kit = self.kit();
        egui::Area::new(Id::unique("composer")).order(egui::Order::Foreground).pivot(Align2::LEFT_BOTTOM).fixed_pos(pos).show(
            ctx,
            |ui| {
                egui::Frame::new()
                    .fill(bg)
                    .stroke(Stroke::new(1.0, accent.gamma_multiply(0.5)))
                    .corner_radius(radius)
                    .inner_margin(Margin::same(12))
                    .shadow(egui::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha(120) })
                    .show(ui, |ui| {
                        ui.set_width(w - 24.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("✎").color(accent));
                            ui.label(kit.lead(tf("compose.title", &[("agent", &name)])).color(text_c));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if kit.dismiss_button(ui, t("compose.close")) {
                                    close = true;
                                }
                                ui.menu_button(RichText::new(t("compose.history")).size(ui_kit::TEXT_BODY).color(muted), |ui| {
                                    ui.set_max_width(460.0);
                                    if history.is_empty() {
                                        ui.label(RichText::new(t("compose.history_empty")).size(ui_kit::TEXT_BODY).color(muted));
                                    }
                                    for h in &history {
                                        let first = h.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
                                        if ui
                                            .button(RichText::new(truncate(first, 70)).size(ui_kit::TEXT_BODY))
                                            .on_hover_text(h)
                                            .clicked()
                                        {
                                            replace = Some(h.clone());
                                            ui.close();
                                        }
                                    }
                                });
                                ui.menu_button(RichText::new(t("compose.library")).size(ui_kit::TEXT_BODY).color(muted), |ui| {
                                    ui.set_max_width(460.0);
                                    if c.library.is_empty() {
                                        ui.label(RichText::new(t("compose.library_empty")).size(ui_kit::TEXT_BODY).color(muted));
                                    }
                                    let mut last = None;
                                    for s in &c.library {
                                        if last != Some(s.source) {
                                            last = Some(s.source);
                                            let head = match s.source {
                                                Source::Mine => t("compose.mine"),
                                                Source::Plugin => t("compose.plugin_prompts"),
                                                Source::Project => t("compose.project_cmds"),
                                                Source::User => t("compose.user_cmds"),
                                            };
                                            ui.label(RichText::new(head).size(ui_kit::TEXT_TINY).color(muted));
                                        }
                                        let label = match s.source {
                                            Source::Mine | Source::Plugin => s.name.clone(),
                                            _ => format!("/{}", s.name),
                                        };
                                        let r = ui.button(RichText::new(label).size(ui_kit::TEXT_BODY));
                                        let r = if s.description.is_empty() { r } else { r.on_hover_text(&s.description) };
                                        if r.clicked() {
                                            insert = Some(s.insertion());
                                            ui.close();
                                        }
                                    }
                                    ui.separator();
                                    if ui.button(RichText::new(t("compose.open_dir")).size(ui_kit::TEXT_BODY)).clicked() {
                                        open_dir = true;
                                        ui.close();
                                    }
                                });
                            });
                        });
                        ui.add_space(6.0);

                        let out = egui::TextEdit::multiline(&mut c.text)
                            .id(text_id)
                            .hint_text(t("compose.hint"))
                            .font(FontId::proportional(ui_kit::TEXT_BODY))
                            .desired_rows(5)
                            .desired_width(f32::INFINITY)
                            .lock_focus(true)
                            .show(ui);
                        if std::mem::take(&mut c.focus) {
                            out.response.request_focus();
                        }

                        // Lista de @archivos, debajo del texto.
                        if !matches.is_empty() {
                            ui.add_space(ui_kit::SPACE_S);
                            egui::Frame::new().fill(surface).corner_radius(radius).inner_margin(Margin::same(4)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                for (i, m) in matches.iter().enumerate() {
                                    let sel = i == c.pick;
                                    let r = ui.selectable_label(
                                        sel,
                                        RichText::new(format!("@{m}")).monospace().size(ui_kit::TEXT_BODY),
                                    );
                                    if r.clicked() {
                                        click_mention = Some(i);
                                    }
                                }
                            });
                        } else if mention.is_some() && c.cwd.is_some() {
                            ui.label(RichText::new(t("compose.no_files")).size(ui_kit::TEXT_SMALL).color(muted));
                        }

                        ui.add_space(ui_kit::SPACE_M);
                        ui.horizontal(|ui| {
                            match &mut c.saving {
                                Some(n) => {
                                    let r = ui.add(
                                        egui::TextEdit::singleline(n)
                                            .id(Id::unique("composer-save"))
                                            .hint_text(t("compose.save_name"))
                                            .desired_width(200.0),
                                    );
                                    if !r.has_focus() && !r.lost_focus() {
                                        r.request_focus();
                                    }
                                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                                    if ui.button(RichText::new(t("compose.save")).size(ui_kit::TEXT_BODY)).clicked() || enter {
                                        save_now = true;
                                    }
                                    if ui.button(RichText::new(t("review.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                                        c.saving = None;
                                    }
                                }
                                None => {
                                    ui.label(RichText::new(t("compose.keys")).size(ui_kit::TEXT_SMALL).color(muted));
                                }
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let has = !c.text.trim().is_empty();
                                let btn =
                                    egui::Button::new(RichText::new(t("compose.send")).size(ui_kit::TEXT_LEAD).color(if has {
                                        bg
                                    } else {
                                        muted
                                    }))
                                    .fill(if has { accent } else { surface });
                                if ui.add_enabled(has, btn).clicked() {
                                    send = true;
                                }
                                if busy
                                    && ui
                                        .add_enabled(
                                            has,
                                            egui::Button::new(
                                                RichText::new(format!("{}  ⌘⇧⏎", t("compose.queue"))).size(ui_kit::TEXT_BODY),
                                            ),
                                        )
                                        .on_hover_text(tf("compose.queue_hint", &[("agent", &name)]))
                                        .clicked()
                                {
                                    queue = true;
                                }
                                if queued > 0 {
                                    ui.label(
                                        RichText::new(tf("compose.queued", &[("n", &queued.to_string())]))
                                            .size(ui_kit::TEXT_TINY)
                                            .color(accent),
                                    );
                                }
                                if c.saving.is_none()
                                    && ui
                                        .add_enabled(
                                            has,
                                            egui::Button::new(RichText::new(t("compose.save_btn")).size(ui_kit::TEXT_BODY)),
                                        )
                                        .clicked()
                                {
                                    c.saving = Some(String::new());
                                }
                                let n = c.text.chars().count();
                                if n > 0 {
                                    ui.label(RichText::new(n.to_string()).size(ui_kit::TEXT_TINY).color(muted));
                                }
                            });
                        });
                    });
            },
        );

        // Aplicar lo elegido y dejar el cursor donde corresponde.
        let mut new_cursor = c.set_cursor.take();
        if let Some(i) = accept.or(click_mention)
            && let (Some((start, _)), Some(m)) = (&mention, matches.get(i))
        {
            new_cursor = Some(composer::insert_mention(&mut c.text, *start, cursor, m));
            c.pick = 0;
        }
        if let Some(s) = insert {
            new_cursor = Some(composer::insert_at(&mut c.text, cursor, &s));
        }
        if let Some(s) = replace {
            new_cursor = Some(s.chars().count());
            c.text = s;
        }
        if let Some(n) = new_cursor {
            let mut st = TextEditState::load(ctx, text_id).unwrap_or_default();
            st.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(n))));
            st.store(ctx, text_id);
            c.focus = true;
        }
        if save_now && let Some(n) = c.saving.take() {
            let label = if n.trim().is_empty() { c.text.lines().next().unwrap_or("prompt").to_string() } else { n };
            match composer::save(&label, &c.text) {
                Ok(_) => {
                    c.library = composer::library(c.cwd.as_deref());
                    self.toast(t("compose.saved"));
                }
                Err(e) => self.toast(e.to_string()),
            }
            c.focus = true;
        }
        if open_dir {
            let dir = composer::prompts_dir();
            let _ = std::fs::create_dir_all(&dir);
            platform::open(&dir.to_string_lossy());
        }
        self.composer = Some(c);
        if queue {
            self.queue_composer();
        } else if send {
            self.send_composer();
        } else if close {
            self.close_composer();
        }
    }
}
