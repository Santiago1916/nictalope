//! «Mismo prompt a varios agentes»: el cuadro para lanzar los intentos (cada uno en su worktree y
//! su panel), la tarjeta del sidebar con cuántos terminaron, la comparación de los diffs contra la
//! base y las confirmaciones de «Quedarme con este», «Descartar los demás» y «Limpiar intentos
//! viejos».

use super::*;
use crate::attempts::{self, Attempt, AttemptSet, Found, GitCmd, SavedSet, Totals};
use crate::composer;
use crate::job;
use crate::notice::Kind as Notice;
use crate::project::PaneSpec;
use crate::review::{self, FileDiff, FileStatus, LineKind};
use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use std::path::Path;

const TEXT_ID: &str = "attempts-text";
/// Sin hooks no se sabe cuándo el agente está listo: se espera esto antes de pegar el prompt.
const READY_WAIT: Duration = Duration::from_secs(4);
/// Con hooks, el respiro entre el `SessionStart` y el pegado (que termine de dibujar su entrada).
const AFTER_START: Duration = Duration::from_millis(1500);
/// Cada cuánto se busca el panel restaurado de un intento de la ejecución anterior.
const RELINK_EVERY: Duration = Duration::from_secs(1);
/// Hasta cuándo se busca: los paneles restaurados aparecen en los primeros segundos.
const RELINK_FOR: Duration = Duration::from_secs(30);

/// Estado de los intentos (un solo campo en `App`).
#[derive(Default)]
pub(super) struct Attempts {
    sets: Vec<AttemptSet>,
    dialog: Option<Dialog>,
    compare: Option<Compare>,
    confirm: Option<Pending>,
    next_id: u64,
    dev_step: usize,
    /// Corrimiento del cronograma de la demo (lo que se esperó en un `waitdone`).
    dev_offset: Duration,
    /// Ya se leyeron los grupos guardados.
    loaded: bool,
    /// Lo último que se guardó en disco (para escribir solo cuando cambia).
    saved: Vec<SavedSet>,
    /// (próxima búsqueda, fin) de los paneles restaurados de los intentos.
    relink: Option<(Instant, Instant)>,
    /// The git checks (or worktree creation) behind opening the dialog, launching or a keep/discard
    /// confirmation, running off the UI thread; `tick_attempts` picks up the answer. One at a time.
    check: Option<Job<Check>>,
    /// The worktrees of the open dialog are being created: it cannot be closed until they are.
    launching: bool,
}

/// What a git check off the UI thread found (see `Attempts::check`).
enum Check {
    Open(Result<Prep, &'static str>),
    /// The worktrees for the dialog that is still open (with the slug they got).
    Launch(Result<Vec<(PathBuf, String)>, String>),
    Keep {
        set: u64,
        i: usize,
        dirty: bool,
        commits: usize,
        branch: Option<String>,
        repo_dirty: bool,
    },
    Discard {
        set: u64,
        keep: usize,
        offer_kept: bool,
        dirty: Vec<bool>,
        error: Option<String>,
    },
    /// The attempts of a repo, for the sweep confirmation (`error`: what the last sweep could not
    /// remove).
    Sweep {
        days: u64,
        found: Result<(PathBuf, Vec<Found>), String>,
        error: Option<String>,
    },
    /// A sweep that ran: the (folder, branch) of each attempt that is gone, and git's errors.
    Swept {
        repo: PathBuf,
        days: u64,
        gone: Vec<(Option<PathBuf>, Option<String>)>,
        errors: Vec<String>,
    },
}

/// What the dialog needs from the repo of the focused pane.
struct Prep {
    repo: PathBuf,
    base: String,
    branch: Option<String>,
    dirty: bool,
    installed: Vec<&'static str>,
}

/// The repo of `cwd` with its HEAD, branch and state (several `git` calls: off the UI thread).
fn prep(cwd: Option<PathBuf>) -> Result<Prep, &'static str> {
    let repo = cwd.as_deref().and_then(review::repo_root).ok_or("attempts.no_repo")?;
    if review::git(&repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_err() {
        return Err("attempts.no_commits");
    }
    let installed: Vec<&'static str> = attempts::AGENTS.iter().copied().filter(|a| platform::which(a).is_some()).collect();
    Ok(Prep {
        base: review::head(&repo),
        branch: attempts::current_branch(&repo),
        dirty: attempts::is_dirty(&repo),
        installed: if installed.is_empty() { vec!["claude"] } else { installed },
        repo,
    })
}

/// Picks a free slug and creates its worktrees (`git worktree add` per attempt).
fn create_worktrees(repo: &Path, base: &str, text: &str, count: usize) -> Result<Vec<(PathBuf, String)>, String> {
    let slug = attempts::free_slug(&attempts::slug(text), count, |s, n| {
        attempts::folder(repo, s, n).exists() || attempts::branch_exists(repo, &attempts::branch(s, n))
    });
    attempts::create(repo, base, &slug, count)
}

/// Agente y perfil de un intento.
struct Row {
    command: String,
    profile: Option<String>,
}

/// El cuadro para lanzar los intentos.
struct Dialog {
    repo: PathBuf,
    base: String,
    branch: Option<String>,
    dirty: bool,
    text: String,
    count: usize,
    rows: Vec<Row>,
    installed: Vec<&'static str>,
    pick: usize,
    focus: bool,
    error: Option<String>,
}

/// La comparación abierta.
struct Compare {
    set: u64,
    tab: usize,
    views: Vec<View>,
    scroll_to_top: bool,
}

/// El diff de un intento contra la base.
struct View {
    files: Vec<FileDiff>,
    totals: Totals,
    dirty: bool,
    commits: usize,
    error: Option<String>,
    selected: usize,
}

/// Una confirmación con los comandos exactos a la vista.
enum Pending {
    Keep {
        set: u64,
        i: usize,
        cmds: Vec<GitCmd>,
        warnings: Vec<String>,
        error: Option<String>,
    },
    Discard {
        set: u64,
        items: Vec<DiscardItem>,
        error: Option<String>,
    },
    /// Intentos viejos de un repo (de cualquier grupo, o de ninguno).
    Sweep {
        repo: PathBuf,
        days: u64,
        items: Vec<SweepItem>,
        error: Option<String>,
    },
}

struct SweepItem {
    found: Found,
    label: String,
    /// Por qué no se puede quitar (None: se puede).
    blocked: Option<String>,
    /// Marcado para quitar: de entrada, solo los fusionados.
    on: bool,
}

struct DiscardItem {
    i: usize,
    label: String,
    dirty: bool,
    /// Marcado para quitar.
    on: bool,
    /// `--force`: solo si lo pides (se pierden sus cambios sin commitear).
    force: bool,
    /// Es el elegido (ya fusionado).
    kept: bool,
}

fn mod_key() -> &'static str {
    if IS_MAC { "⌘" } else { "Ctrl" }
}

fn first_line(s: &str) -> &str {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("")
}

/// El nombre corto del agente de un comando (`claude --x` → `claude`).
fn agent_label(command: &str) -> String {
    let first = command.split_whitespace().next().unwrap_or("shell");
    first.rsplit(['/', '\\']).next().unwrap_or(first).to_string()
}

impl App {
    /// Abre el cuadro para el repo del panel enfocado (once its git checks come back).
    pub(super) fn open_attempts(&mut self) {
        if self.attempts.check.is_some() {
            return;
        }
        let cwd = self.focused_cwd();
        self.attempts.check = Some(Job::spawn("nictalope-attempts", &self.ctx, move || Check::Open(prep(cwd))));
    }

    /// The same, waiting for git here (only for the demo hooks, which script the dialog right after).
    fn open_attempts_now(&mut self) {
        let p = prep(self.focused_cwd());
        self.show_attempts_dialog(p);
    }

    fn show_attempts_dialog(&mut self, prep: Result<Prep, &'static str>) {
        let prep = match prep {
            Ok(p) => p,
            Err(key) => {
                self.toast(t(key));
                return;
            }
        };
        // El perfil del panel enfocado es el punto de partida de todos.
        let profile = self.focused_id().and_then(|id| self.panes.get(&id)).and_then(|p| p.profile.clone());
        let rows = (0..attempts::MAX).map(|_| Row { command: prep.installed[0].to_string(), profile: profile.clone() }).collect();
        let text = self.attempts.dialog.take().map(|d| d.text).unwrap_or_default();
        self.hints = None;
        self.term_search.close();
        self.attempts.dialog = Some(Dialog {
            base: prep.base,
            branch: prep.branch,
            dirty: prep.dirty,
            repo: prep.repo,
            text,
            count: attempts::MIN,
            rows,
            installed: prep.installed,
            pick: 0,
            focus: true,
            error: None,
        });
    }

