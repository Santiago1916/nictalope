//! La línea de git y red de cada tarjeta del sidebar: rama (⎇, con ⧉ si es un worktree), PR con su
//! CI, puertos que escuchan (clic abre `http://localhost:PUERTO`) y costo: el de la rama o, con un
//! PR abierto, el del PR (Σ, todas sus ramas y worktrees).
//! Los datos los junta `crate::git_info` en hilos aparte; acá solo se dibujan.

use super::*;
use crate::git_info::{Checks, GitConfig, PaneGit, Req, Watcher};

/// El hilo que mira git, gh y los puertos, y el indexador de métricas (para el costo por rama).
#[derive(Default)]
pub(super) struct GitSide {
    watcher: Option<Watcher>,
    indexer: Option<Arc<crate::metrics::Indexer>>,
    last_roots_at: Option<Instant>,
    last_reqs: Vec<Req>,
}

impl GitSide {
    pub(super) fn watcher_ports(&self, id: PaneId) -> Option<Vec<u16>> {
        self.watcher.as_ref()?.get(id).map(|g| g.ports.clone())
    }

    pub(super) fn branch(&self, id: PaneId) -> Option<String> {
        self.watcher.as_ref()?.get(id).and_then(|g| g.repo.as_ref()?.branch.clone())
    }

    /// Look again now instead of at the next interval (after a commit, push or new PR).
    pub(super) fn kick(&self) {
        if let Some(w) = &self.watcher {
            w.kick();
        }
    }
}

impl App {
    fn git_cfg(&self) -> &GitConfig {
        &self.cfg.sidebar.git
    }

