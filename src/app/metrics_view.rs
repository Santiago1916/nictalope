//! El panel de métricas: tokens y costo de Claude Code por día, proyecto, modelo, agente y perfil,
//! con la ventana de 5 h y los últimos 7 días. Ocupa el área del terminal, como la revisión.

use super::*;
use crate::metrics::{self, Dim, Panel, Report, Tokens, Window};

impl App {
    pub(super) fn toggle_metrics(&mut self) {
        if self.metrics.is_some() {
            self.close_metrics();
        } else {
            self.review = None;
            self.reader = None;
            self.hints = None;
            self.term_search.close();
            self.metrics = Some(Panel::new(&self.cfg, self.wake.clone()));
        }
    }

    pub(super) fn close_metrics(&mut self) {
        self.metrics = None;
        if let Some(id) = self.focused_id() {
            self.focus_pane(id);
        }
    }

    fn dim_name(d: Dim) -> &'static str {
        match d {
            Dim::Day => t("metrics.dim.day"),
            Dim::Project => t("metrics.dim.project"),
            Dim::Model => t("metrics.dim.model"),
            Dim::Agent => t("metrics.dim.agent"),
            Dim::Profile => t("metrics.dim.profile"),
        }
    }

    /// Texto de una fila según la dimensión (el proyecto por su carpeta, el perfil por su nombre).
    fn metrics_label(&self, dim: Dim, key: &str) -> String {
        match dim {
            Dim::Project => metrics::short_name(key).to_string(),
            Dim::Agent if key.is_empty() => t("metrics.main").to_string(),
            Dim::Agent if key == "subagent" => t("metrics.subagent").to_string(),
            Dim::Profile => metrics::root_label(&self.cfg, key),
            _ => key.to_string(),
        }
    }

    pub(super) fn metrics_ui(&mut self, ui: &mut egui::Ui) {
        let Some(mut panel) = self.metrics.take() else { return };
        let report = panel.report(&self.cfg.metrics.prices);
        let (progress, files, done_once) = {
            let s = panel.indexer.shared.lock().unwrap_or_else(|e| e.into_inner());
            (s.progress, s.files, s.done_once)
        };
        let c = &self.ui;
        let muted = c.muted;

        let mut week = false;
        let kit = self.kit();
        let close = kit
            .header(
                ui,
                "metrics-head",
                t("metrics.title"),
                t("metrics.close"),
                |ui| {
                    ui.add_space(10.0);
                    for (days, key) in [
                        (Some(7), "metrics.range_7"),
                        (Some(30), "metrics.range_30"),
                        (Some(90), "metrics.range_90"),
                        (None, "metrics.range_all"),
                    ] {
                        if ui.selectable_label(panel.days == days, RichText::new(t(key)).size(ui_kit::TEXT_BODY)).clicked() {
                            panel.days = days;
                        }
                    }
                    ui.add_space(10.0);
                    ui.label(RichText::new(t("metrics.by")).size(ui_kit::TEXT_SMALL).color(muted));
                    for d in Dim::ALL {
                        if ui.selectable_label(panel.dim == d, RichText::new(Self::dim_name(d)).size(ui_kit::TEXT_BODY)).clicked()
                        {
                            panel.dim = d;
                        }
                    }
                },
                |ui| {
                    if ui
                        .button(RichText::new(t("metrics.week_card")).size(ui_kit::TEXT_BODY))
                        .on_hover_text(t("act.week"))
                        .clicked()
                    {
                        week = true;
                    }
                    let status = match progress {
                        Some((done, total)) if total > 0 => {
                            tf("metrics.indexing", &[("done", &done.to_string()), ("total", &total.to_string())])
                        }
                        Some(_) => t("metrics.loading").to_string(),
                        None => tf("metrics.updated", &[("n", &files.to_string())]),
                    };
                    ui.label(RichText::new(status).size(ui_kit::TEXT_SMALL).color(muted));
                    if progress.is_some() {
                        ui.add(egui::Spinner::new().size(12.0).color(muted));
                    }
                },
            )
            .close;

        egui::CentralPanel::default().frame(egui::Frame::new().fill(self.theme.bg).inner_margin(Margin::same(16))).show(
            ui,
            |ui| {
                egui::ScrollArea::vertical().id_salt("metrics-body").auto_shrink([false, false]).show(ui, |ui| {
                    if panel.indexer.roots.is_empty() || (done_once && report.days.is_empty() && report.per_root.is_empty()) {
                        ui.add_space(30.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new(t("metrics.empty")).size(ui_kit::TEXT_BODY).color(muted));
                        });
                        return;
                    }
                    self.metrics_cards(ui, &report);
                    ui.add_space(ui_kit::SPACE_L);
                    // Gráfico: barras por día o las primeras filas de la dimensión.
                    ui.horizontal(|ui| {
                        let title = if panel.dim == Dim::Day {
                            t("metrics.chart_days").to_string()
                        } else {
                            tf("metrics.chart_by", &[("dim", &Self::dim_name(panel.dim).to_lowercase())])
                        };
                        ui.label(kit.lead(title));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .selectable_label(!panel.by_cost, RichText::new(t("metrics.tokens")).size(ui_kit::TEXT_SMALL))
                                .clicked()
                            {
                                panel.by_cost = false;
                            }
                            if ui
                                .selectable_label(panel.by_cost, RichText::new(t("metrics.cost")).size(ui_kit::TEXT_SMALL))
                                .clicked()
                            {
                                panel.by_cost = true;
                            }
                        });
                    });
                    ui.add_space(6.0);
                    if panel.dim == Dim::Day {
                        self.day_chart(ui, &report, panel.by_cost);
                    } else {
                        self.bar_list(ui, &report, panel.dim, panel.by_cost);
                    }
                    ui.add_space(16.0);
                    self.metrics_table(ui, &report, panel.dim);
                    ui.add_space(10.0);
                    let note = tf("metrics.prices", &[("date", metrics::PRICES_DATE)]);
                    ui.label(RichText::new(note).size(ui_kit::TEXT_TINY).color(muted));
                    if !report.unpriced.is_empty() {
                        let models = report.unpriced.join(", ");
                        ui.label(
                            RichText::new(tf("metrics.unpriced", &[("models", &models)]))
                                .size(ui_kit::TEXT_TINY)
                                .color(self.ui.working),
                        );
                    }
                });
            },
        );

        if !close {
            self.metrics = Some(panel);
        } else {
            self.close_metrics();
        }
        if week {
            self.share_week();
        }
    }

    fn metrics_cards(&self, ui: &mut egui::Ui, r: &Report) {
        let c = &self.ui;
        let kit = self.kit();
        let card = |ui: &mut egui::Ui, title: &str, w: &Window, sub: String| {
            let n = tokens(w.tokens.total());
            let tok = tf("metrics.tok", &[("n", &n)]);
            kit.stat_card(ui, 200.0, None, title, &money(w.cost), &format!("{tok}\n{sub}"));
        };
        let now = metrics::now();
        let ends = |w: &Window| match w.ends {
            Some(e) => tf("metrics.block_ends", &[("t", &duration(e - now))]),
            None => t("metrics.block_idle").to_string(),
        };
        let total = Window { tokens: r.total, cost: r.cost, ends: None };
        ui.horizontal_wrapped(|ui| {
            card(ui, t("metrics.block"), &r.block, ends(&r.block));
            card(ui, t("metrics.week"), &r.week, tf("metrics.messages", &[("n", &r.week.tokens.messages.to_string())]));
            card(ui, t("metrics.range_total"), &total, tf("metrics.messages", &[("n", &r.total.messages.to_string())]));
        });
        // Con varias cuentas, cada una tiene sus propios límites.
        if r.per_root.len() > 1 {
            ui.add_space(ui_kit::SPACE_M);
            egui::Grid::new("metrics-roots").num_columns(5).spacing([18.0, 4.0]).show(ui, |ui| {
                for h in ["metrics.dim.profile", "metrics.block", "", "metrics.week", ""] {
                    ui.label(RichText::new(if h.is_empty() { "" } else { t(h) }).size(ui_kit::TEXT_TINY).color(c.muted));
                }
                ui.end_row();
                for (root, block, week) in &r.per_root {
                    ui.label(RichText::new(metrics::root_label(&self.cfg, root)).size(ui_kit::TEXT_SMALL).color(c.text));
                    ui.label(RichText::new(money(block.cost)).size(ui_kit::TEXT_SMALL).color(c.text));
                    ui.label(RichText::new(ends(block)).size(ui_kit::TEXT_TINY).color(c.muted));
                    ui.label(RichText::new(money(week.cost)).size(ui_kit::TEXT_SMALL).color(c.text));
                    ui.label(RichText::new(tokens(week.tokens.total())).size(ui_kit::TEXT_TINY).color(c.muted));
                    ui.end_row();
                }
            });
        }
    }

    /// Barras verticales por día, dibujadas con el painter.
    fn day_chart(&self, ui: &mut egui::Ui, r: &Report, by_cost: bool) {
        let c = &self.ui;
        let value = |t: &Tokens, cost: f64| if by_cost { cost } else { t.total() as f64 };
        let max = r.days.iter().map(|(_, t, cost)| value(t, *cost)).fold(0.0, f64::max);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 190.0), Sense::hover());
        let p = ui.painter_at(rect);
        let plot = Rect::from_min_max(rect.min + vec2(52.0, 8.0), rect.max - vec2(4.0, 22.0));
        let fmt = |v: f64| if by_cost { money(v) } else { tokens(v as u64) };
        // Guías horizontales en valores redondos ($0.05, $0.10…), y el tope del eje en la última.
        let step = nice_step(max / 3.0);
        let lines = (max / step).ceil().max(1.0) as usize;
        let top = step * lines as f64;
        for i in 0..=lines {
            let y = plot.bottom() - plot.height() * i as f32 / lines as f32;
            p.hline(plot.x_range(), y, Stroke::new(1.0, c.muted.gamma_multiply(0.15)));
            p.text(
                egui::pos2(plot.left() - 6.0, y),
                Align2::RIGHT_CENTER,
                fmt(step * i as f64),
                FontId::proportional(ui_kit::TEXT_TINY),
                c.muted,
            );
        }
        let n = r.days.len().max(1);
        let slot = plot.width() / n as f32;
        let bar_w = (slot * 0.7).clamp(1.0, 28.0);
        let hover = resp.hover_pos();
        let mut tip = None;
        let label_every = (n as f32 / (plot.width() / 56.0)).ceil().max(1.0) as usize;
        for (i, (day, t, cost)) in r.days.iter().enumerate() {
            let v = value(t, *cost);
            let x = plot.left() + slot * (i as f32 + 0.5);
            let h = if top > 0.0 { (v / top) as f32 * plot.height() } else { 0.0 };
            let bar = Rect::from_min_max(
                egui::pos2(x - bar_w / 2.0, plot.bottom() - h.max(if v > 0.0 { 1.5 } else { 0.0 })),
                egui::pos2(x + bar_w / 2.0, plot.bottom()),
            );
            let column = Rect::from_min_max(egui::pos2(x - slot / 2.0, plot.top()), egui::pos2(x + slot / 2.0, plot.bottom()));
            let hovered = hover.is_some_and(|h| column.contains(h));
            if hovered {
                p.rect_filled(column, 2.0, c.surface.gamma_multiply(0.6));
                tip = Some((*day, *t, *cost));
            }
            p.rect_filled(bar, CornerRadius::same(2), if hovered { lift(c.accent, 0.15) } else { c.accent });
            // El último día siempre lleva fecha; la anterior regular se salta si quedaría pegada.
            if i + 1 == n || (i % label_every == 0 && n - 1 - i >= label_every) {
                let (_, m, d) = metrics::civil_from_days(*day);
                p.text(
                    egui::pos2(x, plot.bottom() + 4.0),
                    Align2::CENTER_TOP,
                    format!("{d}/{m}"),
                    FontId::proportional(ui_kit::TEXT_MICRO),
                    c.muted,
                );
            }
        }
        if let Some((day, t, cost)) = tip {
            resp.on_hover_ui_at_pointer(|ui| {
                ui.label(ui_kit::bold(metrics::day_label(day), ui_kit::TEXT_LEAD));
                ui.label(format!("{} · {}", money(cost), tf("metrics.tok", &[("n", &tokens(t.total()))])));
                ui.label(tf("metrics.messages", &[("n", &t.messages.to_string())]));
            });
        }
    }

    /// Barras horizontales con las primeras filas de la dimensión.
    fn bar_list(&self, ui: &mut egui::Ui, r: &Report, dim: Dim, by_cost: bool) {
        let c = &self.ui;
        let value = |l: &metrics::Line| if by_cost { l.cost } else { l.tokens.total() as f64 };
        let mut lines: Vec<&metrics::Line> = r.lines.iter().collect();
        lines.sort_by(|a, b| value(b).total_cmp(&value(a)));
        lines.truncate(10);
        let max = lines.first().map(|l| value(l)).unwrap_or(0.0);
        for l in lines {
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
            let p = ui.painter_at(rect);
            let label_w = 180.0_f32.min(rect.width() * 0.35);
            let name = self.metrics_label(dim, &l.key);
            p.text(
                rect.left_center(),
                Align2::LEFT_CENTER,
                truncate(&name, 28),
                FontId::proportional(ui_kit::TEXT_SMALL),
                c.text,
            );
            let track = Rect::from_min_max(rect.min + vec2(label_w, 4.0), rect.max - vec2(90.0, 4.0));
            p.rect_filled(track, CornerRadius::same(3), c.surface.gamma_multiply(0.7));
            let w = if max > 0.0 { (value(l) / max) as f32 * track.width() } else { 0.0 };
            p.rect_filled(Rect::from_min_size(track.min, vec2(w.max(1.0), track.height())), CornerRadius::same(3), c.accent);
            let v = if by_cost { money(l.cost) } else { tokens(l.tokens.total()) };
            p.text(rect.right_center(), Align2::RIGHT_CENTER, v, FontId::proportional(ui_kit::TEXT_SMALL), c.text);
            if dim == Dim::Project || dim == Dim::Profile {
                resp.on_hover_text(&l.key);
            }
        }
    }

    fn metrics_table(&self, ui: &mut egui::Ui, r: &Report, dim: Dim) {
        let c = &self.ui;
        // Celdas de ancho fijo con el texto a la derecha (con un layout a la derecha la última
        // columna se come el resto del ancho).
        let cell = |ui: &mut egui::Ui, s: &str, font: FontId, color: Color32| {
            let (rect, _) = ui.allocate_exact_size(vec2(84.0, 16.0), Sense::hover());
            ui.painter().text(rect.right_center(), Align2::RIGHT_CENTER, s, font, color);
        };
        let head = |ui: &mut egui::Ui, s: &str| cell(ui, s, FontId::proportional(ui_kit::TEXT_TINY), c.muted);
        let num = |ui: &mut egui::Ui, s: String| cell(ui, &s, FontId::monospace(ui_kit::TEXT_SMALL), c.text);
        egui::Grid::new(("metrics-table", dim as u8)).num_columns(9).striped(true).spacing([16.0, 5.0]).show(ui, |ui| {
            ui.label(RichText::new(Self::dim_name(dim)).size(ui_kit::TEXT_TINY).color(c.muted));
            for k in [
                "metrics.col.messages",
                "metrics.col.input",
                "metrics.col.output",
                "metrics.col.cache_write",
                "metrics.col.cache_read",
                "metrics.col.total",
                "metrics.col.cost",
                "metrics.col.share",
            ] {
                head(ui, t(k));
            }
            ui.end_row();
            for l in r.lines.iter().take(200) {
                let name = self.metrics_label(dim, &l.key);
                let resp = ui.label(RichText::new(truncate(&name, 40)).size(ui_kit::TEXT_SMALL).color(c.text));
                if dim == Dim::Project || dim == Dim::Profile {
                    resp.on_hover_text(&l.key);
                }
                let tk = &l.tokens;
                num(ui, tk.messages.to_string());
                num(ui, tokens(tk.input));
                num(ui, tokens(tk.output));
                num(ui, tokens(tk.cache_write + tk.cache_write_1h));
                num(ui, tokens(tk.cache_read));
                num(ui, tokens(tk.total()));
                num(ui, money(l.cost));
                let share = if r.cost > 0.0 { l.cost / r.cost * 100.0 } else { 0.0 };
                num(ui, format!("{share:.0}%"));
                ui.end_row();
            }
        });
    }
}