    /// What the git check off the UI thread found: the dialog, the launch or a confirmation.
    fn poll_attempts_check(&mut self) {
        let done = job::take(&mut self.attempts.check);
        if self.attempts.check.is_none() {
            // Finished or lost (the thread died): the dialog can be closed again.
            self.attempts.launching = false;
        }
        let Some(c) = done else { return };
        match c {
            Check::Open(p) => self.show_attempts_dialog(p),
            Check::Launch(made) => {
                let Some(mut d) = self.attempts.dialog.take() else { return };
                match made.and_then(|made| self.finish_launch(&d, made)) {
                    Ok(()) => {}
                    Err(e) => {
                        d.error = Some(tf("attempts.error", &[("e", &e)]));
                        self.attempts.dialog = Some(d);
                    }
                }
            }
            Check::Keep { set, i, dirty, commits, branch, repo_dirty } => {
                self.confirm_keep(set, i, dirty, commits, branch, repo_dirty)
            }
            Check::Discard { set, keep, offer_kept, dirty, error } => self.confirm_discard(set, keep, offer_kept, &dirty, error),
            Check::Sweep { days, found, error } => self.confirm_sweep(days, found, error),
            Check::Swept { repo, days, gone, errors } => self.finish_sweep(repo, days, gone, errors),
        }
    }

