//! Verificar al terminar el turno en la interfaz: al llegar un `Stop` se arranca (en un hilo, ver
//! verify.rs) la verificación que declara el repo, si confiaste en su `.nictalope.toml`; la tarjeta
//! del agente dice «verificando…» y después un ✓ discreto, o «✗ verificación» y una tarjeta en el
//! sidebar con el final de la salida y el botón que se la manda al agente como prompt.

use super::*;
use crate::notice::Kind as Notice;
use crate::project::Trust;
use crate::verify::{self, Declared, Gate, Outcome, Report};
use std::collections::HashSet;
use std::path::Path;

/// Líneas del final que se ven en la tarjeta sin abrir la salida.
const PREVIEW_LINES: usize = 3;

#[derive(Default)]
pub(super) struct VerifyWatch {
    runs: verify::Runs,
    /// Lo último de cada repo (por su raíz).
    repos: HashMap<PathBuf, RepoRun>,
    /// Repos que declaran una verificación en la que todavía no confiaste.
    asks: Vec<Ask>,
    /// (archivo, hash) cuyo aviso de confianza cerraste en esta ejecución.
    dismissed: HashSet<(PathBuf, String)>,
    /// Errores de `[verify]` ya avisados, para no repetir el aviso en cada turno.
    warned: HashSet<String>,
    /// Repo cuya salida está abierta en la tarjeta.
    open: Option<PathBuf>,
    dev_stop: bool,
    dev_trust: bool,
    dev_send: bool,
}

struct RepoRun {
    /// El agente cuyo `Stop` disparó la corrida (a él va la salida).
    pane: PaneId,
    command: String,
    timeout_secs: u64,
    state: State,
}

enum State {
    Running,
    Passed,
    Failed(Report),
    /// Ya la mandaste o la cerraste.
    Closed,
}

struct Ask {
    d: Declared,
    trust: Trust,
    pane: PaneId,
}

fn repo_name(root: &Path) -> String {
    root.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| short_path(root))
}

impl App {
    /// Un agente terminó su turno en `cwd`: si el repo declara una verificación confiada, se corre.
    pub(super) fn verify_on_stop(&mut self, pane: PaneId, cwd: Option<PathBuf>) {
        if !self.cfg.verify.enabled {
            return;
        }
        let Some(cwd) = cwd.or_else(|| self.procs.get(&pane).and_then(|x| x.cwd.clone())) else { return };
        let d = match verify::declared(&cwd) {
            Ok(Some(d)) => d,
            Ok(None) => return,
            Err(e) => {
                if self.verify.warned.insert(e.clone()) {
                    self.toast(e);
                }
                return;
            }
        };
        match verify::gate(&d, true) {
            Gate::Off => {}
            Gate::Run => self.verify_start(pane, &d),
            Gate::Ask(trust) => {
                if self.verify.dismissed.contains(&(d.file.clone(), d.hash.clone())) {
                    return;
                }
                self.verify.asks.retain(|a| a.d.file != d.file);
                self.verify.asks.push(Ask { d, trust, pane });
            }
        }
    }

    /// Arranca (o rearranca: la anterior del mismo repo se cancela) la verificación de `d`.
    fn verify_start(&mut self, pane: PaneId, d: &Declared) {
        let ctx = self.ctx.clone();
        self.verify.runs.start(d.root.clone(), pane, &d.spec, move || ctx.request_repaint());
        let run =
            RepoRun { pane, command: d.spec.command.clone(), timeout_secs: d.spec.timeout.as_secs(), state: State::Running };
        self.verify.repos.insert(d.root.clone(), run);
        if self.verify.open.as_ref() == Some(&d.root) {
            self.verify.open = None;
        }
    }

    /// Cada frame: recoge las corridas que terminaron.
    pub(super) fn verify_tick(&mut self, window_focused: bool) {
        for (root, pane, report) in self.verify.runs.finished() {
            let Some(run) = self.verify.repos.get_mut(&root) else { continue };
            run.pane = pane;
            run.state = match report.outcome {
                Outcome::Passed => State::Passed,
                Outcome::Canceled => State::Closed,
                _ => State::Failed(report),
            };
            if matches!(run.state, State::Failed(_)) && !window_focused {
                platform::notify(Notice::Error, Some(pane), "nictalope", &tf("verify.notify", &[("repo", &repo_name(&root))]));
            }
        }
        // Si el agente se cerró, su corrida se mata y su aviso ya no tiene a quién mandarse.
        let panes = &self.panes;
        self.verify.runs.retain_panes(|p| panes.contains_key(&p));
        self.verify.repos.retain(|_, r| panes.contains_key(&r.pane));
        self.verify.asks.retain(|a| panes.contains_key(&a.pane));
    }