fn money(v: f64) -> String {
    if v >= 1000.0 {
        format!("${:.0}", v)
    } else if v >= 10.0 {
        format!("${v:.1}")
    } else {
        format!("${v:.2}")
    }
}

fn tokens(n: u64) -> String {
    if n >= 1_000_000_000 { format!("{:.2}B", n as f64 / 1e9) } else { fmt_tokens(n) }
}

fn duration(secs: i64) -> String {
    let m = (secs.max(0) + 59) / 60;
    if m >= 60 { format!("{} h {:02} min", m / 60, m % 60) } else { format!("{m} min") }
}

/// Un paso redondo (1, 2 o 5 × 10ⁿ) cercano a `raw`, para que las guías del gráfico caigan en
/// valores legibles en vez de tercios del máximo ($0.03, $0.06…).
fn nice_step(raw: f64) -> f64 {
    if !raw.is_finite() || raw <= 0.0 {
        return 1.0;
    }
    let mag = 10f64.powf(raw.log10().floor());
    let norm = raw / mag;
    [1.0, 2.0, 5.0, 10.0].into_iter().find(|&f| norm <= f + 1e-9).unwrap_or(10.0) * mag
}

#[cfg(test)]
mod nice_step_tests {
    use super::nice_step;

    #[test]
    fn las_guias_caen_en_valores_redondos() {
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(close(nice_step(0.08 / 3.0), 0.05));
        assert!(close(nice_step(80_400.0 / 3.0), 50_000.0));
        assert!(close(nice_step(1.0), 1.0));
        assert!(close(nice_step(1.5), 2.0));
        assert!(close(nice_step(0.0), 1.0));
        assert!(close(nice_step(f64::NAN), 1.0));
    }
}