    /// Con el cuadro, la comparación o una confirmación abiertos, el teclado no va al terminal.
    pub(super) fn attempts_own_keyboard(&mut self, events: &[egui::Event]) -> bool {
        let a = &mut self.attempts;
        if a.dialog.is_none() && a.compare.is_none() && a.confirm.is_none() {
            return false;
        }
        let esc = events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, .. }));
        if esc && !self.palette.open {
            if a.confirm.is_some() {
                a.confirm = None;
            } else if a.dialog.is_some() {
                if !a.launching {
                    a.dialog = None;
                }
            } else {
                a.compare = None;
            }
        }
        if let Some(d) = a.dialog.as_mut()
            && self.ctx.memory(|m| m.focused().is_none())
        {
            d.focus = true;
        }
        true
    }

    /// Crea los worktrees off the UI thread; the dialog stays open until they are there.
    fn launch_attempts(&mut self, d: &Dialog) {
        if self.attempts.check.is_some() {
            return;
        }
        let (repo, base, text, count) = (d.repo.clone(), d.base.clone(), d.text.clone(), d.count);
        self.attempts.launching = true;
        self.attempts.check = Some(Job::spawn("nictalope-attempts", &self.ctx, move || {
            Check::Launch(create_worktrees(&repo, &base, &text, count))
        }));
    }

    /// Con los worktrees creados, abre una pestaña con un panel por intento y deja el prompt para
    /// cuando cada agente esté listo.
    fn finish_launch(&mut self, d: &Dialog, made: Vec<(PathBuf, String)>) -> Result<(), String> {
        let repo = d.repo.clone();
        let specs: Vec<PaneSpec> = made
            .iter()
            .zip(&d.rows)
            .enumerate()
            .map(|(i, ((path, _), row))| PaneSpec {
                command: Some(row.command.trim().to_string()).filter(|c| !c.is_empty()),
                cwd: path.clone(),
                profile: row.profile.clone(),
                focus: i == 0,
            })
            .collect();
        let mut opened: Vec<(PathBuf, PaneId)> = Vec::new();
        if let Some(plan) = attempts::layout(specs) {
            let area = self.last_area;
            let root = crate::project::build_tree(&plan, area, &mut |s: &PaneSpec, rect: Rect| {
                let id = self.spawn_pane(Some(s.cwd.clone()), s.command.as_deref(), self.grid_size(rect), s.profile.clone())?;
                opened.push((s.cwd.clone(), id));
                Some(id)
            });
            if let Some(root) = root {
                let first = opened.first().map(|o| o.1).unwrap_or(leaves(&root)[0]);
                self.tabs.push(Tab { root, focused: first });
                self.active = self.tabs.len() - 1;
                self.focus_pane(first);
            }
        }
        let now = Instant::now();
        let list = made
            .into_iter()
            .zip(&d.rows)
            .enumerate()
            .map(|(i, ((path, branch), row))| Attempt {
                n: i + 1,
                command: row.command.trim().to_string(),
                pane: opened.iter().find(|(p, _)| *p == path).map(|o| o.1),
                path,
                branch,
                spawned: now,
                sent: false,
                done: false,
                removed: false,
                missing: false,
                restored: false,
            })
            .collect();
        self.attempts.next_id += 1;
        self.attempts.sets.push(AttemptSet {
            id: self.attempts.next_id,
            repo,
            base: d.base.clone(),
            prompt: d.text.trim_end().to_string(),
            attempts: list,
            kept: None,
        });
        self.prompt_history.push(d.text.trim_end());
        self.toast(tf("attempts.launched", &[("n", &d.count.to_string())]));
        Ok(())
    }

    /// Pega el prompt en cada agente cuando está listo: con hooks, tras su `SessionStart` (que llega
    /// después de que confíes en la carpeta); sin hooks, unos segundos después de abrirlo.
    pub(super) fn tick_attempts(&mut self) {
        self.poll_attempts_check();
        self.restore_attempts();
        self.relink_attempts();
        self.persist_attempts();
        let now = Instant::now();
        let hooks = self.cfg.integrations.claude.hooks && self.bridge.is_some();
        let mut due = Vec::new();
        let mut waiting = false;
        for set in &mut self.attempts.sets {
            for a in set.attempts.iter_mut().filter(|a| !a.removed && !a.sent) {
                let Some(id) = a.pane else { continue };
                let Some(p) = self.panes.get(&id) else {
                    a.pane = None;
                    continue;
                };
                let with_hooks = hooks && crate::mcp::agent_of(&a.command) == Some("claude");
                let ready = if with_hooks { p.hook.is_some() } else { a.spawned.elapsed() >= READY_WAIT };
                if ready {
                    a.sent = true;
                    due.push((id, set.prompt.clone(), if with_hooks { now + AFTER_START } else { now }));
                } else {
                    waiting = true;
                }
            }
        }
        for (id, text, at) in due {
            self.orch.outbox.paste_at(id, text, at);
        }
        if waiting {
            self.ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// Al abrir: los grupos de la ejecución anterior (sus worktrees siguen en disco).
    fn restore_attempts(&mut self) {
        if std::mem::replace(&mut self.attempts.loaded, true) {
            return;
        }
        let sets = attempts::load_from(&attempts::store_path());
        self.attempts.saved = sets.iter().map(AttemptSet::to_saved).collect();
        if sets.is_empty() {
            return;
        }
        self.attempts.next_id = sets.iter().map(|s| s.id).max().unwrap_or(0).max(self.attempts.next_id);
        let missing: usize = sets.iter().map(AttemptSet::missing_count).sum();
        self.attempts.sets.extend(sets);
        let now = Instant::now();
        self.attempts.relink = Some((now, now + RELINK_FOR));
        if missing > 0 {
            self.toast(tf("attempts.restored_missing", &[("n", &missing.to_string())]));
        }
    }

    /// Los paneles que se restauraron en la carpeta de un intento vuelven a ser suyos.
    fn relink_attempts(&mut self) {
        let Some((next, until)) = self.attempts.relink else { return };
        let now = Instant::now();
        if now < next {
            return;
        }
        let pending = || {
            self.attempts
                .sets
                .iter()
                .flat_map(|s| s.attempts.iter())
                .any(|a| a.restored && a.pane.is_none() && !a.removed && !a.missing)
        };
        if now >= until || !pending() {
            self.attempts.relink = None;
            return;
        }
        self.attempts.relink = Some((now + RELINK_EVERY, until));
        let taken: Vec<PaneId> = self.attempts.sets.iter().flat_map(|s| s.attempts.iter()).filter_map(|a| a.pane).collect();
        let canon = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let free: Vec<(PaneId, PathBuf)> = self
            .procs
            .iter()
            .filter(|(id, _)| !taken.contains(id) && self.panes.contains_key(id))
            .filter_map(|(id, p)| p.cwd.as_deref().map(|c| (*id, canon(c))))
            .collect();
        for a in self.attempts.sets.iter_mut().flat_map(|s| s.attempts.iter_mut()) {
            if !a.restored || a.pane.is_some() || a.removed || a.missing {
                continue;
            }
            let path = canon(&a.path);
            if let Some((id, _)) = free.iter().find(|(_, c)| *c == path) {
                a.pane = Some(*id);
            }
        }
        self.ctx.request_repaint_after(RELINK_EVERY);
    }

    /// Guarda los grupos cuando cambian (para retomarlos al reabrir nictalope).
    fn persist_attempts(&mut self) {
        let now: Vec<SavedSet> =
            self.attempts.sets.iter().filter(|s| s.live().next().is_some()).map(AttemptSet::to_saved).collect();
        if now != self.attempts.saved {
            attempts::save_to(&attempts::store_path(), &now);
            self.attempts.saved = now;
        }
    }

    /// `Stop` de un agente: si es un intento, queda terminado; con todos listos, se avisa.
    pub(super) fn attempts_on_stop(&mut self, id: PaneId) {
        let Some(set) =
            self.attempts.sets.iter_mut().find(|s| s.attempts.iter().any(|a| a.pane == Some(id) && a.sent && !a.done))
        else {
            return;
        };
        if let Some(a) = set.attempts.iter_mut().find(|a| a.pane == Some(id)) {
            a.done = true;
        }
        let total = set.live().count();
        if set.done_count() == total {
            let msg = tf("attempts.all_done", &[("n", &total.to_string())]);
            self.toast_kind(Notice::Done, msg.clone());
            if !self.window_focus {
                platform::notify(Notice::Done, Some(id), "nictalope", &msg);
            }
        }
    }

    /// El panel se cerró: el intento sigue (su worktree está), pero ya no tiene panel.
    pub(super) fn attempts_forget(&mut self, id: PaneId) {
        for a in self.attempts.sets.iter_mut().flat_map(|s| s.attempts.iter_mut()) {
            if a.pane == Some(id) {
                a.pane = None;
            }
        }
    }

    fn set_index(&self, id: u64) -> Option<usize> {
        self.attempts.sets.iter().position(|s| s.id == id)
    }

    /// Abre la comparación del grupo `id` (o del último que siga vivo).
    pub(super) fn open_compare(&mut self, id: Option<u64>) {
        let set = match id {
            Some(id) => self.attempts.sets.iter().find(|s| s.id == id),
            None => self.attempts.sets.iter().rev().find(|s| s.live().next().is_some()),
        };
        let Some(set) = set else {
            self.toast(t("attempts.none"));
            return;
        };
        let views = set.attempts.iter().map(|a| load_view(set, a)).collect();
        let tab = set.kept.unwrap_or_else(|| set.attempts.iter().position(|a| !a.removed).unwrap_or(0));
        self.reader = None;
        self.review = None;
        self.attempts.compare = Some(Compare { set: set.id, tab, views, scroll_to_top: true });
    }

    pub(super) fn comparing(&self) -> bool {
        self.attempts.compare.is_some()
    }

    /// Tarjeta del sidebar por cada grupo de intentos: cuántos terminaron y el botón de comparar.
    pub(super) fn attempts_card(&mut self, ui: &mut egui::Ui) {
        let mut open = None;
        for set in self.attempts.sets.iter().filter(|s| s.live().next().is_some()) {
            let total = set.live().count();
            let done = set.done_count();
            let body = match set.kept {
                Some(k) => tf("attempts.card_kept", &[("n", &set.attempts[k].n.to_string())]),
                None => tf("attempts.card_body", &[("done", &done.to_string()), ("n", &total.to_string())]),
            };
            let body = match set.missing_count() {
                0 => body,
                n => format!("{body} · {}", tf("attempts.card_missing", &[("n", &n.to_string())])),
            };
            self.kit().side_card(self.ui.accent.gamma_multiply(if done == total { 0.7 } else { 0.35 })).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    ui_kit::bold(
                        format!("⑂  {}", tf("attempts.card", &[("name", &truncate(first_line(&set.prompt), 30))])),
                        11.5,
                    )
                    .color(self.ui.text),
                )
                .on_hover_text(&set.prompt);
                ui.label(RichText::new(body).size(ui_kit::TEXT_TINY).color(self.ui.muted));
                ui.add_space(4.0);
                let btn = egui::Button::new(
                    RichText::new(t("attempts.compare")).size(ui_kit::TEXT_BODY).color(crate::ui_kit::ink_on(self.ui.accent)),
                )
                .fill(self.ui.accent)
                .min_size(vec2(ui.available_width(), 22.0));
                if ui.add(btn).clicked() {
                    open = Some(set.id);
                }
            });
            ui.add_space(6.0);
        }
        if let Some(id) = open {
            self.open_compare(Some(id));
        }
    }

    /// Los diálogos: el de lanzar y las confirmaciones.
    pub(super) fn attempts_ui(&mut self, ui: &mut egui::Ui) {
        self.attempts_dialog(ui);
        self.attempts_confirm(ui);
    }

    fn attempts_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(mut d) = self.attempts.dialog.take() else { return };
        let ctx = ui.ctx().clone();
        let text_id = Id::unique(TEXT_ID);
        let (text_c, muted, accent, surface) = (self.ui.text, self.ui.muted, self.ui.accent, self.ui.surface);
        // @archivos, como en el compositor.
        let cursor = TextEditState::load(&ctx, text_id)
            .and_then(|s| s.cursor.char_range())
            .map(|r| r.primary.index.0)
            .unwrap_or_else(|| d.text.chars().count());
        let mention = composer::mention_at(&d.text, cursor);
        let matches = match &mention {
            Some((_, q)) => self.mention_matches(&d.repo.clone(), q),
            None => Vec::new(),
        };
        d.pick = d.pick.min(matches.len().saturating_sub(1));
        let has = !d.text.trim().is_empty();
        let (mut go, mut cancel, mut accept) = (false, false, None);
        ctx.input_mut(|i| {
            if i.consume_key(egui::Modifiers::COMMAND, Key::Enter) {
                go = has;
            }
            if !matches.is_empty() {
                if i.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
                    d.pick = (d.pick + 1) % matches.len();
                }
                if i.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
                    d.pick = (d.pick + matches.len() - 1) % matches.len();
                }
                if i.consume_key(egui::Modifiers::NONE, Key::Enter) || i.consume_key(egui::Modifiers::NONE, Key::Tab) {
                    accept = Some(d.pick);
                }
            }
        });
        let profiles: Vec<String> = self.cfg.profiles.iter().map(|p| p.name.clone()).collect();
        let repo_name = d.repo.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let frame = self.modal_frame(false);
        let resp = egui::Modal::new(Id::unique("attempts-dialog")).frame(frame).show(&ctx, |ui| {
            ui.set_width(560.0);
            ui.label(ui_kit::bold(t("attempts.title"), ui_kit::TEXT_HEADING).color(text_c));
            let base = &d.base[..d.base.len().min(7)];
            let branch = d.branch.clone().unwrap_or_else(|| t("attempts.detached").to_string());
            ui.label(
                RichText::new(tf("attempts.where", &[("repo", &repo_name), ("branch", &branch), ("base", base)]))
                    .size(ui_kit::TEXT_SMALL)
                    .color(muted),
            )
            .on_hover_text(short_path(&attempts::attempts_dir(&d.repo)));
            if d.dirty {
                ui.label(RichText::new(t("attempts.dirty_warn")).size(ui_kit::TEXT_SMALL).color(self.ui.working));
            }
            ui.add_space(6.0);
            let out = egui::TextEdit::multiline(&mut d.text)
                .id(text_id)
                .hint_text(t("attempts.hint"))
                .font(FontId::proportional(ui_kit::TEXT_BODY))
                .desired_rows(4)
                .desired_width(f32::INFINITY)
                .lock_focus(true)
                .show(ui);
            if std::mem::take(&mut d.focus) {
                out.response.request_focus();
            }
            if !matches.is_empty() {
                egui::Frame::new().fill(surface).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(4)).show(
                    ui,
                    |ui| {
                        ui.set_width(ui.available_width());
                        for (i, m) in matches.iter().enumerate() {
                            if ui
                                .selectable_label(i == d.pick, RichText::new(format!("@{m}")).monospace().size(ui_kit::TEXT_BODY))
                                .clicked()
                            {
                                accept = Some(i);
                            }
                        }
                    },
                );
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(t("attempts.count")).size(ui_kit::TEXT_BODY).color(text_c));
                for n in attempts::MIN..=attempts::MAX {
                    if ui.selectable_label(d.count == n, RichText::new(n.to_string()).size(ui_kit::TEXT_LEAD)).clicked() {
                        d.count = n;
                    }
                }
            });
            ui.add_space(4.0);
            for (i, row) in d.rows.iter_mut().take(d.count).enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("#{}", i + 1)).monospace().size(ui_kit::TEXT_BODY).color(accent));
                    egui::ComboBox::from_id_salt(("attempt-agent", i))
                        .selected_text(agent_label(&row.command))
                        .width(100.0)
                        .show_ui(ui, |ui| {
                            for a in &d.installed {
                                if ui.selectable_label(agent_label(&row.command) == *a, *a).clicked() {
                                    row.command = a.to_string();
                                }
                            }
                        });
                    ui.add(
                        egui::TextEdit::singleline(&mut row.command)
                            .id(Id::unique(("attempt-cmd", i)))
                            .font(FontId::monospace(ui_kit::TEXT_BODY))
                            .desired_width(230.0),
                    )
                    .on_hover_text(t("attempts.command_hint"));
                    let shown = row.profile.clone().unwrap_or_else(|| t("attempts.profile_auto").to_string());
                    egui::ComboBox::from_id_salt(("attempt-profile", i)).selected_text(shown).width(120.0).show_ui(ui, |ui| {
                        if ui.selectable_label(row.profile.is_none(), t("attempts.profile_auto")).clicked() {
                            row.profile = None;
                        }
                        for p in &profiles {
                            if ui.selectable_label(row.profile.as_deref() == Some(p), p).clicked() {
                                row.profile = Some(p.clone());
                            }
                        }
                    });
                });
            }
            ui.add_space(6.0);
            let slug = attempts::slug(&d.text);
            ui.label(
                RichText::new(tf(
                    "attempts.will_create",
                    &[
                        ("n", &d.count.to_string()),
                        ("dir", &format!("{repo_name}-intentos/{slug}-N")),
                        ("branch", &attempts::branch(&slug, 0).replace("-0", "-N")),
                    ],
                ))
                .size(ui_kit::TEXT_SMALL)
                .color(muted),
            );
            if let Some(e) = &d.error {
                ui.label(RichText::new(e).size(ui_kit::TEXT_SMALL).color(self.kit().danger));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let btn = egui::Button::new(
                    RichText::new(format!("{}  {}⏎", tf("attempts.go", &[("n", &d.count.to_string())]), mod_key()))
                        .size(ui_kit::TEXT_BODY)
                        .color(if has { self.ui.bg } else { muted }),
                )
                .fill(if has { accent } else { surface });
                if ui.add_enabled(has, btn).clicked() {
                    go = true;
                }
                if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                    cancel = true;
                }
            });
        });
        if resp.should_close() {
            cancel = true;
        }
        if let Some(i) = accept
            && let (Some((start, _)), Some(m)) = (&mention, matches.get(i))
        {
            let n = composer::insert_mention(&mut d.text, *start, cursor, m);
            let mut st = TextEditState::load(&ctx, text_id).unwrap_or_default();
            st.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(n))));
            st.store(&ctx, text_id);
            d.pick = 0;
            d.focus = true;
        }
        if cancel && !self.attempts.launching {
            if let Some(id) = self.focused_id() {
                self.focus_pane(id);
            }
            return;
        }
        if go {
            d.error = None;
            self.launch_attempts(&d);
        }
        self.attempts.dialog = Some(d);
    }

    /// Prepara la confirmación de quedarse con el intento `i` (its git state is read off the UI thread).
    fn ask_keep(&mut self, set_id: u64, i: usize) {
        let Some(si) = self.set_index(set_id) else { return };
        let set = &self.attempts.sets[si];
        let a = &set.attempts[i];
        if a.missing {
            self.toast(tf("attempts.keep_missing", &[("n", &a.n.to_string())]));
            return;
        }
        if self.attempts.check.is_some() {
            return;
        }
        let (path, base, repo) = (a.path.clone(), set.base.clone(), set.repo.clone());
        self.attempts.check = Some(Job::spawn("nictalope-attempts", &self.ctx, move || {
            let dirty = attempts::is_dirty(&path);
            let commits = if dirty { 1 } else { attempts::commits_since(&path, &base) };
            Check::Keep {
                set: set_id,
                i,
                dirty,
                commits,
                branch: attempts::current_branch(&repo),
                repo_dirty: attempts::is_dirty(&repo),
            }
        }));
    }

    fn confirm_keep(&mut self, set_id: u64, i: usize, dirty: bool, commits: usize, branch: Option<String>, repo_dirty: bool) {
        let Some(si) = self.set_index(set_id) else { return };
        let set = &self.attempts.sets[si];
        let Some(a) = set.attempts.get(i) else { return };
        if !dirty && commits == 0 {
            self.toast(tf("attempts.nothing", &[("n", &a.n.to_string())]));
            return;
        }
        let mut warnings = Vec::new();
        match branch {
            Some(b) => warnings.push(tf("attempts.keep_into", &[("branch", &b)])),
            None => warnings.push(t("attempts.keep_detached").to_string()),
        }
        if repo_dirty {
            warnings.push(t("attempts.keep_repo_dirty").to_string());
        }
        if a.pane.is_some_and(|id| self.is_busy(id)) {
            warnings.push(tf("attempts.keep_busy", &[("n", &a.n.to_string())]));
        }
        let cmds = attempts::keep_plan(set, i, dirty);
        self.attempts.confirm = Some(Pending::Keep { set: set_id, i, cmds, warnings, error: None });
    }

    /// Prepara la confirmación de descartar todos menos `keep` (`git status` of each worktree off
    /// the UI thread). Con `offer_kept` (recién fusionado), el elegido también viene marcado: su
    /// rama ya está en el repo y se borra con `branch -d`. `error` se muestra en la confirmación
    /// (lo que no se pudo quitar la vez anterior).
    fn ask_discard(&mut self, set_id: u64, keep: usize, offer_kept: bool, error: Option<String>) {
        let Some(si) = self.set_index(set_id) else { return };
        if self.attempts.check.is_some() {
            return;
        }
        let paths: Vec<Option<PathBuf>> =
            self.attempts.sets[si].attempts.iter().map(|a| (!a.removed && !a.missing).then(|| a.path.clone())).collect();
        self.attempts.check = Some(Job::spawn("nictalope-attempts", &self.ctx, move || {
            let dirty = paths.iter().map(|p| p.as_deref().is_some_and(attempts::is_dirty)).collect();
            Check::Discard { set: set_id, keep, offer_kept, dirty, error }
        }));
    }

    fn confirm_discard(&mut self, set_id: u64, keep: usize, offer_kept: bool, dirty: &[bool], error: Option<String>) {
        let Some(si) = self.set_index(set_id) else { return };
        let set = &self.attempts.sets[si];
        let items: Vec<DiscardItem> = set
            .attempts
            .iter()
            .enumerate()
            .filter(|(_, a)| !a.removed)
            .map(|(i, a)| {
                let kept = set.kept == Some(i);
                let mut label = format!("#{}  {}  ·  {}", a.n, agent_label(&a.command), a.branch);
                if kept {
                    label.push_str(&format!("  ·  {}", t("attempts.merged")));
                }
                // El que estás mirando (o el elegido) no se marca: «los demás».
                if a.missing {
                    label.push_str(&format!("  ·  {}", t("attempts.st_missing")));
                }
                let dirty = !a.missing && dirty.get(i).copied().unwrap_or(false);
                let busy = a.pane.is_some_and(|id| self.is_busy(id));
                let on = i != keep || (offer_kept && kept && !dirty && !busy);
                DiscardItem { i, label, dirty, on, force: false, kept }
            })
            .collect();
        if items.iter().all(|x| !x.on) && items.len() <= 1 {
            self.toast(t("attempts.no_others"));
            return;
        }
        self.attempts.confirm = Some(Pending::Discard { set: set_id, items, error });
    }

    fn discard_cmds(&self, set_id: u64, items: &[DiscardItem]) -> Vec<GitCmd> {
        let Some(si) = self.set_index(set_id) else { return Vec::new() };
        let set = &self.attempts.sets[si];
        items.iter().filter(|x| x.on && (!x.dirty || x.force)).flat_map(|x| discard_for(set, x.i, x.force)).collect()
    }

    fn attempts_confirm(&mut self, ui: &mut egui::Ui) {
        let Some(mut p) = self.attempts.confirm.take() else { return };
        // En la confirmación no hay donde escribir: que nada se cuele al terminal de atrás.
        ui.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(_) | egui::Event::Paste(_))));
        let (text_c, muted) = (self.ui.text, self.ui.muted);
        let red = self.kit().danger;
        let mono_box = |ui: &mut egui::Ui, cmds: &[GitCmd], bg: Color32, fg: Color32| {
            egui::Frame::new().fill(bg).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if cmds.is_empty() {
                    ui.label(RichText::new("—").monospace().size(ui_kit::TEXT_SMALL).color(fg));
                }
                for c in cmds {
                    ui.add(egui::Label::new(RichText::new(c.display()).monospace().size(ui_kit::TEXT_SMALL).color(fg)).wrap());
                }
            });
        };
        let (bg, fg) = (self.theme.bg, self.theme.fg);
        let mut choice = None;
        let danger = matches!(p, Pending::Discard { .. } | Pending::Sweep { .. });
        let frame = self.modal_frame(danger);
        let discard_cmds = match &p {
            Pending::Discard { set, items, .. } => self.discard_cmds(*set, items),
            Pending::Sweep { repo, items, .. } => sweep_cmds(repo, items),
            Pending::Keep { .. } => Vec::new(),
        };
        let resp = egui::Modal::new(Id::unique("attempts-confirm")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(600.0);
            match &mut p {
                Pending::Keep { set, i, cmds, warnings, error } => {
                    let n = self.set_index(*set).map(|si| self.attempts.sets[si].attempts[*i].n).unwrap_or(0);
                    ui.label(
                        ui_kit::bold(tf("attempts.keep_title", &[("n", &n.to_string())]), ui_kit::TEXT_HEADING).color(text_c),
                    );
                    ui.label(RichText::new(t("attempts.keep_body")).size(ui_kit::TEXT_SMALL).color(muted));
                    ui.add_space(6.0);
                    mono_box(ui, cmds, bg, fg);
                    ui.add_space(4.0);
                    for w in warnings.iter() {
                        ui.label(RichText::new(w).size(ui_kit::TEXT_SMALL).color(muted));
                    }
                    ui.label(RichText::new(t("attempts.keep_conflict")).size(ui_kit::TEXT_SMALL).color(muted));
                    if let Some(e) = error {
                        ui.add(egui::Label::new(RichText::new(e.as_str()).size(ui_kit::TEXT_SMALL).color(red)).wrap());
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add(self.kit().primary_button(t("attempts.keep_ok"))).clicked() {
                            choice = Some(true);
                        }
                        if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                            choice = Some(false);
                        }
                    });
                }
                Pending::Discard { items, error, .. } => {
                    ui.label(ui_kit::bold(t("attempts.discard_title"), ui_kit::TEXT_HEADING).color(text_c));
                    ui.label(RichText::new(t("attempts.discard_body")).size(ui_kit::TEXT_SMALL).color(muted));
                    ui.add_space(6.0);
                    for x in items.iter_mut() {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut x.on, RichText::new(&x.label).size(ui_kit::TEXT_BODY).color(text_c));
                        });
                        if x.kept && x.on && !x.dirty {
                            ui.horizontal(|ui| {
                                ui.add_space(24.0);
                                ui.label(RichText::new(t("attempts.kept_offer")).size(ui_kit::TEXT_SMALL).color(muted));
                            });
                        }
                        if x.dirty && x.on {
                            ui.horizontal(|ui| {
                                ui.add_space(24.0);
                                ui.checkbox(&mut x.force, RichText::new(t("attempts.force")).size(ui_kit::TEXT_SMALL).color(red));
                            });
                            if !x.force {
                                ui.horizontal(|ui| {
                                    ui.add_space(24.0);
                                    ui.label(RichText::new(t("attempts.dirty_kept")).size(ui_kit::TEXT_SMALL).color(muted));
                                });
                            }
                        }
                    }
                    ui.add_space(6.0);
                    mono_box(ui, &discard_cmds, bg, fg);
                    ui.label(RichText::new(t("attempts.discard_panes")).size(ui_kit::TEXT_SMALL).color(muted));
                    if let Some(e) = error {
                        ui.add(egui::Label::new(RichText::new(e.as_str()).size(ui_kit::TEXT_SMALL).color(red)).wrap());
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let any = !discard_cmds.is_empty();
                        if ui.add_enabled(any, self.kit().danger_button(t("attempts.discard_ok"))).clicked() {
                            choice = Some(true);
                        }
                        if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                            choice = Some(false);
                        }
                    });
                }
                Pending::Sweep { repo, days, items, error } => {
                    let name = repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    ui.label(ui_kit::bold(tf("attempts.sweep_title", &[("repo", &name)]), ui_kit::TEXT_HEADING).color(text_c));
                    ui.label(
                        RichText::new(tf("attempts.sweep_body", &[("days", &days.to_string())]))
                            .size(ui_kit::TEXT_SMALL)
                            .color(muted),
                    );
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        for x in items.iter_mut() {
                            ui.horizontal(|ui| {
                                let label = RichText::new(&x.label).size(ui_kit::TEXT_BODY).color(text_c);
                                let r = ui.add_enabled(x.blocked.is_none(), egui::Checkbox::new(&mut x.on, label));
                                if let Some(p) = &x.found.path {
                                    r.on_hover_text(p.display().to_string());
                                }
                            });
                            let note = match &x.blocked {
                                Some(why) => Some((why.clone(), muted)),
                                None if x.on && !x.found.merged && x.found.branch.is_some() => {
                                    Some((t("attempts.sweep_unmerged").to_string(), red))
                                }
                                None => None,
                            };
                            if let Some((note, color)) = note {
                                ui.horizontal(|ui| {
                                    ui.add_space(24.0);
                                    ui.label(RichText::new(note).size(ui_kit::TEXT_SMALL).color(color));
                                });
                            }
                        }
                    });
                    ui.add_space(6.0);
                    mono_box(ui, &discard_cmds, bg, fg);
                    if let Some(e) = error {
                        ui.add(egui::Label::new(RichText::new(e.as_str()).size(ui_kit::TEXT_SMALL).color(red)).wrap());
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let any = !discard_cmds.is_empty();
                        if ui.add_enabled(any, self.kit().danger_button(t("attempts.sweep_ok"))).clicked() {
                            choice = Some(true);
                        }
                        if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                            choice = Some(false);
                        }
                    });
                }
            }
        });
        if resp.should_close() && choice.is_none() {
            choice = Some(false);
        }
        match choice {
            Some(true) => self.run_pending(p),
            Some(false) => {}
            None => self.attempts.confirm = Some(p),
        }
    }

    /// Ejecuta lo confirmado.
    fn run_pending(&mut self, p: Pending) {
        match p {
            Pending::Keep { set, i, cmds, warnings, .. } => {
                let Some(si) = self.set_index(set) else { return };
                let repo = self.attempts.sets[si].repo.clone();
                match attempts::keep(&repo, &cmds) {
                    Ok(()) => {
                        let s = &mut self.attempts.sets[si];
                        s.kept = Some(i);
                        let n = s.attempts[i].n;
                        let branch = attempts::current_branch(&repo).unwrap_or_else(|| "HEAD".into());
                        self.toast(tf("attempts.kept", &[("n", &n.to_string()), ("branch", &branch)]));
                        self.reload_compare();
                        // Lo siguiente natural: quitar los demás (con su propia confirmación).
                        self.ask_discard(set, i, true, None);
                    }
                    Err(e) => {
                        let error = Some(tf("attempts.error", &[("e", &e)]));
                        self.attempts.confirm = Some(Pending::Keep { set, i, cmds, warnings, error });
                    }
                }
            }
            Pending::Discard { set, items, .. } => {
                let Some(si) = self.set_index(set) else { return };
                let mut errors = Vec::new();
                let mut gone = 0;
                for x in items.iter().filter(|x| x.on && (!x.dirty || x.force)) {
                    let (plan, pane) = {
                        let s = &self.attempts.sets[si];
                        (discard_for(s, x.i, x.force), s.attempts[x.i].pane)
                    };
                    // El agente no puede seguir en una carpeta que se borra.
                    if let Some(id) = pane.filter(|id| self.panes.contains_key(id)) {
                        self.close_pane(id);
                    }
                    match attempts::run_all(&plan) {
                        Ok(()) => {
                            gone += 1;
                            self.attempts.sets[si].attempts[x.i].removed = true;
                        }
                        Err((_, e)) => errors.push(format!("#{}: {e}", self.attempts.sets[si].attempts[x.i].n)),
                    }
                }
                let repo = self.attempts.sets[si].repo.clone();
                attempts::tidy(&repo);
                if gone > 0 {
                    self.toast(tf("attempts.discarded", &[("n", &gone.to_string())]));
                }
                if self.attempts.sets[si].live().next().is_none() {
                    self.attempts.sets.remove(si);
                    self.attempts.compare = None;
                } else {
                    self.reload_compare();
                }
                // Lo que no se pudo quitar vuelve a la confirmación, con el error de git.
                if !errors.is_empty() {
                    let keep = self
                        .set_index(set)
                        .and_then(|si| self.attempts.sets[si].kept)
                        .or(self.attempts.compare.as_ref().map(|c| c.tab))
                        .unwrap_or(usize::MAX);
                    // The confirmation comes back from a check off the UI thread: the error rides along.
                    let error = tf("attempts.error", &[("e", &errors.join("\n"))]);
                    self.ask_discard(set, keep, false, Some(error));
                }
            }
            Pending::Sweep { repo, days, items, .. } => self.run_sweep(repo, days, items),
        }
    }

    /// Prepara la confirmación de quitar los intentos viejos del repo de `dir` (o del panel
    /// enfocado): los de más de [`attempts::STALE_DAYS`] días sin actividad.
    pub(super) fn ask_sweep(&mut self, dir: Option<&Path>) {
        let dir = match dir {
            Some(d) => Some(d.to_path_buf()),
            None => self.focused_cwd().as_deref().and_then(review::repo_root),
        };
        let Some(dir) = dir else {
            self.toast(t("attempts.no_repo"));
            return;
        };
        self.ask_sweep_in(&dir, attempts::STALE_DAYS, None);
    }

    /// Busca los intentos del repo de `dir` off the UI thread (`git worktree list` plus a few calls
    /// per branch); [`Self::confirm_sweep`] arma la confirmación con los de más de `days` días.
    /// `error` es lo que no se pudo quitar la vez anterior.
    fn ask_sweep_in(&mut self, dir: &Path, days: u64, error: Option<String>) {
        if self.attempts.check.is_some() {
            return;
        }
        let dir = dir.to_path_buf();
        self.attempts.check = Some(Job::spawn("nictalope-attempts", &self.ctx, move || Check::Sweep {
            days,
            found: attempts::find_attempts(&dir),
            error,
        }));
    }

    fn confirm_sweep(&mut self, days: u64, found: Result<(PathBuf, Vec<Found>), String>, error: Option<String>) {
        let (repo, found) = match found {
            Ok(r) => r,
            Err(e) => {
                self.toast(tf("attempts.error", &[("e", &e)]));
                return;
            }
        };
        let now = crate::metrics::now();
        let old = attempts::stale(found, now, days);
        let name = repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if old.is_empty() {
            // Lo que falló ya no está entre los viejos: el error se dice igual.
            self.toast(error.unwrap_or_else(|| tf("attempts.sweep_none", &[("days", &days.to_string()), ("repo", &name)])));
            return;
        }
        let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        // Carpetas con un panel abierto (de un intento o no): ahí no se borra nada.
        let open: Vec<PathBuf> = self
            .procs
            .iter()
            .filter(|(id, _)| self.panes.contains_key(id))
            .filter_map(|(_, p)| p.cwd.as_deref().map(canon))
            .chain(
                self.attempts
                    .sets
                    .iter()
                    .flat_map(|s| s.attempts.iter())
                    .filter(|a| a.pane.is_some_and(|id| self.panes.contains_key(&id)))
                    .map(|a| canon(&a.path)),
            )
            .collect();
        let items = old
            .into_iter()
            .map(|f| {
                let in_use = f.path.as_deref().map(canon).is_some_and(|p| open.iter().any(|o| o.starts_with(&p)));
                let blocked = if f.dirty {
                    Some(t("attempts.sweep_dirty").to_string())
                } else if f.locked {
                    Some(t("attempts.sweep_locked").to_string())
                } else if in_use {
                    Some(t("attempts.sweep_open").to_string())
                } else {
                    None
                };
                let mut label =
                    f.branch.clone().unwrap_or_else(|| f.path.as_deref().map(|p| p.display().to_string()).unwrap_or_default());
                label.push_str(&format!("  ·  {}", tf("attempts.sweep_age", &[("n", &f.age_days(now).to_string())])));
                if f.path.is_none() {
                    label.push_str(&format!("  ·  {}", t("attempts.sweep_branch_only")));
                } else if f.missing {
                    label.push_str(&format!("  ·  {}", t("attempts.st_missing")));
                }
                label.push_str(&format!("  ·  {}", t(if f.merged { "attempts.merged" } else { "attempts.sweep_not_merged" })));
                let on = blocked.is_none() && f.merged;
                SweepItem { found: f, label, blocked, on }
            })
            .collect();
        self.hints = None;
        self.attempts.confirm = Some(Pending::Sweep { repo, days, items, error });
    }

    /// Quita los intentos viejos elegidos off the UI thread. Cada comando corre aunque otro falle
    /// (git se niega a lo que no es seguro); [`Self::finish_sweep`] vuelve a la confirmación con
    /// lo que quedó y el error.
    fn run_sweep(&mut self, repo: PathBuf, days: u64, items: Vec<SweepItem>) {
        if self.attempts.check.is_some() {
            return;
        }
        let chosen: Vec<Found> = items.into_iter().filter(|x| x.on && x.blocked.is_none()).map(|x| x.found).collect();
        self.attempts.check = Some(Job::spawn("nictalope-attempts", &self.ctx, move || {
            let refs: Vec<&Found> = chosen.iter().collect();
            let errors = attempts::sweep_plan(&repo, &refs)
                .iter()
                .filter_map(|c| c.run().err().map(|e| format!("{}: {e}", c.display())))
                .collect();
            let gone = chosen
                .into_iter()
                .filter(|f| {
                    let path_gone = f.path.as_deref().is_none_or(|p| !p.exists());
                    let branch_gone = f.branch.as_deref().is_none_or(|b| !attempts::branch_exists(&repo, b));
                    path_gone && branch_gone
                })
                .map(|f| (f.path, f.branch))
                .collect();
            attempts::tidy(&repo);
            Check::Swept { repo, days, gone, errors }
        }));
    }

    fn finish_sweep(&mut self, repo: PathBuf, days: u64, gone: Vec<(Option<PathBuf>, Option<String>)>, errors: Vec<String>) {
        let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        // Si era de un grupo que nictalope sigue mirando, deja de estar vivo ahí también.
        for (path, branch) in &gone {
            for a in self.attempts.sets.iter_mut().flat_map(|s| s.attempts.iter_mut()) {
                let same_path = path.as_deref().is_some_and(|p| a.path == p || canon(&a.path) == canon(p));
                if same_path || branch.as_deref() == Some(a.branch.as_str()) {
                    a.removed = true;
                }
            }
        }
        self.attempts.sets.retain(|s| s.live().next().is_some());
        if self.attempts.compare.as_ref().is_some_and(|c| self.set_index(c.set).is_none()) {
            self.attempts.compare = None;
        }
        self.reload_compare();
        if !gone.is_empty() {
            self.toast(tf("attempts.swept", &[("n", &gone.len().to_string())]));
        }
        if !errors.is_empty() {
            self.ask_sweep_in(&repo, days, Some(tf("attempts.error", &[("e", &errors.join("\n"))])));
        }
    }

    fn reload_compare(&mut self) {
        let Some(c) = self.attempts.compare.as_mut() else { return };
        let Some(set) = self.attempts.sets.iter().find(|s| s.id == c.set) else {
            self.attempts.compare = None;
            return;
        };
        let old: Vec<Option<String>> = c.views.iter().map(|v| v.files.get(v.selected).map(|f| f.path.clone())).collect();
        c.views = set.attempts.iter().map(|a| load_view(set, a)).collect();
        for (v, o) in c.views.iter_mut().zip(old) {
            v.selected = o.and_then(|o| v.files.iter().position(|f| f.path == o)).unwrap_or(0);
        }
        if set.attempts.get(c.tab).is_none_or(|a| a.removed) {
            c.tab = set.kept.filter(|k| !set.attempts[*k].removed).or(set.attempts.iter().position(|a| !a.removed)).unwrap_or(0);
        }
    }

    /// La comparación: una pestaña por intento con sus totales, la lista de archivos y el diff.
    pub(super) fn compare_ui(&mut self, ui: &mut egui::Ui) {
        let Some(mut c) = self.attempts.compare.take() else { return };
        let Some(si) = self.set_index(c.set) else { return };
        let (mut reload, mut keep, mut discard, mut goto, mut mark_done) = (false, false, false, None, None);
        let mut open_line: Option<(PathBuf, Option<u32>)> = None;
        let cu = &self.ui;
        let (text, muted, accent, surface, bg) = (cu.text, cu.muted, cu.accent, cu.surface, cu.bg);
        let (green, red) = (self.theme.ansi[2], self.theme.ansi[1]);
        let radius = CornerRadius::same(self.cfg.ui.corner_radius);
        // ← y → cambian de intento (si no hay un cuadro de texto con foco).
        let n_att = self.attempts.sets[si].attempts.len();
        if ui.memory(|m| m.focused().is_none()) {
            ui.input_mut(|i| {
                let live: Vec<usize> = (0..n_att).filter(|k| !self.attempts.sets[si].attempts[*k].removed).collect();
                let pos = live.iter().position(|k| *k == c.tab).unwrap_or(0);
                if i.consume_key(egui::Modifiers::NONE, Key::ArrowRight) && !live.is_empty() {
                    c.tab = live[(pos + 1) % live.len()];
                    c.scroll_to_top = true;
                }
                if i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft) && !live.is_empty() {
                    c.tab = live[(pos + live.len() - 1) % live.len()];
                    c.scroll_to_top = true;
                }
            });
        }
        let set = &self.attempts.sets[si];
        let base_branch = attempts::current_branch(&set.repo);

        let kit = self.kit();
        let head = kit.header(
            ui,
            "attempts-head",
            &tf("attempts.compare_title", &[("name", &truncate(first_line(&set.prompt), 60))]),
            t("review.close"),
            |ui| {
                ui.label(
                    RichText::new(tf("review.since", &[("base", set.short_base())]))
                        .size(ui_kit::TEXT_SMALL)
                        .monospace()
                        .color(muted),
                )
                .on_hover_text(short_path(&set.repo));
            },
            |ui| {
                if kit.icon_button(ui, "↻", t("review.reload")).clicked() {
                    reload = true;
                }
            },
        );
        head.title.on_hover_text(&set.prompt);
        let close = head.close;

        // Una «pestaña» por intento, con sus totales: lo que se compara de un vistazo.
        egui::Panel::top("attempts-tabs")
            .exact_size(58.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(bg).inner_margin(Margin::symmetric(14, 4)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let w = ((ui.available_width() - 8.0 * (n_att as f32 - 1.0)) / n_att as f32).clamp(150.0, 320.0);
                    for (k, a) in set.attempts.iter().enumerate() {
                        let v = &c.views[k];
                        let sel = k == c.tab;
                        let (rect, resp) =
                            ui.allocate_exact_size(vec2(w, 48.0), if a.removed { Sense::hover() } else { Sense::click() });
                        let painter = ui.painter();
                        painter.rect_filled(rect, radius, if sel { surface } else { surface.gamma_multiply(0.45) });
                        if sel {
                            painter.rect_stroke(rect.shrink(0.5), radius, Stroke::new(1.2, accent), egui::StrokeKind::Inside);
                        }
                        let dim = |c: Color32| if a.removed { c.gamma_multiply(0.4) } else { c };
                        painter.text(
                            rect.left_top() + vec2(10.0, 7.0),
                            Align2::LEFT_TOP,
                            format!("#{}  {}", a.n, agent_label(&a.command)),
                            FontId::proportional(ui_kit::TEXT_BODY),
                            dim(text),
                        );
                        let (state, color) = if a.removed {
                            (t("attempts.st_removed").to_string(), muted)
                        } else if a.missing {
                            (t("attempts.st_missing").to_string(), self.ui.working)
                        } else if set.kept == Some(k) {
                            (format!("✓ {}", t("attempts.st_kept")), accent)
                        } else if a.done {
                            (t("attempts.st_done").to_string(), green)
                        } else if !a.sent && a.pane.is_some() {
                            (t("attempts.st_waiting").to_string(), self.ui.working)
                        } else if a.pane.is_some_and(|id| self.is_busy(id)) {
                            (t("attempts.st_working").to_string(), self.ui.working)
                        } else {
                            (t("attempts.st_idle").to_string(), muted)
                        };
                        painter.text(
                            rect.right_top() + vec2(-10.0, 8.0),
                            Align2::RIGHT_TOP,
                            state,
                            FontId::proportional(ui_kit::TEXT_TINY),
                            color,
                        );
                        let totals = if let Some(e) = &v.error {
                            truncate(e, 40)
                        } else {
                            if v.totals.files == 1 {
                                t("attempts.totals_one").to_string()
                            } else {
                                tf("attempts.totals", &[("files", &v.totals.files.to_string())])
                            }
                        };
                        let g = painter.text(
                            rect.left_top() + vec2(10.0, 27.0),
                            Align2::LEFT_TOP,
                            format!("+{} −{}", v.totals.added, v.totals.removed),
                            FontId::monospace(ui_kit::TEXT_SMALL),
                            dim(if v.totals.added >= v.totals.removed { green } else { red }),
                        );
                        let mut extra = totals;
                        if v.commits > 0 {
                            let commits = if v.commits == 1 {
                                t("attempts.commits_one").to_string()
                            } else {
                                tf("attempts.commits", &[("n", &v.commits.to_string())])
                            };
                            extra.push_str(&format!(" · {commits}"));
                        }
                        if v.dirty {
                            extra.push_str(&format!(" · {}", t("attempts.uncommitted")));
                        }
                        painter.text(
                            g.right_top() + vec2(10.0, 1.0),
                            Align2::LEFT_TOP,
                            extra,
                            FontId::proportional(ui_kit::TEXT_TINY),
                            dim(muted),
                        );
                        if resp.clicked() && !sel {
                            c.tab = k;
                            c.scroll_to_top = true;
                        }
                        resp.on_hover_text(format!("{}\n{}", a.branch, short_path(&a.path)));
                    }
                });
            });

        let a = &set.attempts[c.tab];
        let into = base_branch.clone().unwrap_or_else(|| "HEAD".into());
        kit.footer(
            ui,
            "attempts-foot",
            |ui| {
                kit.hint(ui, tf("attempts.foot", &[("branch", &a.branch), ("into", &into)]));
            },
            |ui| {
                if !a.removed {
                    let has = c.views[c.tab].totals.files > 0 || c.views[c.tab].commits > 0;
                    let kept = set.kept.is_some();
                    if !kept && !a.missing {
                        let btn = egui::Button::new(
                            RichText::new(tf("attempts.keep", &[("n", &a.n.to_string())]))
                                .size(ui_kit::TEXT_LEAD)
                                .color(if has { bg } else { muted }),
                        )
                        .fill(if has { accent } else { surface });
                        if ui.add_enabled(has, btn).on_hover_text(tf("attempts.keep_hint", &[("into", &into)])).clicked() {
                            keep = true;
                        }
                    }
                    if ui.add(kit.danger_button(t("attempts.discard"))).clicked() {
                        discard = true;
                    }
                    if let Some(id) = a.pane.filter(|id| self.panes.contains_key(id))
                        && ui.button(RichText::new(t("attempts.goto")).size(ui_kit::TEXT_BODY)).clicked()
                    {
                        goto = Some(id);
                    }
                    if !a.done
                        && !a.missing
                        && a.sent
                        && ui
                            .button(RichText::new(t("attempts.mark_done")).size(ui_kit::TEXT_BODY))
                            .on_hover_text(t("attempts.mark_done_hint"))
                            .clicked()
                    {
                        mark_done = Some(c.tab);
                    }
                }
            },
        );

        // Lista de archivos del intento elegido.
        let tab = c.tab;
        egui::Panel::left("attempts-files")
            .resizable(true)
            .default_size(260.0)
            .size_range(160.0..=480.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(bg).inner_margin(Margin::symmetric(8, 4)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt(("attempts-files", tab)).auto_shrink([false, false]).show(ui, |ui| {
                    let v = &mut c.views[tab];
                    for i in 0..v.files.len() {
                        let resp = self.diff_file_row(ui, &v.files[i], i == v.selected, false, 0);
                        if resp.clicked() && i != v.selected {
                            v.selected = i;
                            c.scroll_to_top = true;
                        }
                    }
                });
            });

        // El diff del archivo elegido (solo lectura; doble clic lo abre en el editor).
        let m = self.diff_metrics(ui);
        let path = a.path.clone();
        egui::CentralPanel::default().frame(egui::Frame::new().fill(self.theme.bg)).show(ui, |ui| {
            let v = &c.views[tab];
            let Some(f) = v.files.get(v.selected) else {
                let msg = v.error.clone().unwrap_or_else(|| t("attempts.no_changes").to_string());
                ui.centered_and_justified(|ui| ui.label(RichText::new(msg).color(muted)));
                return;
            };
            let mut area = egui::ScrollArea::both().id_salt(("attempts-diff", tab, v.selected)).auto_shrink([false, false]);
            if std::mem::take(&mut c.scroll_to_top) {
                area = area.vertical_scroll_offset(0.0);
            }
            area.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if let FileStatus::Renamed(from) = &f.status {
                    ui.label(RichText::new(tf("review.renamed", &[("from", from)])).size(ui_kit::TEXT_SMALL).color(muted));
                }
                if f.binary {
                    ui.add_space(20.0);
                    ui.label(RichText::new(t("review.binary")).color(muted));
                    return;
                }
                let longest = f.lines.iter().map(|l| l.text.chars().count()).max().unwrap_or(0);
                let width = (m.gutter + m.cw * (longest as f32 + 4.0)).max(ui.available_width());
                for l in &f.lines {
                    let (rect, resp) = ui.allocate_exact_size(vec2(width, m.row_h), Sense::click());
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let hot = resp.hovered() && l.kind != LineKind::Hunk;
                    self.diff_line(ui.painter(), rect, l, &m, hot, false);
                    if resp.double_clicked() && l.kind != LineKind::Hunk && f.status != FileStatus::Deleted {
                        open_line = Some((path.join(&f.path), l.new.or(l.old)));
                    }
                }
                if f.truncated {
                    ui.add_space(8.0);
                    ui.label(RichText::new(t("review.truncated")).size(ui_kit::TEXT_SMALL).color(muted));
                }
                ui.add_space(24.0);
            });
        });

        let set_id = c.set;
        self.attempts.compare = Some(c);
        if let Some((p, line)) = open_line {
            platform::open_at(&p, line, None, self.cfg.terminal.editor.as_deref());
        }
        if let Some(k) = mark_done {
            self.attempts.sets[si].attempts[k].done = true;
        }
        if reload {
            self.reload_compare();
        }
        if keep {
            self.ask_keep(set_id, tab);
        }
        if discard {
            let keep = self.attempts.sets[si].kept.unwrap_or(tab);
            self.ask_discard(set_id, keep, false, None);
        }
        if let Some(id) = goto {
            self.attempts.compare = None;
            self.focus_pane(id);
        }
        if close {
            self.attempts.compare = None;
            if let Some(id) = self.focused_id() {
                self.focus_pane(id);
            }
        }
    }

    /// NICTALOPE_DEMO_ATTEMPTS="paso|paso|…": un paso cada NICTALOPE_DEMO_ATTEMPTS_STEP_MS (1500)
    /// desde NICTALOPE_DEMO_ATTEMPTS_MS (3000). Pasos: `open:texto` (abre el cuadro con ese prompt),
    /// `count:N`, `cmd:N:comando` (el comando del intento N), `go` (lanza), `keys:texto` (lo escribe
    /// en todos los paneles de intentos; `\r` y `\e` como en NICTALOPE_KEYS), `done` (todos
    /// terminados), `compare`, `tab:N`, `keep` (abre la confirmación del intento mostrado), `ok`
    /// (confirma lo que esté abierto), `discard`, `force` (marca `--force` en los que lo piden),
    /// `sweep[:días]` (abre «Limpiar intentos viejos» del repo enfocado, con esa antigüedad),
    /// `waitdone` (espera a que todos terminen), `shot:/ruta.bmp` (captura sin cerrar) y `quit`.
    pub(super) fn dev_attempts(&mut self, elapsed: Duration) {
        let Ok(spec) = std::env::var("NICTALOPE_DEMO_ATTEMPTS") else { return };
        let ms = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let (start, step) = (ms("NICTALOPE_DEMO_ATTEMPTS_MS", 3000), ms("NICTALOPE_DEMO_ATTEMPTS_STEP_MS", 1500));
        let steps: Vec<&str> = spec.split('|').collect();
        let i = self.attempts.dev_step;
        let at = Duration::from_millis(start + step * i as u64) + self.attempts.dev_offset;
        if i >= steps.len() || elapsed < at {
            if i < steps.len() {
                self.ctx.request_repaint_after(Duration::from_millis(200));
            }
            return;
        }
        let s = steps[i];
        // `waitdone`: no sigue hasta que todos los intentos terminen (y el resto se corre desde ahí).
        if s == "waitdone" {
            let all = self.attempts.sets.iter().all(|set| set.live().all(|a| a.done));
            if !all {
                self.ctx.request_repaint_after(Duration::from_millis(250));
                return;
            }
            self.attempts.dev_offset += elapsed - at;
        }
        self.attempts.dev_step += 1;
        eprintln!("demo attempts: {s}");
        let current = self.attempts.compare.as_ref().map(|c| (c.set, c.tab));
        match s {
            "go" => {
                if let Some(d) = self.attempts.dialog.take() {
                    let made = create_worktrees(&d.repo, &d.base, &d.text, d.count);
                    if let Err(e) = made.and_then(|made| self.finish_launch(&d, made)) {
                        eprintln!("demo attempts: {e}");
                    }
                }
            }
            "done" => {
                for a in self.attempts.sets.iter_mut().flat_map(|s| s.attempts.iter_mut()) {
                    a.done = true;
                }
            }
            "compare" => self.open_compare(None),
            "quit" => self.ctx.send_viewport_cmd(ViewportCommand::Close),
            "keep" => {
                if let Some((set, tab)) = current {
                    self.ask_keep(set, tab);
                }
            }
            "discard" => {
                if let Some((set, tab)) = current {
                    let keep = self.set_index(set).and_then(|si| self.attempts.sets[si].kept).unwrap_or(tab);
                    self.ask_discard(set, keep, false, None);
                }
            }
            _ if s.starts_with("sweep") => {
                let days = s.strip_prefix("sweep:").and_then(|d| d.parse().ok()).unwrap_or(attempts::STALE_DAYS);
                if let Some(dir) = self.focused_cwd() {
                    self.ask_sweep_in(&dir, days, None);
                }
            }
            "force" => {
                if let Some(Pending::Discard { items, .. }) = self.attempts.confirm.as_mut() {
                    for x in items.iter_mut().filter(|x| x.dirty) {
                        x.force = true;
                    }
                }
            }
            "ok" => {
                if let Some(p) = self.attempts.confirm.take() {
                    self.run_pending(p);
                }
            }
            _ if s.starts_with("open:") => {
                self.open_attempts_now();
                if let Some(d) = self.attempts.dialog.as_mut() {
                    d.text = s["open:".len()..].replace("\\n", "\n");
                    let n = d.text.chars().count();
                    let mut st = TextEditState::load(&self.ctx, Id::unique(TEXT_ID)).unwrap_or_default();
                    st.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(n))));
                    st.store(&self.ctx, Id::unique(TEXT_ID));
                }
            }
            _ if s.starts_with("count:") => {
                if let (Some(d), Ok(n)) = (self.attempts.dialog.as_mut(), s["count:".len()..].parse::<usize>()) {
                    d.count = n.clamp(attempts::MIN, attempts::MAX);
                }
            }
            _ if s.starts_with("cmd:") => {
                let mut it = s["cmd:".len()..].splitn(2, ':');
                if let (Some(d), Some(Ok(n)), Some(cmd)) =
                    (self.attempts.dialog.as_mut(), it.next().map(str::parse::<usize>), it.next())
                    && let Some(row) = d.rows.get_mut(n.saturating_sub(1))
                {
                    row.command = cmd.to_string();
                }
            }
            // `shot:/ruta.bmp`: captura sin cerrar la ventana.
            _ if s.starts_with("shot:") => {
                let path = PathBuf::from(&s["shot:".len()..]);
                self.ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let _ = write_bmp(&path, &img);
                })));
            }
            _ if s.starts_with("tab:") => {
                if let (Some(c), Ok(n)) = (self.attempts.compare.as_mut(), s["tab:".len()..].parse::<usize>()) {
                    c.tab = n.saturating_sub(1).min(c.views.len().saturating_sub(1));
                    c.scroll_to_top = true;
                }
            }
            _ if s.starts_with("keys:") => {
                let bytes = s["keys:".len()..].replace("\\r", "\r").replace("\\e", "\x1b").into_bytes();
                let ids: Vec<PaneId> = self.attempts.sets.iter().flat_map(|s| s.attempts.iter()).filter_map(|a| a.pane).collect();
                for id in ids {
                    if let Some(p) = self.panes.get_mut(&id) {
                        p.write(bytes.clone());
                    }
                }
            }
            _ => {}
        }
    }
}

