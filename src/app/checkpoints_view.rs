//! Puntos de control por turno (ver checkpoints.rs): los hilos que los guardan y los leen, y la
//! ventana con la lista del panel, la vista previa de lo que cambia al restaurar uno (con los
//! comandos tal cual) y la confirmación. Nada de git corre en el cuadro.
//!
//! Dos hilos: uno solo para los guardados (un punto al empezar el turno no espera a que se lea una
//! lista o se calcule una vista previa) y otro para la ventana. Guardar y restaurar toman el mismo
//! candado, así un punto nunca captura una restauración a medias. Restaurar se bloquea mientras
//! cualquier panel con su carpeta en ese repo esté trabajando.

use super::*;
use crate::checkpoints::{self as cp, ChangeKind, Checkpoint, CheckpointsConfig, Limits, Preview, Restored, Skip, Snap};
use std::collections::HashSet;
use std::path::Path;

/// Rutas que se listan por grupo en la confirmación (el resto se cuenta).
const SHOWN: usize = 60;

enum Job {
    Snapshot { pane: PaneId, cwd: PathBuf, key: String, prompt: String },
    List { pane: PaneId, cwd: PathBuf, key: String },
    Preview { pane: PaneId, cwd: PathBuf, key: String, n: u32 },
    Restore { pane: PaneId, preview: Box<Preview> },
}

enum Done {
    Snapshot(PaneId, PathBuf, Result<Snap, String>),
    List(PaneId, Result<(PathBuf, Vec<Checkpoint>), String>),
    Preview(PaneId, Result<Box<Preview>, String>),
    Restore(PaneId, Result<Restored, String>),
}

type JobTx = Sender<(Job, CheckpointsConfig)>;

#[derive(Default)]
pub(super) struct Checkpoints {
    /// (guardados, ventana).
    tx: Option<(JobTx, JobTx)>,
    rx: Option<Receiver<Done>>,
    /// Lo toman guardar y restaurar (compartido por todos los hilos que se arranquen).
    lock: Arc<std::sync::Mutex<()>>,
    /// Panel → (clave, carpeta) de su último turno.
    seen: HashMap<PaneId, (String, PathBuf)>,
    /// Repos demasiado grandes de los que ya se avisó.
    warned: HashSet<PathBuf>,
    view: Option<CpView>,
    dev_preview: bool,
    dev_confirm: bool,
}

impl Checkpoints {
    pub(super) fn forget(&mut self, id: PaneId) {
        self.seen.remove(&id);
        if self.view.as_ref().is_some_and(|v| v.pane == id) {
            self.view = None;
        }
    }
}

/// La ventana abierta.
struct CpView {
    pane: PaneId,
    key: String,
    cwd: PathBuf,
    root: Option<PathBuf>,
    points: Option<Vec<Checkpoint>>,
    error: Option<String>,
    confirm: Option<Preview>,
    /// Con la confirmación abierta: la raíz resuelta y la carpeta resuelta de cada panel, para no
    /// canonicalizar en cada cuadro.
    canon: Option<Canon>,
    busy: bool,
}

/// Rutas resueltas: (raíz del repo, carpeta de panel → resuelta).
type Canon = (PathBuf, HashMap<PathBuf, PathBuf>);

/// Lo que se eligió en la ventana (se aplica después de dibujar).
enum CpAct {
    Preview(u32),
    Restore,
    Back,
    Refresh,
    Close,
}

/// Por qué hilo va cada pedido.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lane {
    Save,
    View,
}

/// Los guardados van por su propio hilo: nunca esperan detrás de una lista o una vista previa.
fn lane(job: &Job) -> Lane {
    match job {
        Job::Snapshot { .. } => Lane::Save,
        Job::List { .. } | Job::Preview { .. } | Job::Restore { .. } => Lane::View,
    }
}

