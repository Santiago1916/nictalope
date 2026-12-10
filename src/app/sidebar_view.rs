//! Barra lateral de sesiones y cálculo del espacio reservado.

use super::*;

impl App {
    pub(super) fn sidebar(&mut self, ui: &mut egui::Ui) {
        if self.sidebar_place.rail {
            return self.sidebar_rail(ui);
        }
        self.git_sync();
        // En macOS el contenido va debajo de los botones de la ventana.
        ui.add_space(if IS_MAC { 30.0 } else { 6.0 });
        let mut launch: Option<(String, Option<String>)> = None;
        let mut to_rail = false;
        let mut new_task = false;
        ui.horizontal(|ui| {
            launch = self.new_session_menu(ui, RichText::new(t("side.new")).color(self.ui.text)).1;
            if self.cfg.tasks.enabled
                && ui
                    .add(egui::Button::new(RichText::new(t("tasks.new_button")).color(self.ui.text)))
                    .on_hover_text(t("tasks.new_button_hint"))
                    .clicked()
            {
                new_task = true;
            }
            to_rail = self.rail_collapse_button(ui);
        });
        if new_task {
            self.open_new_task();
        }
        if to_rail {
            self.toggle_rail();
        }
        // Si el panel enfocado está en un repo con cauce, sus recorridos se abren en la raíz del repo.
        let cauce_here = self.focused_id().and_then(|id| self.procs.get(&id)).and_then(|p| p.cauce.clone());
        if let Some(c) = cauce_here {
            let mut flow = None;
            ui.horizontal(|ui| {
                ui.menu_button(RichText::new("◆  cauce").size(ui_kit::TEXT_BODY).color(self.ui.muted), |ui| {
                    for (cmd, what) in [("/onboard", "cauce.onboard"), ("/flow", "cauce.flow"), ("/autobuild", "cauce.autobuild")]
                    {
                        if ui.button(format!("{cmd}  ·  {}", t(what))).clicked() {
                            flow = Some(cmd);
                            ui.close();
                        }
                    }
                });
            });
            if let Some(cmd) = flow {
                self.new_tab_in(Some(c.repo.clone()), Some(&format!("claude \"{cmd}\"")), None);
            }
        }
        if let Some((cmd, profile)) = launch {
            self.new_tab_with(Some(&cmd), profile);
        }
        ui.add_space(6.0);
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(t("side.search")).desired_width(f32::INFINITY));
        ui.add_space(6.0);

        // Entradas: todos los paneles de todas las pestañas. Se rearman solo si cambió algo que muestran
        // (`sidebar_dirty`), si cambiaron las pestañas o cada `CARD_TTL`; no en cada cuadro.
        let order: Vec<PaneId> = self.tabs.iter().flat_map(|t| leaves(&t.root)).collect();
        let mut cards = std::mem::take(&mut self.side_cards);
        if !cards.fresh(self.side_gen, &order) {
            cards.entries = order.iter().filter_map(|&id| self.card_entry(id)).collect();
            cards.built = Some((self.side_gen, Instant::now()));
            cards.order = order;
        }
        let entries = &cards.entries;
        let working = entries.iter().filter(|e| e.status == Status::Working).count();
        let waiting = entries.iter().filter(|e| matches!(e.status, Status::Waiting | Status::Done)).count();
        let filters = |ui: &mut egui::Ui| {
            for (f, label) in [
                (Filter::All, tf("filter.all", &[("n", &entries.len().to_string())])),
                (Filter::Waiting, tf("filter.waiting", &[("n", &waiting.to_string())])),
                (Filter::Working, tf("filter.working", &[("n", &working.to_string())])),
            ] {
                if ui.selectable_label(self.filter == f, RichText::new(label).size(ui_kit::TEXT_BODY)).clicked() {
                    self.filter = f;
                }
            }
        };
        // Con el sidebar compacto, los filtros pasan a dos renglones en vez de ensancharlo.
        if self.sidebar_place.width <= crate::distribution::NARROW_MAX {
            ui.horizontal_wrapped(filters);
        } else {
            ui.horizontal(filters);
        }
        ui.add_space(8.0);

        self.approvals_card(ui);
        self.verify_card(ui);
        self.ide_card(ui);
        self.background_section(ui);
        self.layout_card(ui);
        self.attempts_card(ui);
        self.triggers_card(ui);
        self.tasks_card(ui);
        self.picked_bar(ui);

