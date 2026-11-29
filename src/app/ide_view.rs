//! nictalope como «IDE» de Claude Code: el diff nativo de cada edición que propone (Aceptar /
//! Rechazar), la tarjeta de ediciones pendientes del sidebar y el contexto que se le manda
//! (selección del terminal, líneas del modo revisión). El protocolo está en `src/ide.rs`.

use super::*;
use crate::ide::{Event, Pending};
use crate::review::{FileStatus, LineKind};

/// Herramientas cuyo permiso se decide en el diff (Claude llama a `openDiff` para ellas).
const DIFF_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit"];

impl App {
    /// Abre el servidor IDE del panel `id` y devuelve las variables para su `claude`.
    pub(super) fn ide_env(
        &mut self,
        id: PaneId,
        cwd: Option<&std::path::Path>,
        prof: Option<&config::Profile>,
    ) -> HashMap<String, String> {
        let folder = cwd.map(std::path::Path::to_path_buf).or_else(dirs::home_dir).unwrap_or_default();
        // La ruta real, como la ve Claude (en macOS /tmp es /private/tmp).
        let folder = folder.canonicalize().unwrap_or(folder);
        let claude_dir = profiles::claude_dir(prof);
        self.ide.open(id, folder, claude_dir.as_deref()).unwrap_or_default()
    }

    /// Los pedidos de Claude, una vez por cuadro.
    pub(super) fn ide_tick(&mut self, window_focused: bool) {
        // Paneles cerrados: su servidor se cierra (y su lock file se borra).
        let panes = &self.panes;
        self.ide.servers.retain(|id, _| panes.contains_key(id));
        self.ide.queue.retain(|p| panes.contains_key(&p.pane));
        self.ide.recent.retain(|id| panes.contains_key(id));
        let events: Vec<Event> = self.ide.rx.try_iter().collect();
        for ev in events {
            match ev {
                Event::Connected { pane } => {
                    self.ide.recent.retain(|p| *p != pane);
                    self.ide.recent.push(pane);
                }
                Event::Disconnected { pane } => {
                    if !self.ide.connected(pane) {
                        self.ide.recent.retain(|p| *p != pane);
                    }
                }
                Event::OpenDiff { pane, client, diff, reply } => self.ide_arrived(pane, client, diff, reply, window_focused),
                Event::CloseTab { pane, client, tab } => {
                    for mut p in self.ide_take(|p| p.pane == pane && p.client == client && p.diff.tab == tab) {
                        if let Some(r) = p.reply.take() {
                            r.closed();
                        }
                    }
                }
                Event::CloseAll { pane, client } => {
                    for mut p in self.ide_take(|p| p.pane == pane && p.client == client) {
                        if let Some(r) = p.reply.take() {
                            r.closed();
                        }
                    }
                }
                Event::OpenFile { path, line } => {
                    platform::open_at(&path, line, None, self.cfg.terminal.editor.as_deref());
                }
            }
        }
        if self.ide.queue.is_empty() {
            self.ide.shown = false;
        }
        // Una selección mandada se borra cuando Claude termina el turno que la usó.
        let done: Vec<PaneId> = self
            .ide
            .selections
            .iter_mut()
            .filter_map(|(id, (_, seen))| {
                let working = self.panes.get(id).and_then(|p| p.hook.as_ref()).is_some_and(|h| h.working);
                *seen |= working;
                (*seen && !working || !self.panes.contains_key(id)).then_some(*id)
            })
            .collect();
        for id in done {
            if let Some((file, _)) = self.ide.selections.remove(&id) {
                if let Some(s) = self.ide.servers.get(&id) {
                    s.select(&file, "");
                }
                let _ = std::fs::remove_file(file);
            }
        }
    }

    fn ide_take(&mut self, pick: impl Fn(&Pending) -> bool) -> Vec<Pending> {
        let (out, keep) = std::mem::take(&mut self.ide.queue).into_iter().partition(|p| pick(p));
        self.ide.queue = keep;
        out
    }