/// Corre un pedido. Guardar y restaurar escriben (objetos, refs, archivos): van con el candado.
fn run_job(job: Job, cfg: &CheckpointsConfig, lock: &std::sync::Mutex<()>) -> Done {
    let held = || lock.lock().unwrap_or_else(|e| e.into_inner());
    match job {
        Job::Snapshot { pane, cwd, key, prompt } => {
            let _g = held();
            // El plazo cuenta desde que se empieza, no desde que se pidió.
            let r = cp::snapshot(&cwd, &key, &prompt, &Limits::from_config(cfg));
            // Remember the repo so the startup sweep prunes it even after you stop using it.
            if matches!(r, Ok(Snap::Created(_)))
                && let Some(root) = cp::repo_root(&cwd, Instant::now() + Duration::from_secs(5))
            {
                cp::remember(&cp::registry_path(), &root, crate::metrics::now());
            }
            Done::Snapshot(pane, cwd, r)
        }
        Job::List { pane, cwd, key } => Done::List(pane, cp::list(&cwd, &key, &Limits::from_config(cfg))),
        Job::Preview { pane, cwd, key, n } => {
            Done::Preview(pane, cp::preview(&cwd, &key, n, &Limits::from_config(cfg)).map(Box::new))
        }
        Job::Restore { pane, preview } => {
            let _g = held();
            Done::Restore(pane, cp::restore(&preview, &Limits::from_config(cfg)))
        }
    }
}

