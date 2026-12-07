//! Renderizado del mosaico de terminales, apertura de enlaces y barra de búsqueda.

use super::*;

impl App {
    pub(super) fn terminals(&mut self, ui: &mut egui::Ui) {
        let area = ui.max_rect();
        self.last_area = area;
        let term_id = Id::unique(TERM_ID);
        let Some(tab) = self.tabs.get(self.active) else { return };
        let mut rects = Vec::new();
        let mut dividers: Vec<Divider> = Vec::new();
        tab.root.layout(area, &mut rects, &mut dividers, &mut Vec::new());
        let focused = tab.focused;
        let multi = rects.len() > 1;
        let has_focus = ui.memory(|m| m.has_focus(term_id));
        let font = FontId::monospace(self.font_size);
        let pad = self.cfg.window.padding;

        let mut focus_to = None;
        // Archivos arrastrados desde el sistema: su ruta se pega en el panel de abajo (o el enfocado).
        let (files_hovering, dropped) = ui.input(|i| {
            (
                !i.raw.hovered_files.is_empty(),
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_path_buf())
                    .filter(|p| !p.as_os_str().is_empty())
                    .collect::<Vec<_>>(),
            )
        });
        let drop_target = if files_hovering || !dropped.is_empty() {
            let pos = ui.ctx().pointer_hover_pos();
            pos.and_then(|pos| rects.iter().find(|(_, r)| r.contains(pos)).map(|(id, _)| *id)).or(Some(focused))
        } else {
            None
        };
        if !dropped.is_empty()
            && let Some(id) = drop_target
            && let Some(p) = self.panes.get_mut(&id)
        {
            p.paste(&finder::quote_dropped(&dropped));
            focus_to = Some(id);
            self.images_dropped(id, &dropped);
        }
        let link_mod = ui.input(|i| if IS_MAC { i.modifiers.mac_cmd } else { i.modifiers.ctrl });
        let mut open_link: Option<(PaneId, Found)> = None;
        let mut search_rect = None;
        let mut menus = Vec::new();
        let mut reveal = false;
        let mut a11y_panes = Vec::new();
        self.images_drain();