        let stuck_color = self.kit().stuck;
        let q = self.search.to_lowercase();
        let shown = entries.iter().filter(|e| {
            let pass = match self.filter {
                Filter::All => true,
                Filter::Waiting => matches!(e.status, Status::Waiting | Status::Done),
                Filter::Working => e.status == Status::Working,
            };
            pass && (q.is_empty() || e.name.to_lowercase().contains(&q) || e.group.to_lowercase().contains(&q))
        });
        // Agrupar por proyecto manteniendo el orden de aparición.
        let mut groups: Vec<(&str, Vec<&CardEntry>)> = Vec::new();
        for e in shown {
            match groups.iter_mut().find(|(g, _)| *g == e.group) {
                Some((_, v)) => v.push(e),
                None => groups.push((e.group.as_str(), vec![e])),
            }
        }

        let focused = self.focused_id();
        let mut clicked = None;
        let mut acts = sidebar_rail_view::CardActs::default();
        let mut cauce_req: Option<(PathBuf, crate::cauce::Op, String, String)> = None;
        let mut new_here = None;
        let mut open_port_panel: Option<(PaneId, u16, bool)> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(ui.available_height() - self.sidebar_reserved(ui.available_width()))
            .show(ui, |ui| {
                for (group, items) in &groups {
                    let cauce = items.iter().find_map(|e| self.procs.get(&e.id).and_then(|p| p.cauce.clone()));
                    ui.horizontal(|ui| {
                        let label = ui.add(
                            egui::Label::new(RichText::new(*group).size(ui_kit::TEXT_SMALL).color(self.ui.muted))
                                .sense(Sense::click()),
                        );
                        if let Some(c) = &cauce {
                            let mut parts = Vec::new();
                            if c.human_pending > 0 {
                                parts.push(tf("cauce.decide", &[("n", &c.human_pending.to_string())]));
                            }
                            if c.inbox > 0 {
                                parts.push(tf("cauce.inbox", &[("n", &c.inbox.to_string())]));
                            }
                            if c.recurring_due > 0 {
                                parts.push(tf("cauce.due", &[("n", &c.recurring_due.to_string())]));
                            }
                            if !c.queued.is_empty() {
                                parts.push(tf("cauce.queued", &[("n", &c.queued.len().to_string())]));
                            }
                            let color = if c.error.is_some() { self.ui.muted } else { self.ui.accent };
                            // Clic: lo tomado y lo que está en cola, con acciones que se confirman antes.
                            let agent = items
                                .iter()
                                .find(|e| Some(e.id) == focused)
                                .or(items.first())
                                .and_then(|e| self.procs.get(&e.id))
                                .and_then(|p| p.agent);
                            let runner = crate::cauce::runner_for(agent);
                            let r = ui
                                .menu_button(RichText::new("◆ cauce").size(ui_kit::TEXT_TINY).color(color), |ui| {
                                    ui.set_min_width(240.0);
                                    if !c.claims.is_empty() {
                                        ui.label(RichText::new(t("cauce.claims")).size(ui_kit::TEXT_TINY).color(self.ui.muted));
                                    }
                                    for (who, task) in &c.claims {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(format!("{task} · {who}")).size(ui_kit::TEXT_BODY));
                                            if ui.small_button(t("cauce.worktree")).clicked() {
                                                cauce_req =
                                                    Some((c.root.clone(), crate::cauce::Op::Worktree, task.clone(), who.clone()));
                                                ui.close();
                                            }
                                            if ui.small_button(t("cauce.release")).clicked() {
                                                cauce_req =
                                                    Some((c.root.clone(), crate::cauce::Op::Release, task.clone(), who.clone()));
                                                ui.close();
                                            }
                                            // Cerrar con evidencia, como el runner que la tomó (igual que soltar).
                                            if ui.small_button(t("cauce.close")).clicked() {
                                                cauce_req =
                                                    Some((c.root.clone(), crate::cauce::Op::Done, task.clone(), who.clone()));
                                                ui.close();
                                            }
                                        });
                                    }
                                    ui.label(
                                        RichText::new(tf("cauce.queue", &[("runner", &runner)]))
                                            .size(ui_kit::TEXT_TINY)
                                            .color(self.ui.muted),
                                    );
                                    if c.queued.is_empty() {
                                        ui.label(
                                            RichText::new(t("cauce.queue_empty")).size(ui_kit::TEXT_SMALL).color(self.ui.muted),
                                        );
                                    }
                                    for task in c.queued.iter().take(12) {
                                        if ui.button(RichText::new(format!("＋ {task}")).size(ui_kit::TEXT_BODY)).clicked() {
                                            cauce_req =
                                                Some((c.root.clone(), crate::cauce::Op::Claim, task.clone(), runner.clone()));
                                            ui.close();
                                        }
                                    }
                                })
                                .response;
                            if !parts.is_empty() {
                                ui.label(RichText::new(parts.join(" · ")).size(ui_kit::TEXT_TINY).color(self.ui.working));
                            }
                            let claims = c.claims.iter().map(|(r, t)| format!("{r}: {t}")).collect::<Vec<_>>().join("\n");
                            let detail = match &c.error {
                                Some(e) => format!("{}\n{e}", tf("cauce.at", &[("p", &short_path(&c.root))])),
                                None if claims.is_empty() => {
                                    format!("{}\n{}", tf("cauce.at", &[("p", &short_path(&c.root))]), t("cauce.none"))
                                }
                                None => {
                                    format!("{}\n{}\n{claims}", tf("cauce.at", &[("p", &short_path(&c.root))]), t("cauce.claims"))
                                }
                            };
                            r.on_hover_text(detail);
                        }
                        if let Some(d) = self.group_new_here(ui, &label, items.first().and_then(|e| e.dir.as_deref())) {
                            new_here = Some(d);
                        }
                    });
                    ui.add_space(ui_kit::SPACE_XS);
                    for e in items {
                        let selected = Some(e.id) == focused;
                        let ctx_warn = self.context_warn(e.id);
                        let git = self.git_of(e.id);
                        // Filas extra de la tarjeta: aviso de atascado, git y contexto.
                        let stuck_row = if e.stuck.is_some() { 16.0 } else { 0.0 };
                        let ctx_row = if ctx_warn.is_some() { sidebar_context_view::CONTEXT_ROW } else { 0.0 };
                        let budget_row = self.budget_row_h(e.id);
                        let h = 38.0 + stuck_row + if git.is_some() { 14.0 } else { 0.0 } + ctx_row + budget_row;
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click_and_drag());
                        // Scrolled out of view: keep its space, skip the drawing (and its text layout).
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        let role = Some(Role::Button);
                        a11y_view::name_node(ui.ctx(), resp.id, role, || format!("{}, {}", e.name, e.sub), Some(selected));
                        resp.dnd_set_drag_payload(DragItem::Pane(e.id));
                        resp.context_menu(|ui| self.card_menu(ui, e.id, &mut acts));
                        let hover = ui.ctx().animate_bool(Id::unique(("entry-hover", e.id)), resp.hovered() || selected);
                        let painter = ui.painter();
                        if hover > 0.0 {
                            painter.rect_filled(
                                rect,
                                CornerRadius::same(self.cfg.ui.corner_radius),
                                self.ui.surface.gamma_multiply(hover),
                            );
                        }
                        if selected {
                            let bar = Rect::from_min_size(rect.left_top() + vec2(0.0, 8.0), vec2(2.0, h - 16.0));
                            painter.rect_filled(bar, CornerRadius::same(1), self.ui.accent);
                        }
                        let dot = rect.left_top() + vec2(12.0, 13.0);
                        let color = self.status_color(e.status);
                        let pulse = self.pulse(e.status);
                        if e.agent {
                            let glyph_color =
                                if e.status == Status::Working { self.ui.accent.gamma_multiply(pulse) } else { self.ui.accent };
                            painter.text(
                                dot,
                                egui::Align2::CENTER_CENTER,
                                "✻",
                                FontId::proportional(13.0 + 2.0 * (1.0 - pulse)),
                                glyph_color,
                            );
                        } else {
                            painter.circle_filled(dot, 3.5, color.gamma_multiply(pulse));
                        }
                        if e.status == Status::Done {
                            painter.circle_filled(rect.right_top() + vec2(-10.0, 26.0), 3.0, self.ui.done);
                        }
                        if self.is_recording(e.id) {
                            self.paint_rec_dot(painter, rect.left_top() + vec2(12.0, 28.0), 3.0);
                        }
                        if let Some((pname, pcolor)) = &e.profile {
                            let x = if e.status == Status::Done { -20.0 } else { -8.0 };
                            painter.text(
                                rect.right_top() + vec2(x, 21.0),
                                egui::Align2::RIGHT_TOP,
                                pname,
                                FontId::proportional(ui_kit::TEXT_MICRO),
                                *pcolor,
                            );
                        }
                        // El nombre en negrita, recortado midiendo (deja lugar para la edad, a la derecha).
                        let name_font = ui_kit::bold_font(12.5);
                        let name = ui_kit::fit(ui.ctx(), &e.name, &name_font, rect.width() - 70.0);
                        painter.text(rect.left_top() + vec2(24.0, 6.0), egui::Align2::LEFT_TOP, name, name_font, self.ui.text);
                        // El subtítulo se corta antes de la etiqueta del perfil para no encimarse.
                        let reserve = if e.profile.is_some() { 78.0 } else { 16.0 };
                        let sub = truncate(&e.sub, ((rect.width() - 24.0 - reserve) / 5.6).max(8.0) as usize);
                        painter.text(
                            rect.left_top() + vec2(24.0, 22.0),
                            egui::Align2::LEFT_TOP,
                            sub,
                            FontId::proportional(ui_kit::TEXT_TINY),
                            color,
                        );
                        if let Some((label, _)) = &e.stuck {
                            let label = truncate(label, ((rect.width() - 40.0) / 5.6).max(8.0) as usize);
                            painter.text(
                                rect.left_top() + vec2(24.0, 37.0),
                                egui::Align2::LEFT_TOP,
                                label,
                                FontId::proportional(ui_kit::TEXT_TINY),
                                stuck_color,
                            );
                        }
                        painter.text(
                            rect.right_top() + vec2(-8.0, 6.0),
                            egui::Align2::RIGHT_TOP,
                            fmt_age(e.created.elapsed()),
                            FontId::proportional(ui_kit::TEXT_TINY),
                            self.ui.muted,
                        );
                        if self.is_picked(e.id) {
                            self.paint_picked(painter, rect);
                        }
                        if let Some(g) = &git
                            && let Some(req) = self.git_chips(ui, rect, 36.0 + stuck_row, e.id, g)
                        {
                            open_port_panel = Some(req);
                        }
                        if let Some(pct) = ctx_warn
                            && self.paint_context_row(ui, rect, e.id, pct)
                        {
                            acts.compact = Some(e.id);
                        }
                        if budget_row > 0.0
                            && let Some(b) = self.paint_budget_row(ui, rect, e.id, ctx_row)
                        {
                            acts.budget = Some(b);
                        }
                        let resp = match &e.stuck {
                            Some((label, detail)) => resp.on_hover_text(format!("{label}\n{detail}")),
                            None => resp,
                        };
                        // ⌘ + clic (Ctrl + clic fuera de macOS) elige el panel para la difusión.
                        if resp.clicked() {
                            if ui.input(|i| i.modifiers.command) {
                                acts.orch = Some(orchestrate_view::OrchAct::Toggle(e.id));
                            } else {
                                clicked = Some(e.id);
                            }
                        }
                    }
                    ui.add_space(10.0);
                }
            });
        self.side_cards = cards;
        if let Some(id) = clicked {
            self.focus_pane(id);
        }
        if let Some((pane_id, port, is_cdp)) = open_port_panel {
            if is_cdp {
                self.attach_browser_cdp(pane_id, port);
            } else {
                self.open_browser_url(&format!("http://127.0.0.1:{port}"));
            }
        }
        if let Some((root, op, task, runner)) = cauce_req {
            self.open_cauce(root, op, task, runner);
        }
        self.apply_card_acts(acts);
        if let Some(dir) = new_here {
            self.new_claude_here(dir);
        }

        let mut open_settings = false;
        let window_focused = self.ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let mood = self.pet_mood(window_focused);
        let pets_here = !self.pets.is_empty() && self.cfg.pet.place != "terminal";
        let strip_h = self.pet_strip(ui.available_width()).height();
        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("nictalope · {:.0} MB", self.rss_kb as f32 / 1024.0))
                        .size(ui_kit::TEXT_TINY)
                        .color(self.ui.muted),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Tema, mascota, diseño y transparencia viven en el panel de Ajustes.
                    let on = self.settings.is_some();
                    let label = RichText::new(format!("⚙ {}", t("footer.settings"))).size(ui_kit::TEXT_TINY);
                    let r = ui.selectable_label(on, if on { label.color(self.ui.accent) } else { label.color(self.ui.muted) });
                    if r.on_hover_text(t("footer.settings_hint")).clicked() {
                        open_settings = true;
                    }
                });
            });
            if pets_here {
                let (strip, resp) = ui.allocate_exact_size(vec2(ui.available_width(), strip_h), Sense::click());
                let painter = ui.painter_at(strip.expand2(vec2(0.0, 40.0)));
                // Los globos, por encima de la tarjeta de sugerencias (que se dibuja después).
                let overlay = ui
                    .ctx()
                    .layer_painter(egui::LayerId::new(egui::Order::Middle, Id::unique("pet-bubbles")))
                    .with_clip_rect(ui.clip_rect());
                self.paint_pets(&painter, &overlay, strip, mood, &resp);
            }
            if self.cfg.ui.tips && !self.tips_hidden {
                ui.add_space(6.0);
                self.tip_card(ui);
            }
            if self.update.is_some() {
                ui.add_space(6.0);
                self.update_card(ui);
            }
        });
        if open_settings {
            self.toggle_settings();
        }
    }

    /// Alto que ocupan abajo del sidebar el pie, las mascotas y la tarjeta de sugerencias.
    pub(super) fn sidebar_reserved(&self, width: f32) -> f32 {
        let mut h = 30.0;
        if !self.pets.is_empty() && self.cfg.pet.place != "terminal" {
            h += self.pet_strip(width).height();
        }
        if self.cfg.ui.tips && !self.tips_hidden {
            h += 118.0;
        }
        if self.update.is_some() {
            h += if self.update_state.is_some() { 136.0 } else { 110.0 };
        }
        h
    }

    /// Something a sidebar card shows may have changed: rebuild the cards on the next frame.
    pub(super) fn sidebar_dirty(&mut self) {
        self.side_gen = self.side_gen.wrapping_add(1);
    }

    /// The data of a pane's card (`None` if the pane is gone).
    fn card_entry(&self, id: PaneId) -> Option<CardEntry> {
        let p = self.panes.get(&id)?;
        let proc = self.procs.get(&id);
        // Con cauce se agrupa por el repo de la instancia, no por la subcarpeta del panel.
        let dir = proc.and_then(|x| x.cauce.as_ref().map(|c| c.repo.clone()).or_else(|| x.cwd.clone()));
        let profile = p.profile.as_ref().map(|name| {
            let color = profiles::by_name(&self.cfg, name).and_then(|x| x.color.as_deref()).map(hex).unwrap_or(self.ui.muted);
            (name.clone(), color)
        });
        Some(CardEntry {
            id,
            group: self.pane_group(id),
            name: self.display_name(id),
            sub: self.card_sub(id),
            status: p.status,
            agent: proc.and_then(|x| x.agent).is_some(),
            created: p.created,
            profile,
            dir,
            stuck: self.stuck_card(id),
        })
    }
}

/// How long built cards are reused at most, even if nothing marked them dirty (queue, verify and
/// IDE badges change without a `sidebar_dirty`).
const CARD_TTL: Duration = Duration::from_secs(1);

/// The data of one sidebar card.
pub(super) struct CardEntry {
    id: PaneId,
    group: String,
    name: String,
    sub: String,
    status: Status,
    agent: bool,
    created: Instant,
    profile: Option<(String, Color32)>,
    /// Carpeta del grupo (la del repo con cauce), para «Nueva sesión de Claude aquí».
    dir: Option<PathBuf>,
    /// Agente atascado: (texto corto, detalle).
    stuck: Option<(String, String)>,
}

/// The sidebar cards from the last rebuild, reused while nothing they show changed.
#[derive(Default)]
pub(super) struct SideCards {
    /// `side_gen` and when they were built.
    built: Option<(u64, Instant)>,
    /// Panes in tab order when they were built.
    order: Vec<PaneId>,
    entries: Vec<CardEntry>,
}

impl SideCards {
    fn fresh(&self, generation: u64, order: &[PaneId]) -> bool {
        self.built.is_some_and(|(g, at)| g == generation && at.elapsed() < CARD_TTL) && self.order == order
    }
}