/// Los dos hilos (guardados y ventana), con una sola cola de respuestas.
/// El candado es siempre el mismo (vive en `Checkpoints`): si un hilo muere y se arrancan otros,
/// un guardado nuevo no puede correr a la par de una restauración vieja que siga en curso.
fn workers(ctx: egui::Context, lock: Arc<std::sync::Mutex<()>>) -> ((JobTx, JobTx), Receiver<Done>) {
    let (dtx, drx) = mpsc::channel();
    let spawn = |name: &str| {
        let (tx, rx) = mpsc::channel::<(Job, CheckpointsConfig)>();
        let (dtx, ctx, lock) = (dtx.clone(), ctx.clone(), lock.clone());
        let _ = std::thread::Builder::new().name(name.into()).spawn(move || {
            for (job, cfg) in rx {
                if dtx.send(run_job(job, &cfg, &lock)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        tx
    };
    ((spawn("nictalope-checkpoints-save"), spawn("nictalope-checkpoints-view")), drx)
}

/// `HH:MM` si es de hoy, `AAAA-MM-DD HH:MM` si no.
fn when(ts: i64) -> String {
    let local = |t: i64| t + crate::metrics::local_offset(t);
    let (l, now) = (local(ts), local(crate::metrics::now()));
    let secs = l.rem_euclid(86_400);
    let hm = format!("{:02}:{:02}", secs / 3600, (secs % 3600) / 60);
    let day = l.div_euclid(86_400);
    if day == now.div_euclid(86_400) { hm } else { format!("{} {hm}", crate::metrics::day_label(day)) }
}

/// Los primeros nombres de una lista de rutas, para una línea.
fn names(paths: &[String], max: usize) -> String {
    let mut out: Vec<&str> = paths.iter().take(max).map(String::as_str).collect();
    let more = paths.len().saturating_sub(max);
    let more = if more > 0 { format!(" +{more}") } else { String::new() };
    out.sort();
    format!("{}{more}", out.join(", "))
}

impl App {
    fn checkpoints_send(&mut self, job: Job) {
        if self.checkpoints.tx.is_none() {
            let (tx, rx) = workers(self.ctx.clone(), self.checkpoints.lock.clone());
            self.checkpoints.tx = Some(tx);
            self.checkpoints.rx = Some(rx);
        }
        let cfg = self.cfg.checkpoints.clone();
        if let Some((save, view)) = &self.checkpoints.tx {
            let tx = if lane(&job) == Lane::Save { save } else { view };
            if tx.send((job, cfg)).is_err() {
                // Un hilo murió: la próxima vez se arrancan otros.
                self.checkpoints.tx = None;
            }
        }
    }

    /// El panel que está trabajando con su carpeta dentro de `root`, si hay alguno: restaurar
    /// mientras tanto pisaría lo que escribe (o el punto de su turno capturaría la restauración).
    /// Es conservador: un worktree anidado dentro del repo también cuenta.
    fn repo_busy(&self, canon: &Canon) -> Option<PaneId> {
        let (root, dirs) = canon;
        self.panes.iter().find_map(|(id, p)| {
            let working = p.hook.as_ref().is_some_and(|h| h.working);
            let cwd = self.pane_cwd(*id)?;
            // Un panel nuevo (o que cambió de carpeta) después de abrir la confirmación: sin resolver.
            let cwd = dirs.get(&cwd).cloned().unwrap_or(cwd);
            (working && cwd.starts_with(root)).then_some(*id)
        })
    }

    fn pane_cwd(&self, id: PaneId) -> Option<PathBuf> {
        self.procs.get(&id).and_then(|x| x.cwd.clone()).or(self.checkpoints.seen.get(&id).map(|s| s.1.clone()))
    }

    /// Resuelve una vez la raíz y las carpetas de los paneles (al abrir la confirmación).
    fn checkpoints_canon(&self, root: &Path) -> Canon {
        let dirs = self.panes.keys().filter_map(|id| self.pane_cwd(*id)).map(|c| (c.clone(), cp::canonical(&c))).collect();
        (cp::canonical(root), dirs)
    }

    /// El panel que bloquea la restauración abierta, si hay uno.
    fn checkpoints_blocker(&self) -> Option<PaneId> {
        self.checkpoints.view.as_ref().and_then(|v| v.canon.as_ref()).and_then(|c| self.repo_busy(c))
    }

    /// La clave y la carpeta de los puntos del panel: las de su último turno, o las de ahora.
    fn checkpoint_target(&self, pane: PaneId) -> Option<(String, PathBuf)> {
        if let Some(seen) = self.checkpoints.seen.get(&pane) {
            return Some(seen.clone());
        }
        let session = self.panes.get(&pane).and_then(|p| p.session_id.as_deref());
        let cwd = self.procs.get(&pane).and_then(|p| p.cwd.clone())?;
        Some((cp::key_for(session, pane), cwd))
    }

    /// Un agente empezó un turno (`UserPromptSubmit`): se guarda el punto en el hilo.
    pub(super) fn checkpoint_turn(&mut self, pane: PaneId, pay: &serde_json::Value) {
        if !self.cfg.checkpoints.enabled {
            return;
        }
        let cwd = pay["cwd"]
            .as_str()
            .filter(|c| !c.is_empty())
            .map(PathBuf::from)
            .or_else(|| self.procs.get(&pane).and_then(|p| p.cwd.clone()));
        let Some(cwd) = cwd else { return };
        let session = pay["session_id"].as_str().or(self.panes.get(&pane).and_then(|p| p.session_id.as_deref()));
        let key = cp::key_for(session, pane);
        let prompt = pay["prompt"].as_str().unwrap_or("").to_string();
        self.checkpoints.seen.insert(pane, (key.clone(), cwd.clone()));
        self.checkpoints_send(Job::Snapshot { pane, cwd, key, prompt });
    }

    /// Abre la lista de puntos del panel `id`.
    pub(super) fn open_checkpoints(&mut self, id: PaneId) {
        let Some((key, cwd)) = self.checkpoint_target(id) else {
            self.toast(tf("checkpoints.error", &[("e", t("checkpoints.no_repo"))]));
            return;
        };
        self.checkpoints.view = Some(CpView {
            pane: id,
            key: key.clone(),
            cwd: cwd.clone(),
            root: None,
            points: None,
            error: None,
            confirm: None,
            canon: None,
            busy: true,
        });
        self.checkpoints_send(Job::List { pane: id, cwd, key });
    }

    fn checkpoints_reload(&mut self) {
        let Some(v) = self.checkpoints.view.as_mut() else { return };
        v.busy = true;
        let job = Job::List { pane: v.pane, cwd: v.cwd.clone(), key: v.key.clone() };
        self.checkpoints_send(job);
    }

    /// Lo que respondió el hilo.
    fn checkpoints_poll(&mut self) {
        let Some(rx) = &self.checkpoints.rx else { return };
        let done: Vec<Done> = rx.try_iter().collect();
        for d in done {
            match d {
                Done::Snapshot(pane, cwd, r) => {
                    match r {
                        Ok(Snap::Skipped(Skip::TooManyFiles(n))) if self.checkpoints.warned.insert(cwd.clone()) => {
                            self.toast(tf("checkpoints.too_big_toast", &[("path", &short_path(&cwd)), ("n", &n.to_string())]));
                        }
                        Err(e) => eprintln!("nictalope: punto de control de {}: {e}", cwd.display()),
                        _ => {}
                    }
                    // Si la lista de ese panel está a la vista, se pone al día.
                    let refresh =
                        self.checkpoints.view.as_ref().is_some_and(|v| v.pane == pane && !v.busy && v.confirm.is_none());
                    if refresh {
                        self.checkpoints_reload();
                    }
                }
                Done::List(pane, r) => {
                    if let Some(v) = self.checkpoints.view.as_mut().filter(|v| v.pane == pane) {
                        v.busy = false;
                        match r {
                            Ok((root, points)) => {
                                v.root = Some(root);
                                v.points = Some(points);
                            }
                            Err(e) => v.error = Some(e),
                        }
                    }
                }
                Done::Preview(pane, r) => {
                    let canon = r.as_ref().ok().map(|p| self.checkpoints_canon(&p.root));
                    if let Some(v) = self.checkpoints.view.as_mut().filter(|v| v.pane == pane) {
                        v.busy = false;
                        match r {
                            Ok(p) => {
                                v.confirm = Some(*p);
                                v.canon = canon;
                            }
                            Err(e) => v.error = Some(e),
                        }
                    }
                }
                Done::Restore(pane, r) => {
                    match r {
                        Ok(r) => {
                            let vars = [
                                ("n", r.n.to_string()),
                                ("w", r.written.to_string()),
                                ("d", r.deleted.to_string()),
                                ("u", r.undo.to_string()),
                            ];
                            let mut vars: Vec<(&str, String)> = vars.to_vec();
                            vars.push(("files", names(&r.drift, 3)));
                            let vars: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
                            let key = if r.drift.is_empty() { "checkpoints.restored" } else { "checkpoints.drift" };
                            self.toast(tf(key, &vars));
                            if let Some(v) = self.checkpoints.view.as_mut() {
                                v.error = None;
                            }
                        }
                        Err(e) => {
                            if let Some(v) = self.checkpoints.view.as_mut() {
                                v.error = Some(e);
                            }
                        }
                    }
                    if let Some(v) = self.checkpoints.view.as_mut().filter(|v| v.pane == pane) {
                        v.confirm = None;
                        v.canon = None;
                    }
                    self.checkpoints_reload();
                }
            }
        }
    }

    pub(super) fn checkpoints_ui(&mut self, ui: &mut egui::Ui) {
        self.checkpoints_poll();
        let Some(v) = self.checkpoints.view.as_ref() else { return };
        if !self.panes.contains_key(&v.pane) {
            self.checkpoints.view = None;
            return;
        }
        self.checkpoints_dev(v.points.is_some(), v.confirm.is_some(), v.busy);
        let Some(v) = self.checkpoints.view.as_ref() else { return };
        let name = self.display_name(v.pane);
        // Solo con la confirmación abierta (canonicaliza las carpetas de los paneles).
        let blocker = self.checkpoints_blocker().map(|id| self.display_name(id));
        let (text, muted, accent, surface) = (self.ui.text, self.ui.muted, self.ui.accent, self.ui.surface);
        let kit = self.kit();
        let (danger, amber, green) = (kit.danger, kit.stuck, kit.ok);
        let enabled = self.cfg.checkpoints.enabled;
        let radius = CornerRadius::same(self.cfg.ui.corner_radius.max(6));
        let mut act = None;
        let frame = self.modal_frame(false);
        egui::Modal::new(Id::unique("checkpoints")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(640.0);
            ui.label(RichText::new(tf("checkpoints.title", &[("agent", &name)])).size(ui_kit::TEXT_HEADING).strong().color(text));
            ui.label(RichText::new(t("checkpoints.subtitle")).size(ui_kit::TEXT_SMALL).color(muted));
            if let Some(root) = &v.root {
                ui.label(
                    RichText::new(tf("checkpoints.repo", &[("path", &short_path(root))])).size(ui_kit::TEXT_TINY).color(muted),
                );
            }
            if !enabled {
                ui.label(RichText::new(t("checkpoints.disabled")).size(ui_kit::TEXT_SMALL).color(amber));
            }
            ui.add_space(8.0);
            let max = (ui.ctx().content_rect().height() - 240.0).max(180.0);
            egui::ScrollArea::vertical().max_height(max).auto_shrink([false, true]).show(ui, |ui| {
                if let Some(p) = &v.confirm {
                    Self::checkpoint_confirm(ui, p, blocker.as_deref(), (text, muted, danger, amber, green));
                    return;
                }
                match &v.points {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new(t("checkpoints.loading")).size(ui_kit::TEXT_SMALL).color(muted));
                        });
                    }
                    Some(points) if points.is_empty() => {
                        ui.label(RichText::new(t("checkpoints.empty")).size(ui_kit::TEXT_SMALL).color(muted));
                    }
                    Some(points) => {
                        for c in points.iter().rev() {
                            egui::Frame::new().fill(surface).corner_radius(radius).inner_margin(Margin::same(8)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(format!("#{}", c.n)).monospace().strong().color(accent));
                                    ui.label(RichText::new(when(c.time)).size(ui_kit::TEXT_SMALL).color(muted));
                                    let title = if let Some(n) = c.label.strip_prefix("restore #") {
                                        RichText::new(tf("checkpoints.undo_label", &[("n", n)])).italics().color(amber)
                                    } else if c.prompt.is_empty() {
                                        RichText::new(t("checkpoints.no_prompt")).italics().color(muted)
                                    } else {
                                        RichText::new(truncate(&c.prompt, 60)).color(text)
                                    };
                                    ui.label(title.size(ui_kit::TEXT_BODY));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let b =
                                            egui::Button::new(RichText::new(t("checkpoints.restore")).size(ui_kit::TEXT_BODY));
                                        if ui.add_enabled(!v.busy, b).clicked() {
                                            act = Some(CpAct::Preview(c.n));
                                        }
                                    });
                                });
                                let files = match &c.files {
                                    None => t("checkpoints.files_now").to_string(),
                                    Some(f) if f.is_empty() => t("checkpoints.no_files_after").to_string(),
                                    Some(f) => {
                                        tf("checkpoints.files_after", &[("n", &f.len().to_string()), ("files", &names(f, 5))])
                                    }
                                };
                                ui.label(RichText::new(files).size(ui_kit::TEXT_TINY).color(muted));
                            });
                            ui.add_space(4.0);
                        }
                    }
                }
            });
            if let Some(e) = &v.error {
                ui.add_space(6.0);
                ui.label(RichText::new(format!("✗ {e}")).size(ui_kit::TEXT_SMALL).color(danger));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if let Some(p) = &v.confirm {
                    let ok = egui::Button::new(
                        RichText::new(t("checkpoints.ok")).size(ui_kit::TEXT_BODY).color(crate::ui_kit::ink_on(danger)),
                    )
                    .fill(danger);
                    if ui.add_enabled(!v.busy && !p.changes.is_empty() && blocker.is_none(), ok).clicked() {
                        act = Some(CpAct::Restore);
                    }
                    if ui
                        .add_enabled(!v.busy, egui::Button::new(RichText::new(t("checkpoints.back")).size(ui_kit::TEXT_BODY)))
                        .clicked()
                    {
                        act = Some(CpAct::Back);
                    }
                } else {
                    if ui.button(RichText::new(t("checkpoints.close")).size(ui_kit::TEXT_BODY)).clicked() {
                        act = Some(CpAct::Close);
                    }
                    if ui
                        .add_enabled(!v.busy, egui::Button::new(RichText::new(t("checkpoints.refresh")).size(ui_kit::TEXT_BODY)))
                        .clicked()
                    {
                        act = Some(CpAct::Refresh);
                    }
                }
                if v.busy {
                    ui.spinner();
                    ui.label(RichText::new(t("checkpoints.working")).size(ui_kit::TEXT_SMALL).color(muted));
                }
            });
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                act = Some(if v.confirm.is_some() { CpAct::Back } else { CpAct::Close });
            }
        });
        match act {
            Some(CpAct::Preview(n)) => {
                if let Some(v) = self.checkpoints.view.as_mut() {
                    v.busy = true;
                    v.error = None;
                    let job = Job::Preview { pane: v.pane, cwd: v.cwd.clone(), key: v.key.clone(), n };
                    self.checkpoints_send(job);
                }
            }
            Some(CpAct::Restore) => {
                if self.checkpoints_blocker().is_none()
                    && let Some(v) = self.checkpoints.view.as_mut()
                    && let Some(p) = v.confirm.clone()
                {
                    v.busy = true;
                    let job = Job::Restore { pane: v.pane, preview: Box::new(p) };
                    self.checkpoints_send(job);
                }
            }
            Some(CpAct::Back) => {
                if let Some(v) = self.checkpoints.view.as_mut() {
                    v.confirm = None;
                    v.canon = None;
                }
            }
            Some(CpAct::Refresh) => self.checkpoints_reload(),
            Some(CpAct::Close) => {
                // Si algo sigue corriendo en el hilo, su respuesta se descarta al llegar.
                self.checkpoints.view = None;
            }
            None => {}
        }
    }

    /// La confirmación: qué archivos cambian, se crean o se borran, y los comandos tal cual.
    fn checkpoint_confirm(
        ui: &mut egui::Ui,
        p: &Preview,
        blocker: Option<&str>,
        colors: (Color32, Color32, Color32, Color32, Color32),
    ) {
        let (text, muted, danger, amber, green) = colors;
        let title = tf("checkpoints.confirm_title", &[("n", &p.target.n.to_string()), ("time", &when(p.target.time))]);
        ui.label(RichText::new(title).size(ui_kit::TEXT_TITLE).strong().color(text));
        if !p.target.prompt.is_empty() {
            ui.label(RichText::new(truncate(&p.target.prompt, 90)).size(ui_kit::TEXT_SMALL).italics().color(muted));
        }
        ui.add_space(6.0);
        if let Some(agent) = blocker {
            let msg = tf("checkpoints.repo_busy", &[("agent", agent)]);
            ui.label(RichText::new(format!("⚠ {msg}")).size(ui_kit::TEXT_SMALL).color(amber));
            ui.add_space(4.0);
        }
        if p.changes.is_empty() {
            ui.label(RichText::new(t("checkpoints.same")).size(ui_kit::TEXT_SMALL).color(muted));
        }
        let groups = [
            (ChangeKind::Modify, "checkpoints.modify", "~", amber),
            (ChangeKind::Create, "checkpoints.create", "+", green),
            (ChangeKind::Delete, "checkpoints.delete", "−", danger),
        ];
        for (kind, key, sign, color) in groups {
            let paths: Vec<&str> = p.changes.iter().filter(|c| c.kind == kind).map(|c| c.path.as_str()).collect();
            if paths.is_empty() {
                continue;
            }
            ui.label(RichText::new(tf(key, &[("n", &p.count(kind).to_string())])).size(ui_kit::TEXT_SMALL).strong().color(color));
            for path in paths.iter().take(SHOWN) {
                ui.label(RichText::new(format!("  {sign} {path}")).monospace().size(ui_kit::TEXT_SMALL).color(text));
            }
            if paths.len() > SHOWN {
                ui.label(RichText::new(format!("  … +{}", paths.len() - SHOWN)).size(ui_kit::TEXT_SMALL).color(muted));
            }
            ui.add_space(4.0);
        }
        if !p.untouched.is_empty() {
            let files = names(&p.untouched, 5);
            ui.label(
                RichText::new(tf("checkpoints.untouched", &[("n", &p.untouched.len().to_string()), ("files", &files)]))
                    .size(ui_kit::TEXT_TINY)
                    .color(muted),
            );
        }
        if !p.changes.is_empty() {
            let note = match p.undo {
                Snap::Created(n) => tf("checkpoints.undo_note", &[("n", &n.to_string())]),
                Snap::Unchanged(n) => tf("checkpoints.undo_note_same", &[("n", &n.to_string())]),
                Snap::Skipped(_) => String::new(),
            };
            ui.label(RichText::new(note).size(ui_kit::TEXT_SMALL).color(muted));
            ui.add_space(4.0);
            egui::CollapsingHeader::new(RichText::new(t("checkpoints.commands")).size(ui_kit::TEXT_SMALL).color(muted))
                .id_salt("checkpoint-cmds")
                .show(ui, |ui| {
                    for line in p.plan_lines() {
                        let color = if line.starts_with('#') { muted } else { text };
                        ui.label(RichText::new(line).monospace().size(ui_kit::TEXT_TINY).color(color));
                    }
                });
        }
    }

    /// Ganchos de demo: `NICTALOPE_DEMO_CHECKPOINT=<n>` pide la vista previa del punto n en cuanto la
    /// lista está lista, y `NICTALOPE_DEMO_CHECKPOINT_CONFIRM=1` la confirma (una vez cada uno).
    fn checkpoints_dev(&mut self, listed: bool, confirming: bool, busy: bool) {
        if busy {
            return;
        }
        if listed
            && !confirming
            && !self.checkpoints.dev_preview
            && let Some(n) = std::env::var("NICTALOPE_DEMO_CHECKPOINT").ok().and_then(|n| n.parse::<u32>().ok())
            && let Some(v) = self.checkpoints.view.as_mut()
        {
            self.checkpoints.dev_preview = true;
            v.busy = true;
            let job = Job::Preview { pane: v.pane, cwd: v.cwd.clone(), key: v.key.clone(), n };
            self.checkpoints_send(job);
        } else if confirming
            && !self.checkpoints.dev_confirm
            && std::env::var_os("NICTALOPE_DEMO_CHECKPOINT_CONFIRM").is_some()
            // Igual que el botón: con un agente trabajando en el repo no se restaura.
            && self.checkpoints_blocker().is_none()
            && let Some(v) = self.checkpoints.view.as_mut()
            && let Some(p) = v.confirm.clone()
        {
            self.checkpoints.dev_confirm = true;
            v.busy = true;
            let job = Job::Restore { pane: v.pane, preview: Box::new(p) };
            self.checkpoints_send(job);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_go_on_their_own_lane() {
        let cwd = PathBuf::from("/r");
        let key = String::from("k");
        assert_eq!(lane(&Job::Snapshot { pane: 1, cwd: cwd.clone(), key: key.clone(), prompt: String::new() }), Lane::Save);
        assert_eq!(lane(&Job::List { pane: 1, cwd: cwd.clone(), key: key.clone() }), Lane::View);
        assert_eq!(lane(&Job::Preview { pane: 1, cwd, key, n: 1 }), Lane::View);
    }

    /// Una vista previa lenta (aquí: el hilo de la ventana ocupado con un repo que no existe, en cola
    /// detrás de muchas) no demora un guardado: su respuesta llega primero.
    #[test]
    fn a_save_does_not_wait_behind_the_view_queue() {
        let ((save, view), rx) = workers(egui::Context::default(), Arc::default());
        let cfg = CheckpointsConfig::default();
        let nowhere = std::env::temp_dir().join(format!("nictalope-cp-lanes-{}", std::process::id()));
        for n in 0..40 {
            let job = Job::Preview { pane: 2, cwd: nowhere.clone(), key: "k".into(), n };
            view.send((job, cfg.clone())).unwrap();
        }
        let job = Job::Snapshot { pane: 1, cwd: nowhere.clone(), key: "k".into(), prompt: String::new() };
        save.send((job, cfg)).unwrap();
        let mut before = 0;
        loop {
            match rx.recv_timeout(Duration::from_secs(60)).unwrap() {
                Done::Snapshot(..) => break,
                _ => before += 1,
            }
        }
        assert!(before < 40, "el guardado esperó a toda la cola de la ventana");
    }
}