    fn ide_arrived(
        &mut self,
        pane: PaneId,
        client: u64,
        diff: Box<crate::ide::DiffRequest>,
        reply: crate::ide::Reply,
        focused: bool,
    ) {
        if !self.panes.contains_key(&pane) {
            reply.reject(&diff.tab);
            return;
        }
        let name = self.display_name(pane);
        let file = diff.file.path.clone();
        // La misma pestaña reemplaza a la anterior (así lo hace VS Code).
        let tab = diff.tab.clone();
        drop(self.ide_take(|p| p.pane == pane && p.client == client && p.diff.tab == tab));
        self.ide.queue.push(Pending { pane, client, diff, reply: Some(reply), at: Instant::now() });
        // El pedido de permiso de la misma edición ya no hace falta en la bandeja: se decide en el diff.
        self.ide_drop_approvals(pane);
        if Some(pane) == self.focused_id() {
            self.ide.shown = true;
        } else {
            self.toast(tf("ide.toast", &[("agent", &name), ("file", &file)]));
        }
        if !focused {
            platform::notify("nictalope", &tf("ide.notify", &[("agent", &name), ("file", &file)]));
        }
    }

    /// Los pedidos de permiso de ediciones del panel se sueltan (Claude sigue con su diálogo y el diff).
    fn ide_drop_approvals(&mut self, pane: PaneId) {
        let mut i = 0;
        while i < self.approvals.len() {
            if self.approvals[i].pane == pane
                && self.approvals[i].reply.is_some()
                && DIFF_TOOLS.contains(&self.approvals[i].tool.as_str())
            {
                if let Some(r) = self.approvals.remove(i).reply {
                    let _ = r.send(String::new());
                }
            } else {
                i += 1;
            }
        }
    }

    /// ¿El permiso de esta herramienta lo decide el diff del IDE? Así la bandeja no lo frena.
    pub(super) fn ide_takes_edit(&self, pane: PaneId, tool: &str) -> bool {
        self.cfg.integrations.claude.ide && self.ide.connected(pane) && DIFF_TOOLS.contains(&tool)
    }

    pub(super) fn ide_pending(&self, pane: PaneId) -> bool {
        self.ide.queue.iter().any(|p| p.pane == pane)
    }

    /// El diff que se ve ahora: el primero del panel enfocado.
    fn ide_current(&self) -> Option<usize> {
        let focused = self.focused_id()?;
        if !self.ide.shown {
            return None;
        }
        self.ide.queue.iter().position(|p| p.pane == focused)
    }

    pub(super) fn ide_diff_visible(&self) -> bool {
        self.ide_current().is_some()
    }

    fn ide_decide(&mut self, index: usize, accept: bool) {
        if index >= self.ide.queue.len() {
            return;
        }
        let mut p = self.ide.queue.remove(index);
        if let Some(r) = p.reply.take() {
            if accept {
                r.accept(&p.diff.contents);
            } else {
                r.reject(&p.diff.tab);
            }
        }
        self.ide_drop_approvals(p.pane);
        // Al rechazar, Claude corta el turno sin `Stop`: el panel ya no espera un permiso.
        if let Some(h) = self.panes.get_mut(&p.pane).and_then(|x| x.hook.as_mut()) {
            h.needs_permission = false;
        }
        let key = if accept { "ide.accepted" } else { "ide.rejected" };
        self.toast(tf(key, &[("file", &p.diff.file.path)]));
        if self.ide.queue.iter().all(|q| q.pane != p.pane) {
            self.focus_pane(p.pane);
        }
    }

    /// Con el diff a la vista el teclado es suyo: ⌘↩ acepta, ⌘⌫ rechaza, Esc lo esconde.
    pub(super) fn ide_keys(&mut self, events: &[egui::Event]) -> bool {
        let Some(i) = self.ide_current() else { return false };
        for ev in events {
            if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev {
                match key {
                    Key::Escape if !self.palette.open => {
                        self.ide.shown = false;
                        if let Some(id) = self.focused_id() {
                            self.focus_pane(id);
                        }
                        return true;
                    }
                    Key::Enter if modifiers.command => {
                        self.ide_decide(i, true);
                        return true;
                    }
                    Key::Backspace if modifiers.command => {
                        self.ide_decide(i, false);
                        return true;
                    }
                    _ => {}
                }
            }
        }
        true
    }