    /// Le pasa al hilo los paneles abiertos (carpeta y procesos descendientes del shell). Evita
    /// canonicalizar rutas de métricas y tomar el candado si no cambió nada desde el último cuadro.
    pub(super) fn git_sync(&mut self) {
        let mut cfg = self.cfg.sidebar.git.clone();
        // The red-CI trigger needs the PRs even when the sidebar doesn't show them.
        if self.cfg.triggers.enabled && self.cfg.triggers.ci_failed {
            cfg.pr = true;
        }
        if !cfg.any() {
            self.git = GitSide::default();
            return;
        }
        if cfg.cost {
            let due = self.git.indexer.is_none() || self.git.last_roots_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(5));
            if due {
                self.git.last_roots_at = Some(Instant::now());
                let roots = crate::metrics::roots(&self.cfg);
                if self.git.indexer.as_ref().is_none_or(|i| i.roots != roots) {
                    self.git.indexer = Some(crate::metrics::shared_indexer(&self.cfg, &self.wake));
                    self.git.last_reqs.clear();
                }
            }
        } else if self.git.indexer.take().is_some() {
            self.git.last_reqs.clear();
        }
        let mut reqs = Vec::new();
        for tab in &self.tabs {
            for id in leaves(&tab.root) {
                let proc = self.procs.get(&id);
                // `pids[0]` es el propio shell del panel (nunca abre puertos TCP); solo importan sus hijos.
                reqs.push(Req {
                    pane: id,
                    cwd: proc.and_then(|p| p.cwd.clone()),
                    pids: proc.map(|p| p.pids.iter().skip(1).copied().collect()).unwrap_or_default(),
                });
            }
        }
        let watcher = self.git.watcher.get_or_insert_with(|| {
            self.git.last_reqs.clear();
            Watcher::spawn(self.wake.clone())
        });
        if reqs != self.git.last_reqs {
            self.git.last_reqs = reqs.clone();
            let shared = self.git.indexer.as_ref().map(|i| i.shared.clone());
            watcher.request(reqs, &cfg, &self.cfg.metrics.prices, shared);
        }
    }

    /// Lo que hay que mostrar de un panel, filtrado por lo que está prendido en la config. Shared
    /// with the watcher (no copy) unless the config hides something it still carries.
    pub(super) fn git_of(&self, id: PaneId) -> Option<Arc<PaneGit>> {
        let cfg = self.git_cfg();
        let shared = self.git.watcher.as_ref()?.get(id)?;
        let g = match visible_git(&shared, cfg) {
            Some(filtered) => Arc::new(filtered),
            None => shared,
        };
        (!g.is_empty()).then_some(g)
    }

    /// What the watcher has for a pane, not filtered by `[sidebar.git]` (for logic, not display).
    pub(super) fn git_raw(&self, id: PaneId) -> Option<Arc<PaneGit>> {
        self.git.watcher.as_ref()?.get(id)
    }

    /// Dibuja la línea de chips al pie de la tarjeta (`y` relativo a la tarjeta). Los clics de PR
    /// abren el navegador; un puerto CDP (o `⌥ + clic` sobre cualquier `:PUERTO`) se abre en el visor
    /// dividido de nictalope.
    pub(super) fn git_chips(&self, ui: &egui::Ui, rect: Rect, y: f32, id: PaneId, g: &PaneGit) -> Option<(PaneId, u16, bool)> {
        let mut open_in_panel: Option<(PaneId, u16, bool)> = None;
        let font = FontId::proportional(ui_kit::TEXT_TINY);
        let left = rect.left() + 24.0;
        let right = rect.right() - 8.0;
        let top = rect.top() + y;
        let width = |text: &str| ui.painter().layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x;

        // Lo de la derecha primero (costo), para saber cuánto queda para la rama. Con un PR abierto
        // se muestra el del PR (Σ: todas sus ramas y worktrees) y el de la rama queda en el tooltip.
        let mut right_x = right;
        let shown = match (&g.pr_cost, &g.pr) {
            (Some(s), Some(pr)) => {
                let here = g.cost.map(|(c, _)| c).unwrap_or(0.0);
                let hover = tf(
                    "git.pr_cost",
                    &[
                        ("n", &pr.number.to_string()),
                        ("cost", &format!("${:.2}", s.cost)),
                        ("tokens", &fmt_tokens(s.tokens.total())),
                        ("branches", &s.branches.join(", ")),
                        ("folders", &s.folders.to_string()),
                        ("here", &format!("${here:.2}")),
                    ],
                );
                Some((format!("Σ {}", crate::share::fmt_cost(s.cost)), hover))
            }
            _ => g.cost.map(|(cost, tokens)| {
                let hover = tf("git.cost", &[("cost", &format!("${cost:.2}")), ("tokens", &fmt_tokens(tokens))]);
                (crate::share::fmt_cost(cost), hover)
            }),
        };
        if let Some((text, hover)) = shown {
            let w = width(&text);
            let r = Rect::from_min_size(egui::pos2(right_x - w, top), vec2(w, 13.0));
            ui.painter().text(r.left_top(), Align2::LEFT_TOP, &text, font.clone(), self.ui.muted);
            let resp = ui.interact(r, Id::unique(("git-cost", id)), Sense::hover());
            resp.on_hover_text(hover);
            right_x -= w + 8.0;
        }

        struct Chip {
            text: String,
            color: Color32,
            hover: String,
            url: Option<String>,
            port: Option<(u16, bool)>,
        }
        let mut chips: Vec<Chip> = Vec::new();
        if let Some(pr) = &g.pr {
            let (mark, color) = match pr.checks {
                Checks::Pass => (" ✓", self.ui.done),
                Checks::Fail => (" ✗", self.kit().danger),
                Checks::Pending => (" ●", self.ui.working),
                Checks::None => ("", self.ui.accent),
            };
            let ci = match pr.checks {
                Checks::Pass => tf("git.ci_pass", &[("ok", &pr.passed.to_string()), ("all", &pr.total.to_string())]),
                Checks::Fail => tf("git.ci_fail", &[("ok", &pr.passed.to_string()), ("all", &pr.total.to_string())]),
                Checks::Pending => tf("git.ci_pending", &[("ok", &pr.passed.to_string()), ("all", &pr.total.to_string())]),
                Checks::None => t("git.ci_none").to_string(),
            };
            let draft = if pr.draft { format!(" · {}", t("git.draft")) } else { String::new() };
            let hover = tf("git.pr", &[("n", &pr.number.to_string()), ("title", &pr.title), ("ci", &format!("{ci}{draft}"))]);
            let url = (!pr.url.is_empty()).then(|| pr.url.clone());
            chips.push(Chip { text: format!("#{}{mark}", pr.number), color, hover, url, port: None });
        }
        for port in &g.ports {
            let is_cdp = self.browser.cdp_ports.values().any(|p| p == port);
            let label = if is_cdp { format!("🌐:{port}") } else { format!(":{port}") };
            let tip = if is_cdp {
                t("browser.cdp_chip").to_string()
            } else {
                format!("{}\n{}", tf("git.port", &[("p", &port.to_string())]), t("browser.port_alt"))
            };
            chips.push(Chip {
                text: label,
                color: self.ui.accent,
                hover: tip,
                url: Some(format!("http://localhost:{port}")),
                port: Some((*port, is_cdp)),
            });
        }
        let chips_w: f32 = chips.iter().map(|c| width(&c.text) + 8.0).sum();

        // La rama ocupa lo que sobra (al menos un poco); los chips que no entran se omiten.
        let mut x = left;
        if let Some(repo) = g.repo.as_ref().filter(|_| self.git_cfg().branch) {
            let name = repo.branch.clone().unwrap_or_else(|| repo.head.clone());
            let mark = if repo.worktree { " ⧉" } else { "" };
            let room = (right_x - left - chips_w).max(60.0);
            let mut label = format!("⎇ {name}{mark}");
            let mut n = name.chars().count();
            while width(&label) > room && n > 4 {
                n -= 1;
                label = format!("⎇ {}{mark}", truncate(&name, n));
            }
            let w = width(&label);
            let r = Rect::from_min_size(egui::pos2(x, top), vec2(w, 13.0));
            ui.painter().text(r.left_top(), Align2::LEFT_TOP, &label, font.clone(), self.ui.muted);
            let repo_name = crate::metrics::short_name(&repo.main.to_string_lossy()).to_string();
            let mut hover = match &repo.branch {
                Some(b) => tf("git.branch", &[("b", b), ("repo", &repo_name)]),
                None => tf("git.detached", &[("sha", &repo.head)]),
            };
            if repo.worktree {
                hover = format!("{hover}\n{}", tf("git.worktree", &[("repo", &short_path(&repo.main))]));
            }
            ui.interact(r, Id::unique(("git-branch", id)), Sense::hover()).on_hover_text(hover);
            x += w + 8.0;
        }
        for (i, c) in chips.into_iter().enumerate() {
            let w = width(&c.text);
            if x + w > right_x {
                break;
            }
            let r = Rect::from_min_size(egui::pos2(x, top), vec2(w, 13.0));
            let sense = if c.url.is_some() { Sense::click() } else { Sense::hover() };
            let resp = ui.interact(r, Id::unique(("git-chip", id, i)), sense);
            let color = if resp.hovered() && c.url.is_some() { lift(c.color, 0.15) } else { c.color };
            ui.painter().text(r.left_top(), Align2::LEFT_TOP, &c.text, font.clone(), color);
            if resp.hovered() && c.url.is_some() {
                ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0, color.gamma_multiply(0.6)));
            }
            let resp = if c.url.is_some() { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp };
            if resp.on_hover_text(c.hover).clicked() {
                let alt = ui.input(|inp| inp.modifiers.alt);
                if let Some((port, is_cdp)) = c.port
                    && (is_cdp || alt)
                {
                    open_in_panel = Some((id, port, is_cdp));
                } else if let Some(u) = &c.url {
                    platform::open(u);
                }
            }
            x += w + 8.0;
        }
        open_in_panel
    }
}

/// `g` without what `cfg` hides, or `None` if it already shows nothing hidden (right after a config
/// change the watcher may still carry data from the previous one).
fn visible_git(g: &PaneGit, cfg: &GitConfig) -> Option<PaneGit> {
    let hide_repo = !cfg.branch && !cfg.pr && !cfg.cost && g.repo.is_some();
    let hide_pr = !cfg.pr && (g.pr.is_some() || g.pr_cost.is_some());
    let hide_ports = !cfg.ports && !g.ports.is_empty();
    let hide_cost = !cfg.cost && (g.cost.is_some() || g.pr_cost.is_some());
    if !(hide_repo || hide_pr || hide_ports || hide_cost) {
        return None;
    }
    let mut g = g.clone();
    if hide_repo {
        g.repo = None;
    }
    if !cfg.pr {
        g.pr = None;
        g.pr_cost = None;
    }
    if !cfg.ports {
        g.ports.clear();
    }
    if !cfg.cost {
        g.cost = None;
        g.pr_cost = None;
    }
    Some(g)
}