/// Los comandos del barrido para lo marcado (y que se puede quitar).
fn sweep_cmds(repo: &Path, items: &[SweepItem]) -> Vec<GitCmd> {
    let chosen: Vec<&Found> = items.iter().filter(|x| x.on && x.blocked.is_none()).map(|x| &x.found).collect();
    attempts::sweep_plan(repo, &chosen)
}

/// Cómo se quita un intento: con su worktree, o solo su registro y su rama si ya no está en disco.
/// La rama del elegido (ya fusionado) se borra con `-d`: si le quedó algo sin fusionar, git se niega.
fn discard_for(set: &AttemptSet, i: usize, force: bool) -> Vec<GitCmd> {
    let a = &set.attempts[i];
    let mut plan = if a.missing || !a.path.exists() {
        attempts::discard_missing_plan(&set.repo, &a.branch, attempts::branch_exists(&set.repo, &a.branch))
    } else {
        attempts::discard_plan(&set.repo, &a.path, &a.branch, force)
    };
    if set.kept == Some(i)
        && let Some(last) = plan.last_mut()
        && last.args.first().is_some_and(|c| c == "branch")
    {
        *last = attempts::delete_merged_branch(&set.repo, &a.branch);
    }
    plan
}

fn load_view(set: &AttemptSet, a: &Attempt) -> View {
    if a.removed || a.missing {
        let error = a.missing.then(|| t("attempts.missing").to_string());
        return View { files: Vec::new(), totals: Totals::default(), dirty: false, commits: 0, error, selected: 0 };
    }
    let (files, error) = match review::load(&a.path, &set.base, &[]) {
        Ok(f) => (f, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    View {
        totals: attempts::totals(&files),
        dirty: attempts::is_dirty(&a.path),
        commits: attempts::commits_since(&a.path, &set.base),
        files,
        error,
        selected: 0,
    }
}