    /// La edición propuesta: el diff con Aceptar y Rechazar.
    pub(super) fn ide_diff_ui(&mut self, ui: &mut egui::Ui) {
        let Some(i) = self.ide_current() else { return };
        let (pane, f, waited) = {
            let p = &self.ide.queue[i];
            (p.pane, p.diff.file.clone(), p.at.elapsed())
        };
        let total = self.ide.queue.iter().filter(|p| p.pane == pane).count();
        let name = self.display_name(pane);
        let c = &self.ui;
        let (text, muted, accent, surface, bg) = (c.text, c.muted, c.accent, c.surface, c.bg);
        let (green, red) = (self.theme.ansi[2], self.theme.ansi[1]);
        let mut decision = None;
        let mut hide = false;

        egui::Panel::top("ide-head")
            .exact_size(40.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(bg).inner_margin(Margin::symmetric(14, 8)))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let title = if f.status == FileStatus::Added { "ide.title_new" } else { "ide.title" };
                    ui.label(RichText::new(tf(title, &[("agent", &name)])).size(14.0).strong().color(text));
                    ui.label(RichText::new(&f.path).size(12.5).monospace().color(accent));
                    ui.label(RichText::new(format!("+{} −{}", f.added, f.removed)).size(11.5).monospace().color(muted));
                    if total > 1 {
                        ui.label(RichText::new(tf("ide.queue", &[("n", &total.to_string())])).size(11.5).color(muted));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(RichText::new("✕").size(13.0)).on_hover_text(t("ide.hide")).clicked() {
                            hide = true;
                        }
                        let secs = waited.as_secs();
                        ui.label(RichText::new(tf("ide.waiting", &[("s", &secs.to_string())])).size(11.0).color(muted));
                    });
                });
            });

        egui::Panel::bottom("ide-foot")
            .exact_size(44.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(bg).inner_margin(Margin::symmetric(14, 7)))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(RichText::new(t("ide.hint")).size(11.0).color(muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ok = egui::Button::new(RichText::new(t("ide.accept")).size(13.0).color(bg)).fill(green);
                        if ui.add(ok).clicked() {
                            decision = Some(true);
                        }
                        let no = egui::Button::new(RichText::new(t("ide.reject")).size(13.0).color(text)).fill(surface);
                        if ui.add(no).clicked() {
                            decision = Some(false);
                        }
                    });
                });
            });

        let mono = FontId::monospace((self.font_size - 1.0).clamp(9.0, 22.0));
        let (cw, row_h) = ui.ctx().fonts_mut(|fo| (fo.glyph_width(&mono, 'M'), fo.row_height(&mono)));
        let row_h = (row_h + 3.0).round();
        let gutter = cw * 10.0 + 12.0;
        let (fg, term_bg) = (self.theme.fg, self.theme.bg);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(term_bg)).show(ui, |ui| {
            egui::ScrollArea::both().id_salt(("ide-diff", pane, i)).auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if f.binary {
                    ui.add_space(20.0);
                    ui.label(RichText::new(t("review.binary")).color(muted));
                    return;
                }
                if f.lines.is_empty() {
                    ui.add_space(20.0);
                    ui.label(RichText::new(t("ide.same")).color(muted));
                    return;
                }
                let longest = f.lines.iter().map(|l| l.text.chars().count()).max().unwrap_or(0);
                let width = (gutter + cw * (longest as f32 + 4.0)).max(ui.available_width());
                for l in &f.lines {
                    let (rect, _) = ui.allocate_exact_size(vec2(width, row_h), Sense::hover());
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let painter = ui.painter();
                    let (fill, sign, color) = match l.kind {
                        LineKind::Added => (green.gamma_multiply(0.16), "+", fg),
                        LineKind::Removed => (red.gamma_multiply(0.16), "−", fg),
                        LineKind::Hunk => (surface.gamma_multiply(0.6), "", muted),
                        LineKind::Context => (Color32::TRANSPARENT, "", fg.gamma_multiply(0.8)),
                    };
                    painter.rect_filled(rect, 0.0, fill);
                    let y = rect.center().y;
                    if l.kind != LineKind::Hunk {
                        let num = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
                        let dim = muted.gamma_multiply(0.7);
                        painter.text(egui::pos2(rect.left() + cw * 4.5, y), Align2::RIGHT_CENTER, num(l.old), mono.clone(), dim);
                        painter.text(egui::pos2(rect.left() + cw * 9.0, y), Align2::RIGHT_CENTER, num(l.new), mono.clone(), dim);
                        let sc = if l.kind == LineKind::Added { green } else { red };
                        painter.text(egui::pos2(rect.left() + cw * 9.6, y), Align2::LEFT_CENTER, sign, mono.clone(), sc);
                    }
                    let shown = if l.kind == LineKind::Hunk { l.text.clone() } else { l.text.replace('\t', "    ") };
                    painter.text(egui::pos2(rect.left() + gutter, y), Align2::LEFT_CENTER, shown, mono.clone(), color);
                }
                if f.truncated {
                    ui.add_space(8.0);
                    ui.label(RichText::new(t("review.truncated")).size(11.0).color(muted));
                }
                ui.add_space(24.0);
            });
        });

        if let Some(accept) = decision {
            self.ide_decide(i, accept);
        } else if hide {
            self.ide.shown = false;
            self.focus_pane(pane);
        }
    }

    /// Tarjeta del sidebar con las ediciones que esperan y no se están viendo (de otros paneles o escondidas).
    pub(super) fn ide_card(&mut self, ui: &mut egui::Ui) {
        let current = self.ide_current();
        let items: Vec<(usize, PaneId, String, usize, usize)> = self
            .ide
            .queue
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != current)
            .map(|(i, p)| (i, p.pane, p.diff.file.path.clone(), p.diff.file.added, p.diff.file.removed))
            .collect();
        if items.is_empty() {
            return;
        }
        let mut open = None;
        let mut answer = None;
        egui::Frame::new()
            .fill(self.ui.surface)
            .stroke(Stroke::new(1.0, self.ui.accent.gamma_multiply(0.6)))
            .corner_radius(CornerRadius::same(self.cfg.ui.corner_radius + 2))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(tf("ide.card", &[("n", &items.len().to_string())])).size(12.0).strong().color(self.ui.text),
                );
                for (i, pane, file, added, removed) in &items {
                    ui.add_space(4.0);
                    let label = format!("{} · {}", self.display_name(*pane), truncate(file, 34));
                    let r = ui.add(egui::Label::new(RichText::new(label).size(11.5).color(self.ui.text)).sense(Sense::click()));
                    if r.on_hover_text(t("ide.card_open")).clicked() {
                        open = Some(*pane);
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("+{added} −{removed}")).size(10.5).monospace().color(self.ui.muted));
                        if ui.small_button(t("ide.accept")).clicked() {
                            answer = Some((*i, true));
                        }
                        if ui.small_button(t("ide.reject")).clicked() {
                            answer = Some((*i, false));
                        }
                    });
                }
            });
        ui.add_space(8.0);
        if let Some((i, accept)) = answer {
            self.ide_decide(i, accept);
        } else if let Some(pane) = open {
            self.focus_pane(pane);
            self.ide.shown = true;
        }
    }

    /// El Claude al que va el contexto: el del panel si está conectado; si no, uno de la misma
    /// pestaña; si no, el último que se conectó.
    fn ide_target(&self, source: PaneId) -> Option<PaneId> {
        if self.ide.connected(source) {
            return Some(source);
        }
        let tab = self.tabs.iter().find(|t| leaves(&t.root).contains(&source)).map(|t| leaves(&t.root)).unwrap_or_default();
        let connected = |id: &&PaneId| self.ide.connected(**id);
        self.ide
            .recent
            .iter()
            .rev()
            .find(|id| tab.contains(id) && connected(id))
            .or_else(|| self.ide.recent.iter().rev().find(connected))
            .copied()
    }

    /// Acción «mandar a Claude»: la línea del comentario abierto en la revisión o la selección del terminal.
    pub(super) fn ide_send_selection(&mut self) {
        if let Some(r) = &self.review
            && let Some((fi, li, _)) = &r.draft
            && let Some(f) = r.files.get(*fi)
            && let Some(l) = f.lines.get(*li)
        {
            let (pane, path, line) = (r.pane, r.root.join(&f.path), l.new.or(l.old));
            self.ide_mention(pane, &path, line);
            return;
        }
        let Some(id) = self.focused_id() else { return };
        match self.panes.get(&id).and_then(|p| p.selection_text()).filter(|s| !s.trim().is_empty()) {
            Some(text) => self.ide_send_text(id, &text),
            None => self.toast(t("ide.no_selection")),
        }
    }

    /// Le muestra a Claude un texto del terminal como selección («⧉ N líneas de … en nictalope»).
    /// Si trae un secreto, antes pregunta (la guardia de secretos, como al mandarle un prompt).
    pub(super) fn ide_send_text(&mut self, source: PaneId, text: &str) {
        if self.ide_target(source).is_none() {
            self.toast(t("ide.no_claude"));
            return;
        }
        if !self.hold_ide(source, text) {
            self.ide_select(source, text);
        }
    }

    /// Manda la selección sin preguntar (ya pasó por la guardia). Va en un archivo temporal porque
    /// Claude la toma de un archivo; se borra al terminar el turno.
    pub(super) fn ide_select(&mut self, source: PaneId, text: &str) {
        let Some(target) = self.ide_target(source) else {
            self.toast(t("ide.no_claude"));
            return;
        };
        let dir = std::env::temp_dir().join(format!("nictalope-{}", std::process::id()));
        let file = dir.join(format!("terminal-{source}.txt"));
        let text = text.trim_end_matches('\n');
        if std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, format!("{text}\n"))).is_err() {
            self.toast(t("ide.no_claude"));
            return;
        }
        let sent = self.ide.servers.get(&target).is_some_and(|s| s.select(&file, text));
        if sent {
            self.ide.selections.insert(target, (file, false));
            let n = text.lines().count().max(1);
            self.toast(tf("ide.sent_selection", &[("n", &n.to_string()), ("agent", &self.display_name(target))]));
            self.focus_pane(target);
        } else {
            self.toast(t("ide.no_claude"));
        }
    }

    /// `@archivo#L<n>` en el prompt del Claude del panel (o el más cercano).
    pub(super) fn ide_mention(&mut self, source: PaneId, path: &std::path::Path, line: Option<u32>) -> bool {
        let Some(target) = self.ide_target(source) else {
            self.toast(t("ide.no_claude"));
            return false;
        };
        let sent = self.ide.servers.get(&target).is_some_and(|s| s.mention(path, line, line));
        if sent {
            let at = match line {
                Some(l) => format!("{}#L{l}", short_path(path)),
                None => short_path(path),
            };
            self.toast(tf("ide.sent_mention", &[("at", &at), ("agent", &self.display_name(target))]));
        }
        sent
    }

    /// Ganchos de demo: NICTALOPE_DEMO_IDE=accept|reject decide cada diff a los
    /// NICTALOPE_DEMO_IDE_MS de llegar; NICTALOPE_DEMO_IDE_SHOT=<ruta.bmp> captura el primero (sin cerrar);
    /// NICTALOPE_DEMO_IDE_SELECT="texto" / NICTALOPE_DEMO_IDE_MENTION="ruta:línea" mandan contexto
    /// al Claude del panel enfocado a los NICTALOPE_DEMO_IDE_CTX_MS.
    pub(super) fn ide_dev_hooks(&mut self, since_start: Duration) {
        let ms = |k: &str, d: u64| Duration::from_millis(std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d));
        if let Some(i) = self.ide_current() {
            let waited = self.ide.queue[i].at.elapsed();
            if !self.ide.dev_done.contains(&"shot")
                && waited > Duration::from_millis(1500)
                && let Some(path) = std::env::var_os("NICTALOPE_DEMO_IDE_SHOT").map(PathBuf::from)
            {
                self.ide.dev_done.push("shot");
                self.ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let _ = write_bmp(&path, &img);
                })));
            }
            if let Ok(d) = std::env::var("NICTALOPE_DEMO_IDE")
                && waited > ms("NICTALOPE_DEMO_IDE_MS", 4000)
            {
                eprintln!("demo ide: {d} {}", self.ide.queue[i].diff.file.path);
                self.ide_decide(i, d == "accept");
            }
            self.ctx.request_repaint_after(Duration::from_millis(200));
        }
        if !self.ide.dev_done.contains(&"ctx") && since_start > ms("NICTALOPE_DEMO_IDE_CTX_MS", 20000) {
            self.ide.dev_done.push("ctx");
            let Some(id) = self.focused_id() else { return };
            if let Ok(text) = std::env::var("NICTALOPE_DEMO_IDE_SELECT") {
                self.ide_send_text(id, &text.replace("\\n", "\n"));
            }
            if let Ok(spec) = std::env::var("NICTALOPE_DEMO_IDE_MENTION")
                && let Some((path, line)) = spec.rsplit_once(':')
            {
                self.ide_mention(id, std::path::Path::new(path), line.parse().ok());
            }
        }
    }
}