    /// Lo que dice la tarjeta del agente: «verificando…», «✓ verificado» o «✗ verificación».
    pub(super) fn verify_badge(&self, id: PaneId) -> Option<&'static str> {
        let mut mine = self.verify.repos.iter().filter(|(_, r)| r.pane == id).map(|(root, r)| (root, &r.state));
        mine.find_map(|(root, s)| match s {
            State::Running if self.verify.runs.running(root) => Some(t("verify.running")),
            State::Passed => Some(t("verify.passed")),
            State::Failed(_) => Some(t("verify.failed_badge")),
            _ => None,
        })
    }

    /// El texto que se le manda al agente: qué falló y el final de la salida (con secretos tapados).
    fn verify_prompt(run: &RepoRun, r: &Report) -> String {
        let n = r.tail.len().to_string();
        let intro = match &r.outcome {
            Outcome::TimedOut => {
                tf("verify.prompt_timeout", &[("cmd", &run.command), ("secs", &run.timeout_secs.to_string()), ("n", &n)])
            }
            Outcome::Error(e) => tf("verify.prompt_error", &[("cmd", &run.command), ("e", e)]),
            _ => tf("verify.prompt_failed", &[("cmd", &run.command), ("n", &n)]),
        };
        verify::prompt(&intro, &r.tail)
    }

    /// Manda al agente el final de la salida de la verificación que falló en `root`.
    fn send_verify(&mut self, root: &Path) {
        // Solo si el panel sigue teniendo un agente: un shell ejecutaría cada línea pegada.
        if let Some(pane) = self.verify.repos.get(root).map(|r| r.pane)
            && self.panes.contains_key(&pane)
            && !verify::can_paste(self.procs.get(&pane).and_then(|x| x.agent).is_some())
        {
            self.toast(tf("verify.no_agent", &[("agent", &self.display_name(pane))]));
            return;
        }
        let Some(run) = self.verify.repos.get(root) else { return };
        let State::Failed(report) = &run.state else { return };
        let (pane, text) = (run.pane, Self::verify_prompt(run, report));
        if !self.panes.contains_key(&pane) {
            return;
        }
        let name = self.display_name(pane);
        // Si en el medio le escribiste otra cosa y está trabajando, va a su cola.
        if self.budget_gate_send(pane, &text) {
            // Sin presupuesto: va a su cola (ver budget_view.rs).
        } else if self.is_busy(pane) {
            self.enqueue(pane, text);
        } else if let Some(p) = self.panes.get_mut(&pane) {
            p.paste(&text);
            self.orch.outbox.enter_at(pane, Instant::now() + crate::orchestrate::ENTER_DELAY);
            self.toast(tf("verify.sent", &[("agent", &name)]));
        }
        if let Some(run) = self.verify.repos.get_mut(root) {
            run.state = State::Closed;
        }
    }

    /// Al cerrar nictalope: se matan las verificaciones que sigan corriendo.
    pub(super) fn verify_shutdown(&mut self) {
        self.verify.runs.shutdown();
    }

    fn accept_verify(&mut self, i: usize) {
        if i >= self.verify.asks.len() {
            return;
        }
        let a = self.verify.asks.remove(i);
        verify::set_trusted(&a.d);
        self.verify_start(a.pane, &a.d);
    }

    /// Tarjetas del sidebar: los repos con una verificación sin confiar y las que fallaron.
    pub(super) fn verify_card(&mut self, ui: &mut egui::Ui) {
        enum Act {
            Trust(usize),
            Dismiss(usize),
            Send(PathBuf),
            Close(PathBuf),
            Toggle(PathBuf),
        }
        let mut act = None;
        let radius = CornerRadius::same(self.cfg.ui.corner_radius + 2);
        // El rojo del tema, legible también en los temas claros.
        let fail_red = self.kit().danger;
        for (i, a) in self.verify.asks.iter().enumerate() {
            let changed = a.trust == Trust::Changed;
            let stroke = if changed { fail_red.gamma_multiply(0.6) } else { self.ui.accent.gamma_multiply(0.4) };
            egui::Frame::new()
                .fill(self.ui.surface)
                .stroke(Stroke::new(1.0, stroke))
                .corner_radius(radius)
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let title = tf("verify.ask_title", &[("name", &repo_name(&a.d.root))]);
                        ui.label(RichText::new(format!("◇  {title}")).size(ui_kit::TEXT_SMALL).strong().color(self.ui.text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("✕").size(ui_kit::TEXT_SMALL).color(self.ui.muted))
                                        .frame(false),
                                )
                                .accessible_name(t("a11y.close"))
                                .clicked()
                            {
                                act = Some(Act::Dismiss(i));
                            }
                        });
                    });
                    ui.label(RichText::new(t("verify.ask_body")).size(ui_kit::TEXT_TINY).color(self.ui.muted));
                    ui.label(
                        RichText::new(format!("$ {}", verify::visible(&a.d.spec.command)))
                            .monospace()
                            .size(ui_kit::TEXT_SMALL)
                            .color(self.theme.fg),
                    );
                    if changed {
                        ui.label(RichText::new(t("verify.changed")).size(ui_kit::TEXT_TINY).color(fail_red));
                    }
                    ui.add_space(4.0);
                    let btn = egui::Button::new(
                        RichText::new(t("verify.trust_ok")).size(ui_kit::TEXT_BODY).color(crate::ui_kit::ink_on(self.ui.accent)),
                    )
                    .fill(self.ui.accent)
                    .min_size(vec2(ui.available_width(), 22.0));
                    if ui.add(btn).clicked() {
                        act = Some(Act::Trust(i));
                    }
                });
            ui.add_space(6.0);
        }
        let mask = self.cfg.secrets.mask;
        let mut failed: Vec<(&PathBuf, &RepoRun, &Report)> = self
            .verify
            .repos
            .iter()
            .filter_map(|(root, r)| match &r.state {
                State::Failed(rep) => Some((root, r, rep)),
                _ => None,
            })
            .collect();
        failed.sort_by(|a, b| a.0.cmp(b.0));
        for (root, run, rep) in failed {
            let open = self.verify.open.as_ref() == Some(root);
            let shown = |l: &str| if mask { crate::secrets_guard::redact(l) } else { l.to_string() };
            egui::Frame::new()
                .fill(self.ui.surface)
                .stroke(Stroke::new(1.0, fail_red.gamma_multiply(0.6)))
                .corner_radius(radius)
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let title = match rep.outcome {
                            Outcome::TimedOut => tf("verify.timeout_title", &[("secs", &run.timeout_secs.to_string())]),
                            _ => t("verify.failed_title").to_string(),
                        };
                        ui.label(RichText::new(format!("✗  {title}")).size(ui_kit::TEXT_SMALL).strong().color(fail_red));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("✕").size(ui_kit::TEXT_SMALL).color(self.ui.muted))
                                        .frame(false),
                                )
                                .accessible_name(t("a11y.close"))
                                .clicked()
                            {
                                act = Some(Act::Close(root.clone()));
                            }
                        });
                    });
                    let who = self.panes.get(&run.pane).map(|_| self.display_name(run.pane)).unwrap_or_default();
                    ui.label(
                        RichText::new(format!("{} · {}", repo_name(root), truncate(&who, 30)))
                            .size(ui_kit::TEXT_TINY)
                            .color(self.ui.muted),
                    );
                    let code = match &rep.outcome {
                        Outcome::Failed(Some(c)) => tf("verify.exit", &[("code", &c.to_string())]),
                        Outcome::Failed(None) => t("verify.signal").to_string(),
                        _ => String::new(),
                    };
                    let mut meta = format!("$ {}", truncate(&verify::visible(&run.command), 40));
                    if !code.is_empty() {
                        meta = format!("{meta} · {code}");
                    }
                    meta = format!("{meta} · {} s", rep.took.as_secs());
                    ui.label(RichText::new(meta).monospace().size(ui_kit::TEXT_TINY).color(self.ui.muted));
                    ui.add_space(2.0);
                    let lines: Vec<String> = match &rep.outcome {
                        Outcome::Error(e) => vec![e.clone()],
                        _ if open => rep.tail.iter().map(|l| shown(l)).collect(),
                        _ => rep.tail.iter().rev().take(PREVIEW_LINES).rev().map(|l| shown(l)).collect(),
                    };
                    egui::Frame::new()
                        .fill(self.theme.bg)
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::same(6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let body = |ui: &mut egui::Ui| {
                                for l in &lines {
                                    let l = if open { l.clone() } else { truncate(l, 60) };
                                    ui.label(RichText::new(l).monospace().size(ui_kit::TEXT_TINY).color(self.theme.fg));
                                }
                            };
                            if open {
                                egui::ScrollArea::vertical().max_height(200.0).stick_to_bottom(true).show(ui, body);
                            } else {
                                body(ui);
                            }
                        });
                    ui.horizontal(|ui| {
                        if rep.total_lines > rep.tail.len() || rep.tail.len() > PREVIEW_LINES {
                            let label = if open {
                                t("verify.hide").to_string()
                            } else {
                                tf("verify.show", &[("n", &rep.tail.len().to_string()), ("total", &rep.total_lines.to_string())])
                            };
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(label).size(ui_kit::TEXT_TINY).color(self.ui.muted))
                                        .frame(false),
                                )
                                .clicked()
                            {
                                act = Some(Act::Toggle(root.clone()));
                            }
                        }
                    });
                    let btn = egui::Button::new(
                        RichText::new(t("verify.send")).size(ui_kit::TEXT_BODY).color(crate::ui_kit::ink_on(self.ui.accent)),
                    )
                    .fill(self.ui.accent)
                    .min_size(vec2(ui.available_width(), 22.0));
                    if ui.add(btn).clicked() {
                        act = Some(Act::Send(root.clone()));
                    }
                });
            ui.add_space(6.0);
        }
        match act {
            Some(Act::Trust(i)) => self.accept_verify(i),
            Some(Act::Dismiss(i)) if i < self.verify.asks.len() => {
                let a = self.verify.asks.remove(i);
                self.verify.dismissed.insert((a.d.file, a.d.hash));
            }
            Some(Act::Send(root)) => self.send_verify(&root),
            Some(Act::Close(root)) => {
                if let Some(r) = self.verify.repos.get_mut(&root) {
                    r.state = State::Closed;
                }
            }
            Some(Act::Toggle(root)) => {
                self.verify.open = if self.verify.open.as_ref() == Some(&root) { None } else { Some(root) };
            }
            _ => {}
        }
    }

    /// Ganchos de demo: NICTALOPE_DEMO_VERIFY_STOP_MS hace como si el agente enfocado terminara su
    /// turno (en la carpeta del panel); NICTALOPE_DEMO_VERIFY_TRUST_MS confía en el primer aviso
    /// (como el botón) y NICTALOPE_DEMO_VERIFY_SEND_MS manda la primera verificación que falló.
    pub(super) fn dev_verify(&mut self, t: Duration) {
        let at = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok()).map(Duration::from_millis);
        if !self.verify.dev_stop
            && let Some(ms) = at("NICTALOPE_DEMO_VERIFY_STOP_MS")
            && t > ms
            && let Some(id) = self.focused_id()
        {
            self.verify.dev_stop = true;
            let cwd = self.focused_cwd();
            self.verify_on_stop(id, cwd);
        }
        if !self.verify.dev_trust
            && let Some(ms) = at("NICTALOPE_DEMO_VERIFY_TRUST_MS")
            && t > ms
            && !self.verify.asks.is_empty()
        {
            self.verify.dev_trust = true;
            self.accept_verify(0);
        }
        if !self.verify.dev_send
            && let Some(ms) = at("NICTALOPE_DEMO_VERIFY_SEND_MS")
            && t > ms
            && let Some(root) =
                self.verify.repos.iter().find(|(_, r)| matches!(r.state, State::Failed(_))).map(|(root, _)| root.clone())
        {
            self.verify.dev_send = true;
            self.send_verify(&root);
        }
    }
}
