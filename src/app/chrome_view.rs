//! Barra de pestañas, barra de estado y avisos flotantes (toast).

use super::*;

impl App {
    pub(super) fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let bar = ui.max_rect();
        let mut select = None;
        let mut close = None;
        let mut add = false;
        let mut arrange: Option<Arrange> = None;
        let mut tab_rects: Vec<Rect> = Vec::with_capacity(self.tabs.len());
        let mut occupied: Vec<Rect> = Vec::with_capacity(self.tabs.len() + 1);
        ui.horizontal_centered(|ui| {
            a11y_view::name_node(ui.ctx(), ui.unique_id(), Some(Role::TabList), || t("a11y.tabs").into(), None);
            if let Some(lead) = self.tabs_lead() {
                ui.add_space(lead);
            }
            for (i, tab) in self.tabs.iter().enumerate() {
                let name = truncate(&self.display_name(tab.focused), 26);
                let active = i == self.active;
                let status = self.panes.get(&tab.focused).map(|p| p.status).unwrap_or(Status::Idle);
                let mut close_rect = None;
                let frame = egui::Frame::new()
                    .fill(if active { self.ui.surface } else { Color32::TRANSPARENT })
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(10, 4));
                let r = frame
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                            ui.painter().circle_filled(dot.center(), 3.0, self.status_color(status));
                            if leaves(&tab.root).iter().any(|id| self.is_recording(*id)) {
                                let (rec, r) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                                self.paint_rec_dot(ui.painter(), rec.center(), 3.5);
                                r.on_hover_text(t("rec.active"));
                            }
                            ui.label(RichText::new(&name).size(ui_kit::TEXT_BODY).color(if active {
                                self.ui.text
                            } else {
                                self.ui.muted
                            }));
                            let close_resp = ui
                                .add(
                                    egui::Button::new(RichText::new("×").size(ui_kit::TEXT_BODY).color(self.ui.muted))
                                        .frame(false),
                                )
                                .accessible_name(tf("a11y.close_tab", &[("name", &name)]));
                            close_rect = Some(close_resp.rect);
                            if close_resp.clicked() {
                                close = Some(tab.focused);
                            }
                        });
                    })
                    .response;
                tab_rects.push(r.rect);
                occupied.push(r.rect);
                let hit_right = close_rect.map(|cr| (cr.left() - 2.0).max(r.rect.left() + 8.0)).unwrap_or(r.rect.right());
                let hit_rect = Rect::from_min_max(r.rect.min, egui::pos2(hit_right, r.rect.max.y));
                let tab_key = leaves(&tab.root).first().copied().unwrap_or(tab.focused);
                let resp = ui.interact(hit_rect, Id::unique(("tab", tab_key)), Sense::click_and_drag());
                a11y_view::name_node(ui.ctx(), resp.id, Some(Role::Tab), || name.clone(), Some(active));
                if resp.clicked() {
                    select = Some(i);
                }
                // Arrastrar una pestaña en la barra la reordena; hacia la terminal la pone en vista dividida.
                resp.dnd_set_drag_payload(DragItem::Tab(i));
                if resp.hovered() && !egui::DragAndDrop::has_any_payload(ui.ctx()) {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                let many = leaves(&tab.root).len() > 1;
                let can_split_tab = self.tabs.len() > 1;
                let focused_pane = tab.focused;
                resp.context_menu(|ui| {
                    if can_split_tab {
                        ui.label(RichText::new(t("menu.beside")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
                        for (label, z) in [
                            ("menu.right", Zone::Right),
                            ("menu.left", Zone::Left),
                            ("menu.down", Zone::Bottom),
                            ("menu.up", Zone::Top),
                        ] {
                            if ui.button(t(label)).clicked() {
                                arrange = Some(Arrange::Attach(DragItem::Tab(i), z));
                                ui.close();
                            }
                        }
                        ui.separator();
                    }
                    if many && ui.button(t("menu.pane_to_tab")).clicked() {
                        arrange = Some(Arrange::Detach(focused_pane));
                        ui.close();
                    }
                    if ui.button(t("menu.close_tab")).clicked() {
                        arrange = Some(Arrange::CloseTab(i));
                        ui.close();
                    }
                });
            }
            let plus = ui
                .add(egui::Button::new(RichText::new("+").size(ui_kit::TEXT_TITLE).color(self.ui.muted)).frame(false))
                .accessible_name(t("a11y.new_tab"));
            occupied.push(plus.rect);
            if plus.clicked() {
                add = true;
            }
        });

        // Soltar una pestaña o panel sobre la barra de pestañas: reordena o saca el panel como pestaña.
        let drag_pos = ui.input(|i| i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()));
        if let Some(item) = egui::DragAndDrop::payload::<DragItem>(ui.ctx())
            && let Some(pos) = drag_pos.filter(|p| bar.expand2(vec2(0.0, 6.0)).contains(*p))
        {
            let slot = tab_rects.iter().position(|tr| pos.x < tr.center().x).unwrap_or(tab_rects.len());
            let valid = match *item {
                DragItem::Tab(from) => slot != from && slot != from + 1,
                DragItem::Pane(id) => match self.tabs.iter().position(|t| leaves(&t.root) == vec![id]) {
                    Some(ti) => slot != ti && slot != ti + 1,
                    None => self.panes.contains_key(&id),
                },
            };
            if valid {
                let x = if tab_rects.is_empty() {
                    bar.left() + 12.0
                } else if slot == 0 {
                    (tab_rects[0].left() - 3.0).max(bar.left() + 2.0)
                } else if slot >= tab_rects.len() {
                    tab_rects.last().map(|r| r.right() + 3.0).unwrap_or(bar.left() + 12.0)
                } else {
                    (tab_rects[slot - 1].right() + tab_rects[slot].left()) * 0.5
                };
                let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("tab-drop-line")));
                let indicator = Rect::from_center_size(egui::pos2(x, bar.center().y), vec2(3.0, (bar.height() - 6.0).max(16.0)));
                painter.rect_filled(indicator, CornerRadius::same(2), self.ui.accent);
                if ui.input(|i| i.pointer.any_released()) {
                    egui::DragAndDrop::clear_payload(ui.ctx());
                    arrange = Some(match *item {
                        DragItem::Tab(from) => Arrange::ReorderTab(from, slot),
                        DragItem::Pane(id) => Arrange::DetachAt(id, slot),
                    });
                }
            }
        } else {
            // Arrastrar la ventana (macOS) o maximizar con doble clic solo en el hueco libre de la barra,
            // nunca encima de una pestaña ni del botón `+`.
            let origin_on_widget = ui
                .input(|i| i.pointer.press_origin().or_else(|| i.pointer.interact_pos()))
                .is_some_and(|p| occupied.iter().any(|r| r.expand(2.0).contains(p)));
            if !origin_on_widget && !egui::DragAndDrop::has_any_payload(ui.ctx()) {
                let free_left = occupied.last().map(|r| (r.right() + 4.0).min(bar.right())).unwrap_or(bar.left());
                let free = Rect::from_min_max(egui::pos2(free_left, bar.top()), bar.max);
                if free.width() > 8.0 {
                    let bg = ui.interact(free, Id::unique("tabbar-drag"), Sense::click_and_drag());
                    if IS_MAC && bg.drag_started() {
                        self.ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                    if bg.double_clicked() {
                        let max = self.ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                        self.ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
                    }
                }
            }
        }

        if let Some(i) = select {
            self.active = i;
        }
        if let Some(id) = close {
            // Cierra la pestaña completa.
            if let Some(tab) = self.tabs.iter().find(|t| t.focused == id) {
                for pid in leaves(&tab.root) {
                    self.close_pane(pid);
                }
            }
        }
        if add {
            self.new_tab(None);
        }
        if let Some(a) = arrange {
            self.apply_arrange(a);
        }
    }

    pub(super) fn status_bar(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.focused_id() else { return };
        let mut toggle_notes = false;
        let mut toggle_browser = false;
        let mut toggle_sysmetrics = false;
        let mut toggle_remote = false;
        let mut toggle_voice = false;
        {
            let Some(p) = self.panes.get(&id) else { return };
            let proc = self.procs.get(&id);
            ui.horizontal_centered(|ui| {
                let kit = self.kit();
                let muted = kit.muted;
                let small = |t: String| RichText::new(t).size(ui_kit::TEXT_SMALL).color(muted);
                if let (Some(agent), Some(c)) = (proc.and_then(|x| x.agent), proc.and_then(|x| x.cauce.as_ref()))
                    && let Some(task) = c.task_for(agent)
                {
                    kit.chip(ui, &format!("◆ {task}"), kit.accent);
                }
                if !p.mcp_servers.is_empty() {
                    ui.label(
                        RichText::new(tf("status.mcp", &[("n", &p.mcp_servers.len().to_string())]))
                            .size(ui_kit::TEXT_SMALL)
                            .color(self.ui.muted),
                    )
                    .on_hover_text(p.mcp_servers.join(", "));
                }
                if let Some(name) = &p.profile {
                    let prof = profiles::by_name(&self.cfg, name);
                    let color = prof.and_then(|x| x.color.as_deref()).map(hex).unwrap_or(self.ui.accent);
                    let gh = prof.and_then(|x| x.github_user.as_deref()).map(|u| format!(" · gh {u}")).unwrap_or_default();
                    kit.chip(ui, &format!("{name}{gh}"), color);
                }
                // Lo de la derecha se dibuja después y encima: la ruta usa solo lo que dejó libre en el
                // cuadro anterior y, si no entra, pierde el principio (lo útil es el final).
                let right_id = Id::unique("status-right-w");
                let right_w = ui.ctx().data(|d| d.get_temp::<f32>(right_id)).unwrap_or(0.0);
                let fg = proc.and_then(|x| x.foreground.clone()).map(|fg| format!("· {fg}"));
                if let Some(cwd) = proc.and_then(|x| x.cwd.as_ref()) {
                    let font = FontId::proportional(ui_kit::TEXT_SMALL);
                    let gap = ui.spacing().item_spacing.x;
                    let fg_w = fg.as_ref().map(|f| text_width(ui, f, &font) + gap).unwrap_or(0.0);
                    let room = (ui.available_width() - right_w - fg_w - 16.0).max(48.0);
                    let full = short_path(cwd);
                    let shown = fit_tail(ui, &full, &font, room);
                    let resp = ui.label(small(shown.clone()));
                    if shown != full {
                        resp.on_hover_text(full);
                    }
                }
                if let Some(fg) = fg {
                    ui.label(small(fg));
                }
                self.plugin_segments(ui);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    self.awake_indicator(ui);
                    {
                        let listening = self.features.voice.listening();
                        let speaking_on = self.features.voice.speaking_on();
                        let col = if listening {
                            kit.danger
                        } else if speaking_on {
                            self.ui.accent
                        } else {
                            self.ui.text
                        };
                        let fill = if listening {
                            kit.danger.gamma_multiply(0.18)
                        } else if speaking_on {
                            self.ui.accent.gamma_multiply(0.18)
                        } else {
                            lift(self.ui.surface, 0.04)
                        };
                        let stroke = if listening {
                            Stroke::new(1.0, kit.danger.gamma_multiply(0.7))
                        } else if speaking_on {
                            Stroke::new(1.0, self.ui.accent.gamma_multiply(0.6))
                        } else {
                            Stroke::new(1.0, self.ui.muted.gamma_multiply(0.22))
                        };
                        let icon = if listening {
                            "●"
                        } else if speaking_on {
                            "◉"
                        } else {
                            "◎"
                        };
                        let btn = egui::Button::new(
                            RichText::new(format!("{icon} {}", t("voice.title"))).size(ui_kit::TEXT_BODY).color(col),
                        )
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(5))
                        .min_size(vec2(0.0, 22.0));
                        if ui.add(btn).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(t("voice.status_tip")).clicked() {
                            toggle_voice = true;
                        }
                    }
                    {
                        let on = self.features.remote.active();
                        let clients = self.features.remote.clients();
                        let col = if on { self.ui.accent } else { self.ui.text };
                        let fill = if on { self.ui.accent.gamma_multiply(0.18) } else { lift(self.ui.surface, 0.04) };
                        let stroke = if on {
                            Stroke::new(1.0, self.ui.accent.gamma_multiply(0.6))
                        } else {
                            Stroke::new(1.0, self.ui.muted.gamma_multiply(0.22))
                        };
                        let lbl = if on && clients > 0 {
                            format!("◈ {} · {clients}", t("remote.title"))
                        } else {
                            format!("◇ {}", t("remote.title"))
                        };
                        let btn = egui::Button::new(RichText::new(lbl).size(ui_kit::TEXT_BODY).color(col))
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(CornerRadius::same(5))
                            .min_size(vec2(0.0, 22.0));
                        if ui.add(btn).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(t("remote.status_tip")).clicked() {
                            toggle_remote = true;
                        }
                    }
                    if self.cfg.system_metrics.enabled {
                        let on = self.features.sysmetrics.shown(&self.cfg);
                        let col = if on { self.ui.accent } else { self.ui.text };
                        let fill = if on { self.ui.accent.gamma_multiply(0.18) } else { lift(self.ui.surface, 0.04) };
                        let stroke = if on {
                            Stroke::new(1.0, self.ui.accent.gamma_multiply(0.6))
                        } else {
                            Stroke::new(1.0, self.ui.muted.gamma_multiply(0.22))
                        };
                        let btn = egui::Button::new(
                            RichText::new(format!("📊 {}", t("sysmetrics.tab"))).size(ui_kit::TEXT_BODY).color(col),
                        )
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(5))
                        .min_size(vec2(0.0, 22.0));
                        if ui
                            .add(btn)
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text(t("sysmetrics.status_tip"))
                            .clicked()
                        {
                            toggle_sysmetrics = true;
                        }
                    }
                    if self.cfg.notes.enabled {
                        let on = self.features.notes.shown(&self.cfg);
                        let col = if on { self.ui.accent } else { self.ui.text };
                        let fill = if on { self.ui.accent.gamma_multiply(0.18) } else { lift(self.ui.surface, 0.04) };
                        let stroke = if on {
                            Stroke::new(1.0, self.ui.accent.gamma_multiply(0.6))
                        } else {
                            Stroke::new(1.0, self.ui.muted.gamma_multiply(0.22))
                        };
                        let btn = egui::Button::new(
                            RichText::new(format!("✎ {}", t("notes.title"))).size(ui_kit::TEXT_BODY).color(col),
                        )
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(5))
                        .min_size(vec2(0.0, 22.0));
                        if ui.add(btn).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(t("notes.status_tip")).clicked() {
                            toggle_notes = true;
                        }
                    }
                    if self.cfg.browser.enabled {
                        let active_cdp = !self.browser.cdp_ports.is_empty();
                        let on = self.browser_open();
                        let col = if on || active_cdp { self.ui.accent } else { self.ui.text };
                        let fill = if on { self.ui.accent.gamma_multiply(0.18) } else { lift(self.ui.surface, 0.04) };
                        let stroke = if on || active_cdp {
                            Stroke::new(1.0, self.ui.accent.gamma_multiply(0.6))
                        } else {
                            Stroke::new(1.0, self.ui.muted.gamma_multiply(0.22))
                        };
                        let btn = egui::Button::new(
                            RichText::new(format!("🌐 {}", t("browser.tab"))).size(ui_kit::TEXT_BODY).color(col),
                        )
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(5))
                        .min_size(vec2(0.0, 22.0));
                        if ui.add(btn).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(t("browser.status_tip")).clicked()
                        {
                            toggle_browser = true;
                        }
                    }
                    ui.add_space(2.0);
                    ui.label(small(format!("{}×{}", p.cols, p.rows)));
                    if let Some(q) = p.hook.as_ref().map(|h| &h.quota) {
                        let warn = kit.warn;
                        for (key, value) in [("quota.seven", q.seven_day), ("quota.five", q.five_hour)] {
                            if let Some((pct, reset)) = value {
                                let color = if pct >= 80.0 { warn } else { muted };
                                ui.label(
                                    RichText::new(format!("{} ·", tf(key, &[("p", &format!("{pct:.0}"))])))
                                        .size(ui_kit::TEXT_SMALL)
                                        .color(color),
                                )
                                .on_hover_text(tf("quota.resets", &[("t", &until(reset))]));
                            }
                        }
                        if let Some(c) = q.cost_usd {
                            ui.label(self.budget_cost_text(id, c));
                        }
                    }
                    let claude = proc.and_then(|x| x.claude.as_ref());
                    let q = p.hook.as_ref().map(|h| &h.quota);
                    let total_tokens = claude
                        .map(|c| c.total_tokens)
                        .filter(|&n| n > 0)
                        .or_else(|| q.and_then(|q| q.total_tokens).filter(|&n| n > 0));
                    let context_tokens = claude.and_then(|c| c.context_tokens).or_else(|| q.and_then(|q| q.context_tokens));
                    let model = claude.and_then(|c| c.model.as_deref()).or_else(|| q.and_then(|q| q.model.as_deref()));
                    if let Some(n) = total_tokens {
                        ui.label(small(format!("Σ {} tokens ·", fmt_tokens(n))));
                    }
                    if let Some(t) = context_tokens {
                        ui.label(
                            RichText::new(tf("status.context", &[("n", &fmt_tokens(t))]))
                                .size(ui_kit::TEXT_SMALL)
                                .color(self.ui.accent),
                        );
                    }
                    if let Some(m) = model {
                        ui.label(small(format!("{m} ·")));
                    }
                    if let Some(e) = &self.error {
                        kit.error(ui, e);
                    }
                    let used = ui.min_rect().width();
                    ui.ctx().data_mut(|d| d.insert_temp(right_id, used));
                });
            });
        }
        if toggle_sysmetrics {
            self.with_features(|fs, cx| fs.sysmetrics.toggle(cx));
        }
        if toggle_notes {
            self.toggle_notes();
        }
        if toggle_browser {
            self.toggle_browser();
        }
        if toggle_remote {
            self.features.remote.toggle_modal();
        }
        if toggle_voice {
            self.features.voice.toggle_modal();
        }
    }

    /// Aviso flotante que aparece y se desvanece (tema cambiado, sesiones retomadas...).
    pub(super) fn paint_toast(&mut self, ui: &mut egui::Ui) {
        let Some((msg, at, kind)) = &self.toast else { return };
        let t = at.elapsed().as_secs_f32();
        // The twin of a notification stays a bit longer: it may be the only place you see it.
        let total = if kind.is_some() { 3.2 } else { 2.2 };
        if t > total {
            self.toast = None;
            return;
        }
        let alpha = if !self.cfg.ui.animations { 1.0 } else { (t / 0.15).min(1.0).min((total - t) / 0.4) };
        let rise = if self.cfg.ui.animations { (1.0 - (t / 0.25).min(1.0)) * 10.0 } else { 0.0 };
        let screen = ui.ctx().content_rect();
        let font = FontId::proportional(ui_kit::TEXT_LEAD);
        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("toast")));
        let galley = painter.layout_no_wrap(msg.clone(), font, self.ui.text.gamma_multiply(alpha));
        let color = kind.map(|k| k.color(&self.cfg.notify));
        // A colored toast: a bar of its kind's color on the left and the notifications' pet.
        let pet = kind.and(self.notice_pet.as_ref());
        let pet_scale = pet.map(|sp| (20.0 / sp.size(1.0).y.max(1.0)).clamp(0.5, 2.0)).unwrap_or(0.0);
        let pet_size = pet.map(|sp| sp.size(pet_scale)).unwrap_or(egui::Vec2::ZERO);
        let lead = if color.is_some() { 10.0 } else { 0.0 } + if pet.is_some() { pet_size.x + 8.0 } else { 0.0 };
        let size = vec2(galley.size().x + 28.0 + lead, galley.size().y.max(pet_size.y) + 14.0);
        let pos = egui::pos2(screen.center().x - size.x / 2.0, screen.bottom() - 64.0 + rise);
        let r = Rect::from_min_size(pos, size);
        painter.rect_filled(r, CornerRadius::same(10), self.ui.surface.gamma_multiply(0.97 * alpha));
        let border = color.unwrap_or(self.ui.accent);
        painter.rect_stroke(
            r,
            CornerRadius::same(10),
            Stroke::new(if color.is_some() { 1.5 } else { 1.0 }, border.gamma_multiply(0.6 * alpha)),
            egui::StrokeKind::Inside,
        );
        if let Some(c) = color {
            let bar = Rect::from_min_size(r.min + vec2(6.0, 7.0), vec2(4.0, r.height() - 14.0));
            painter.rect_filled(bar, CornerRadius::same(2), c.gamma_multiply(alpha));
        }
        let mut x = pos.x + 14.0 + if color.is_some() { 10.0 } else { 0.0 };
        if let Some(p) = pet {
            p.paint_still(&painter, egui::pos2(x, r.center().y - pet_size.y / 2.0), pet_scale);
            x += pet_size.x + 8.0;
        }
        painter.galley(egui::pos2(x, r.center().y - galley.size().y / 2.0), galley, self.ui.text);
        if !self.cfg.ui.animations {
            ui.ctx().request_repaint_after(Duration::from_secs_f32((total - t).max(0.02)));
        } else if (0.25..1.8).contains(&t) {
            ui.ctx().request_repaint_after(Duration::from_secs_f32(1.8 - t));
        } else {
            ui.ctx().request_repaint();
        }
    }
}