        // Paneles.
        for (id, rect) in &rects {
            let inner = rect.shrink(pad);
            let strip_h = self.image_strip_height(*id);
            let inner = if strip_h > 0.0 {
                Rect::from_min_max(inner.min, egui::pos2(inner.max.x, (inner.max.y - strip_h).max(inner.min.y + self.cell.y)))
            } else {
                inner
            };
            let strip_top = (rect.max.y - strip_h).max(inner.bottom());
            a11y_panes.push((*id, *rect, inner));
            let resp = ui.interact(*rect, Id::unique(("pane", *id)), Sense::click_and_drag());
            let cols = (inner.width() / self.cell.x).floor() as usize;
            let flash = self.shell_flash_mark(*id, cols);
            let Some(p) = self.panes.get_mut(id) else { continue };
            let rows = (inner.height() / self.cell.y).floor() as usize;
            p.resize(cols, rows, self.cell);

            // Ratón: selección y scroll. Con ⌘ (Ctrl fuera de macOS) los links y rutas se abren.
            let pointer = ui.input(|i| i.pointer.interact_pos());
            let mut marks: Vec<Mark> = Vec::new();
            // Secretos a la vista: se dibujan tapados; ⌘ + clic sobre uno los muestra unos segundos.
            let hidden = self.guard.screen.hidden_cells_cached(*id, p.changes, &p.term.lock(), self.cfg.secrets.mask);
            let on_secret = resp.hovered()
                && link_mod
                && ui.ctx().pointer_hover_pos().is_some_and(|pos| {
                    let (col, row) = p.mouse_cell(inner, self.cell, pos);
                    hidden.iter().any(|h| h.line == row as i32 && h.cols.contains(&col))
                });
            let link = match (resp.hovered() && link_mod && !on_secret, ui.ctx().pointer_hover_pos()) {
                (true, Some(pos)) => {
                    let (point, _) = p.point_at(inner, self.cell, pos);
                    let term = p.term.lock();
                    hyperlink_at(&term, point).or_else(|| self.patterns.at(&term, point))
                }
                _ => None,
            };
            if let Some(f) = &link {
                marks.push(Mark { range: f.range.clone(), bg: None, fg: Some(self.ui.accent), underline: true });
            }
            marks.extend(flash);
            // El programa pidió el ratón (vim, htop, lazygit...): se le reportan clics, arrastre y
            // rueda. Con ⇧ se selecciona texto como siempre, igual que en las demás terminales.
            let mode = p.mode();
            let mods = ui.input(|i| i.modifiers);
            let mouse_mode = mode.intersects(TermMode::MOUSE_MODE) && !mods.shift && link.is_none() && !on_secret;
            if mouse_mode {
                for ev in ui.input(|i| i.events.clone()) {
                    match ev {
                        egui::Event::PointerButton { pos, button, pressed, .. }
                            if inner.contains(pos) || (!pressed && p.mouse_held.is_some()) =>
                        {
                            let code = match button {
                                egui::PointerButton::Primary => 0,
                                egui::PointerButton::Middle => 1,
                                egui::PointerButton::Secondary => 2,
                                _ => continue,
                            };
                            let at = p.mouse_cell(inner, self.cell, pos);
                            p.mouse_report(code, at, pressed, mods);
                            p.mouse_held = pressed.then_some(code);
                            if pressed {
                                focus_to = Some(*id);
                            }
                        }
                        egui::Event::PointerMoved(pos) if inner.contains(pos) => {
                            let at = p.mouse_cell(inner, self.cell, pos);
                            if p.mouse_last != Some(at) {
                                p.mouse_last = Some(at);
                                match p.mouse_held {
                                    Some(b) if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => {
                                        p.mouse_report(b + 32, at, true, mods)
                                    }
                                    None if mode.contains(TermMode::MOUSE_MOTION) => p.mouse_report(3 + 32, at, true, mods),
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if resp.hovered()
                    && let Some(pos) = ui.ctx().pointer_hover_pos()
                {
                    let dy = ui.input(|i| i.smooth_scroll_delta.y);
                    let acc = self.scroll_acc.entry(*id).or_default();
                    *acc += dy;
                    let lines = (*acc / self.cell.y).trunc() as i32;
                    if lines != 0 {
                        *acc -= lines as f32 * self.cell.y;
                        let at = p.mouse_cell(inner, self.cell, pos);
                        let wheel = if lines > 0 { 64 } else { 65 };
                        for _ in 0..lines.unsigned_abs().min(10) {
                            p.mouse_report(wheel, at, true, mods);
                        }
                    }
                    ui.ctx().set_cursor_icon(CursorIcon::Default);
                }
            }
            if mouse_mode {
                // Ya lo manejó el programa.
            } else if resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
                if on_secret {
                    reveal = true;
                } else if let Some(f) = link.clone() {
                    open_link = Some((*id, f));
                } else if let Some(pos) = pointer
                    && (strip_h <= 0.0 || pos.y < strip_top)
                {
                    let now = Instant::now();
                    let clicks = match self.last_click {
                        Some((t, p0, n)) if now - t < Duration::from_millis(400) && p0.distance(pos) < 4.0 => (n % 3) + 1,
                        _ => 1,
                    };
                    self.last_click = Some((now, pos, clicks));
                    p.mouse_down(inner, self.cell, pos, clicks);
                }
                focus_to = Some(*id);
            }
            if !mouse_mode
                && resp.dragged()
                && let Some(pos) = pointer
            {
                p.mouse_drag(inner, self.cell, pos);
            }
            if ui.input(|i| i.pointer.primary_released()) {
                p.mouse_up();
            }
            // Clic derecho (si el programa no pidió el ratón): menú del panel, con la línea de abajo.
            if !mouse_mode {
                if resp.secondary_clicked()
                    && let Some(pos) = pointer
                {
                    self.shell_ui.menu_at = Some((*id, p.point_at(inner, self.cell, pos).0.line.0));
                }
                menus.push((*id, resp.clone()));
            }
            if resp.hovered() && !mouse_mode {
                let dy = ui.input(|i| i.smooth_scroll_delta.y);
                if dy != 0.0 {
                    let acc = self.scroll_acc.entry(*id).or_default();
                    *acc += dy;
                    let lines = (*acc / self.cell.y).trunc() as i32;
                    if lines != 0 {
                        *acc -= lines as f32 * self.cell.y;
                        p.scroll(lines);
                    }
                }
                let in_strip = strip_h > 0.0 && ui.ctx().pointer_hover_pos().is_some_and(|pos| pos.y >= strip_top);
                ui.ctx().set_cursor_icon(if in_strip {
                    CursorIcon::Default
                } else if link.is_some() || on_secret {
                    CursorIcon::PointingHand
                } else {
                    CursorIcon::Text
                });
            }

            // Coincidencias de la búsqueda: todas suaves y la actual con el acento.
            if self.term_search.open && self.search_pane == Some(*id) {
                search_rect = Some(*rect);
                let current = self.term_search.current.clone();
                for m in self.term_search.visible(&p.term.lock()) {
                    let is_current = current.as_ref().is_some_and(|c| c.start() == m.start());
                    let (bg, fg) = if is_current {
                        (self.ui.accent, Some(self.theme.bg))
                    } else {
                        (self.ui.accent.gamma_multiply(0.30), None)
                    };
                    marks.push(Mark { range: m, bg: Some(bg), fg, underline: false });
                }
            }
            let hints = self.hints.as_ref().filter(|(hid, _)| hid == id).map(|(_, h)| h);
            if let Some(h) = hints {
                for (label, f) in &h.items {
                    if label.starts_with(&h.typed) {
                        marks.push(Mark {
                            range: f.range.clone(),
                            bg: Some(self.ui.accent.gamma_multiply(0.18)),
                            fg: None,
                            underline: true,
                        });
                    }
                }
            }

            let is_focused = *id == focused && has_focus;
            self.painted.push(*id);
            let painter = ui.painter_at(*rect);
            if self.theme.fill.is_opaque() {
                painter.rect_filled(*rect, 0.0, self.theme.bg);
            }
            p.paint(
                &painter,
                inner,
                self.cell,
                &font,
                self.glyph_h,
                &self.theme,
                View { focused: is_focused, marks: &marks, hidden: &hidden },
            );
            if let Some(h) = hints {
                let offset = p.display_offset();
                // La etiqueta tapa las primeras celdas del texto (como en kitty o WezTerm): ocupa la
                // celda entera para que se lea igual que el resto de la terminal.
                for (label, f) in h.items.iter().filter(|(l, _)| l.starts_with(&h.typed)) {
                    let start = f.range.start();
                    let at = egui::pos2(
                        inner.left() + start.column.0 as f32 * self.cell.x,
                        inner.top() + (start.line.0 + offset) as f32 * self.cell.y,
                    );
                    let w = label.chars().count() as f32 * self.cell.x;
                    let r = Rect::from_min_size(at, vec2(w, self.cell.y)).expand2(vec2(2.0, 0.0)).intersect(inner);
                    painter.rect_filled(r, CornerRadius::same(3), self.ui.accent);
                    let rest = &label[h.typed.len()..];
                    let text = format!("{}{rest}", " ".repeat(h.typed.len()));
                    painter.text(r.center(), Align2::CENTER_CENTER, text, font.clone(), self.theme.bg);
                }
            }
            if files_hovering && drop_target == Some(*id) {
                painter.rect_filled(rect.shrink(4.0), CornerRadius::same(10), self.ui.accent.gamma_multiply(0.10));
                painter.rect_stroke(
                    rect.shrink(4.0),
                    CornerRadius::same(10),
                    Stroke::new(1.5, self.ui.accent),
                    egui::StrokeKind::Inside,
                );
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    t("drop.files"),
                    FontId::proportional(ui_kit::TEXT_HEADING),
                    self.ui.text,
                );
            }
            let dim = ui.ctx().animate_bool(Id::unique(("pane-dim", *id)), multi && *id != focused);
            if dim > 0.0 {
                painter.rect_filled(*rect, 0.0, Color32::from_black_alpha((50.0 * dim) as u8));
            }
        }

        self.paint_pasted_images(ui, &a11y_panes);

        // Divisores arrastrables.
        let mut drag = None;
        for d in &dividers {
            ui.painter().rect_filled(d.line, 0.0, self.ui.surface);
            let r = ui.interact(d.handle, Id::unique(("div", d.path.clone())), Sense::drag());
            if r.hovered() || r.dragged() {
                ui.ctx().set_cursor_icon(match d.dir {
                    Dir::Row => CursorIcon::ResizeHorizontal,
                    Dir::Column => CursorIcon::ResizeVertical,
                });
            }
            if r.dragged()
                && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
            {
                let ratio = match d.dir {
                    Dir::Row => (pos.x - d.area.left()) / d.area.width(),
                    Dir::Column => (pos.y - d.area.top()) / d.area.height(),
                };
                drag = Some((d.path.clone(), ratio.clamp(0.1, 0.9)));
            }
        }
        if let Some((path, ratio)) = drag
            && let Some(r) = self.tabs[self.active].root.ratio_at(&path)
        {
            *r = ratio;
        }

        if !self.pets.is_empty() && self.cfg.pet.place == "terminal" {
            let w = (area.width() * 0.5).min(460.0);
            let strip_h = self.pet_strip(w).height();
            let strip = Rect::from_min_max(
                egui::pos2(area.right() - w - 8.0, area.bottom() - strip_h),
                egui::pos2(area.right() - 8.0, area.bottom() - 4.0),
            );
            let resp = ui.interact(strip, Id::unique("pet-strip"), Sense::click());
            let focused_win = ui.ctx().input(|i| i.viewport().focused.unwrap_or(true));
            let mood = self.pet_mood(focused_win);
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("pets")));
            self.paint_pets(&painter, &painter, strip, mood, &resp);
        }

        // Soltar una pestaña o sesión arrastrada: la mitad iluminada del panel (o del área completa si
        // se arrastra la propia pestaña activa) muestra dónde va a quedar.
        let drag_pos = ui.input(|i| i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()));
        if let Some(item) = egui::DragAndDrop::payload::<DragItem>(ui.ctx())
            && self.can_attach(*item)
            && let Some(pos) = drag_pos.filter(|p| area.contains(*p))
        {
            let (target_pane, zone_rect) = match *item {
                DragItem::Tab(i) if i == self.active => (None, area),
                DragItem::Pane(id) => rects
                    .iter()
                    .find(|(_, r)| r.contains(pos))
                    .map(|(pid, r)| if *pid == id { (None, area) } else { (Some(*pid), *r) })
                    .unwrap_or((None, area)),
                DragItem::Tab(_) => {
                    rects.iter().find(|(_, r)| r.contains(pos)).map(|(pid, r)| (Some(*pid), *r)).unwrap_or((None, area))
                }
            };
            let zone = Zone::from_point(zone_rect, pos);
            let half = zone.preview_rect(zone_rect);
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("drop-zone")));
            let r = half.shrink(6.0);
            painter.rect_filled(r, CornerRadius::same(10), self.ui.accent.gamma_multiply(0.10));
            painter.rect_stroke(
                r,
                CornerRadius::same(10),
                Stroke::new(1.5, self.ui.accent.gamma_multiply(0.7)),
                egui::StrokeKind::Inside,
            );
            painter.text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                t("drop.hint"),
                FontId::proportional(ui_kit::TEXT_BODY),
                self.ui.text,
            );
            if ui.input(|i| i.pointer.any_released()) {
                egui::DragAndDrop::clear_payload(ui.ctx());
                self.apply_arrange(Arrange::AttachAt(*item, target_pane, zone));
                return;
            }
        }

        self.term_menus(menus, pad);
        if let Some((id, f)) = open_link {
            self.open_found(id, &f);
        }
        if let Some(rect) = search_rect {
            self.search_bar(ui, rect);
        } else if self.term_search.open && !self.search_pane.is_some_and(|id| rects.iter().any(|(r, _)| *r == id)) {
            // El panel de la búsqueda ya no está a la vista (otra pestaña, se cerró).
            self.term_search.close();
        }

        if reveal {
            self.reveal_secrets();
        }
        if let Some(id) = focus_to {
            self.tabs[self.active].focused = id;
            ui.memory_mut(|m| m.request_focus(term_id));
        }

        // El IME (acentos con tecla muerta, ñ, etc.) se posiciona en el cursor del panel activo.
        if let Some((_, rect)) = rects.iter().find(|(id, _)| *id == focused)
            && ui.memory(|m| m.has_focus(term_id))
        {
            let r = rect.shrink(pad);
            ui.ctx().output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    rect: r,
                    cursor_rect: Rect::from_min_size(r.min, self.cell),
                    purpose: egui::IMEPurpose::Terminal,
                    should_interrupt_composition: false,
                })
            });
        }
        // El foco de la terminal tiene que ser de un widget de este cuadro: si no, egui lo suelta en
        // el siguiente (y `input` lo vuelve a pedir), y el cursor alternaba lleno/hueco en cada cuadro.
        // Con la accesibilidad prendida lo registra el nodo del panel enfocado (`a11y_panes`).
        if !a11y_view::a11y_active(ui.ctx())
            && let Some((_, rect)) = rects.iter().find(|(id, _)| *id == focused)
        {
            ui.interact(*rect, term_id, Sense::focusable_noninteractive());
        }
        let kb = ui.memory(|m| m.has_focus(term_id)).then_some(self.tabs[self.active].focused);
        self.a11y_panes(ui, &a11y_panes, kb);
    }

    /// Abre un link en el navegador o un `archivo:línea` en el editor.
    pub(super) fn open_found(&mut self, id: PaneId, f: &Found) {
        match f.kind {
            Kind::Url => platform::open(&f.text),
            _ => {
                let cwd = self.procs.get(&id).and_then(|x| x.cwd.clone());
                let (path, line, col) = finder::split_location(&f.text, cwd.as_deref());
                // Un .md se lee con formato aquí mismo (sin línea: con `archivo.md:12` se quiere editar).
                if line.is_none()
                    && self.cfg.terminal.markdown_preview
                    && crate::reader::is_markdown(&path)
                    && path.is_file()
                    && self.open_markdown(id, path.clone())
                {
                    return;
                }
                if path.exists() {
                    platform::open_at(&path, line, col, self.cfg.terminal.editor.as_deref());
                } else {
                    self.toast(tf("link.missing", &[("p", &f.text)]));
                }
            }
        }
    }

    /// Barra flotante de búsqueda arriba a la derecha del panel.
    pub(super) fn search_bar(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let Some(id) = self.search_pane else { return };
        let width = 360.0_f32.min(rect.width() - 16.0);
        let pos = egui::pos2(rect.right() - width - 8.0, rect.top() + 8.0);
        let (accent, muted, surface, text) = (self.ui.accent, self.ui.muted, self.ui.surface, self.ui.text);
        let mut close = false;
        let mut step: Option<bool> = None;
        let mut changed = false;
        let focus = std::mem::take(&mut self.term_search.focus);
        let count = match (self.term_search.query.is_empty(), self.term_search.total, self.term_search.index) {
            (true, _, _) => String::new(),
            (false, 0, _) => t("search.none").to_string(),
            (false, n, Some(i)) => format!("{i}/{n}"),
            (false, n, None) => n.to_string(),
        };
        egui::Area::new(Id::unique("search-bar")).fixed_pos(pos).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(surface)
                .stroke(Stroke::new(1.0, accent.gamma_multiply(0.5)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.set_width(width - 16.0);
                    ui.horizontal(|ui| {
                        let edit = egui::TextEdit::singleline(&mut self.term_search.query)
                            .id(Id::unique("search-input"))
                            .hint_text(t("search.hint"))
                            .frame(egui::Frame::NONE)
                            .text_color(text)
                            .desired_width(width - 150.0);
                        let resp = ui.add(edit);
                        if focus {
                            resp.request_focus();
                        }
                        changed = resp.changed();
                        let (enter, shift, esc) =
                            ui.input(|i| (i.key_pressed(Key::Enter), i.modifiers.shift, i.key_pressed(Key::Escape)));
                        if resp.lost_focus() && enter {
                            step = Some(!shift);
                            resp.request_focus();
                        }
                        if esc && (resp.has_focus() || resp.lost_focus()) {
                            close = true;
                        }
                        ui.label(RichText::new(count).size(ui_kit::TEXT_SMALL).color(muted)).on_hover_text(t("search.help"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let small =
                                |s: &str| egui::Button::new(RichText::new(s).size(ui_kit::TEXT_BODY).color(muted)).frame(false);
                            if self.kit().dismiss_button(ui, t("a11y.close")) {
                                close = true;
                            }
                            let newer = t("search.newer");
                            if ui.add(small("↓")).on_hover_text(newer).accessible_name(newer).clicked() {
                                step = Some(false);
                            }
                            let older = t("search.older");
                            if ui.add(small("↑")).on_hover_text(older).accessible_name(older).clicked() {
                                step = Some(true);
                            }
                        });
                    });
                });
        });
        if close {
            self.term_search.close();
            ui.memory_mut(|m| m.request_focus(Id::unique(TERM_ID)));
            return;
        }
        let Some(p) = self.panes.get(&id) else { return };
        if changed || step.is_some() {
            let term = p.term.lock();
            if changed {
                self.term_search.refresh(&term);
            } else if let Some(older) = step {
                self.term_search.step(&term, older);
            }
            drop(term);
            if let Some(m) = self.term_search.current.clone() {
                p.scroll_to(*m.start());
            }
        }
    }
}
