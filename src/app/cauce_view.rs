//! Cerrar una tarea de cauce desde el menú «◆ cauce» del sidebar: el formulario con la evidencia que
//! pide `ops done` (con `tests` y `commit` precargados), su revisión antes de correrlo y el rechazo de
//! `ops` a la vista sin cerrar el formulario.

use super::*;
use crate::cauce::{self, DoneFields, Problem};

/// Campo → (texto de la etiqueta, pista del placeholder), en el orden del archivo de `--fields`.
const FIELDS: [(&str, &str, &str); 7] = [
    ("done", "cauce.f_done", "cauce.h_done"),
    ("qa", "cauce.f_qa", "cauce.h_qa"),
    ("tests", "cauce.f_tests", "cauce.h_tests"),
    ("decisions", "cauce.f_decisions", "cauce.h_decisions"),
    ("commit", "cauce.f_commit", "cauce.h_commit"),
    ("review", "cauce.f_review", "cauce.h_review"),
    ("critique", "cauce.f_critique", "cauce.h_critique"),
];

/// El formulario abierto (un solo campo en `App`).
pub(super) struct DoneForm {
    root: PathBuf,
    task: String,
    runner: String,
    /// Los criterios que cita la tarea, con su texto de la épica.
    criteria: Vec<(String, String)>,
    fields: DoneFields,
    /// Lo que la revisión local encontró al intentar cerrar.
    problems: Vec<Problem>,
    /// El rechazo de `ops done`, tal cual lo explica.
    error: Option<String>,
    focus: bool,
    demo_filled: bool,
    /// `ops done` corriendo en un hilo (tarda unos segundos: después de escribir corre `check`).
    running: Option<Receiver<Result<String, String>>>,
}

impl App {
    /// Abre la acción de cauce pedida: cerrar abre el formulario; tomar, soltar y el worktree, la
    /// confirmación de siempre.
    pub(super) fn open_cauce(&mut self, root: PathBuf, op: cauce::Op, task: String, runner: String) {
        if op != cauce::Op::Done {
            self.confirm = Some(Confirm::Cauce { root, op, task, runner });
            return;
        }
        let repo = self
            .procs
            .values()
            .filter_map(|p| p.cauce.as_ref())
            .find(|c| c.root == root)
            .map(|c| c.repo.clone())
            .or_else(|| self.focused_cwd().and_then(|cwd| cauce::find_root(&cwd)).filter(|(r, _)| *r == root).map(|(_, p)| p))
            .unwrap_or_else(|| root.clone());
        let criteria = cauce::criteria_for(&root, &task);
        let fields = DoneFields {
            tests: cauce::tests_template(&criteria),
            commit: cauce::last_commit(&repo, &task).unwrap_or_default(),
            ..Default::default()
        };
        self.cauce_done = Some(DoneForm {
            root,
            task,
            runner,
            criteria,
            fields,
            problems: Vec::new(),
            error: None,
            focus: true,
            demo_filled: false,
            running: None,
        });
    }

    fn problem_text(p: &Problem) -> String {
        match p {
            Problem::Missing(k) => tf("cauce.p_missing", &[("f", k)]),
            Problem::Untraced(id) => tf("cauce.p_untraced", &[("c", id)]),
            Problem::BadTrace(line) => tf("cauce.p_trace", &[("t", line)]),
            Problem::Commit => t("cauce.p_commit").into(),
            Problem::NoResult => t("cauce.p_result").into(),
        }
    }

    pub(super) fn cauce_done_ui(&mut self, ui: &mut egui::Ui) {
        let Some(mut f) = self.cauce_done.take() else { return };
        // La respuesta de `ops done`: si cerró, se va el formulario; si no, su mensaje queda a la vista.
        if let Some(rx) = &f.running {
            match rx.try_recv() {
                Ok(Ok(_)) => {
                    self.toast(tf("cauce.closed", &[("task", &f.task)]));
                    return;
                }
                Ok(Err(e)) => {
                    f.error = Some(e);
                    f.running = None;
                }
                Err(mpsc::TryRecvError::Empty) => ui.ctx().request_repaint_after(Duration::from_millis(100)),
                Err(mpsc::TryRecvError::Disconnected) => f.running = None,
            }
        }
        let busy = f.running.is_some();
        let mut submit = false;
        let mut cancel = false;
        let frame = self.modal_frame(false);
        let (text, muted, accent) = (self.ui.text, self.ui.muted, self.ui.accent);
        let danger = Color32::from_rgb(255, 120, 120);
        egui::Modal::new(Id::unique("cauce-done")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(600.0);
            ui.label(RichText::new(tf("cauce.close_title", &[("task", &f.task)])).size(15.0).strong().color(text));
            ui.label(RichText::new(tf("cauce.close_body", &[("runner", &f.runner)])).size(11.5).color(muted));
            ui.add_space(8.0);
            let focus = std::mem::take(&mut f.focus);
            let max = (ui.ctx().content_rect().height() - 260.0).max(200.0);
            egui::ScrollArea::vertical().max_height(max).auto_shrink([false, true]).show(ui, |ui| {
                for (i, (key, label, hint)) in FIELDS.iter().enumerate() {
                    let flagged = f.problems.iter().any(|p| match p {
                        Problem::Missing(k) => k == key,
                        Problem::Untraced(_) | Problem::BadTrace(_) => *key == "tests",
                        Problem::Commit => *key == "commit",
                        Problem::NoResult => *key == "done" || *key == "qa",
                    });
                    let color = if flagged { danger } else { muted };
                    ui.label(RichText::new(format!("{key} · {}", t(label))).size(11.0).color(color));
                    if *key == "tests" {
                        for (id, what) in &f.criteria {
                            let what = if what.is_empty() { String::new() } else { format!(" — {what}") };
                            ui.label(RichText::new(format!("{id}{what}")).size(10.5).color(muted));
                        }
                    }
                    let rows = match *key {
                        "tests" => f.criteria.len().max(2),
                        "done" | "qa" => 2,
                        _ => 1,
                    };
                    let value = f.fields.get_mut(key);
                    let edit = if rows > 1 {
                        egui::TextEdit::multiline(value).desired_rows(rows)
                    } else {
                        egui::TextEdit::singleline(value)
                    };
                    // La pista en cursiva y apagada: es un ejemplo, no un valor ya escrito.
                    let hint = RichText::new(t(hint)).italics().color(muted.gamma_multiply(0.6));
                    let r = ui.add(edit.hint_text(hint).desired_width(f32::INFINITY));
                    if focus && i == 0 {
                        r.request_focus();
                    }
                    ui.add_space(4.0);
                }
            });
            if !f.problems.is_empty() || f.error.is_some() {
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(danger.gamma_multiply(0.12))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for p in &f.problems {
                            ui.label(RichText::new(format!("✗ {}", Self::problem_text(p))).size(11.5).color(danger));
                        }
                        if let Some(e) = &f.error {
                            ui.label(RichText::new(t("cauce.rejected")).size(11.0).color(danger));
                            ui.label(RichText::new(e).monospace().size(11.0).color(text));
                        }
                    });
            }
            ui.add_space(8.0);
            ui.label(RichText::new(t("cauce.close_hint")).size(10.5).color(muted));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let btn = egui::Button::new(RichText::new(t("cauce.close_ok")).size(12.0).color(self.ui.bg)).fill(accent);
                // ⌘↩ cierra la tarea: Enter solo es un salto de línea en los campos de varias líneas.
                let enter = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Enter));
                if (ui.add_enabled(!busy, btn).clicked() || enter) && !busy {
                    submit = true;
                }
                if ui.add_enabled(!busy, egui::Button::new(RichText::new(t("common.cancel")).size(12.0))).clicked() {
                    cancel = true;
                }
                if busy {
                    ui.spinner();
                    ui.label(RichText::new(t("cauce.closing")).size(11.0).color(muted));
                }
            });
            // Solo Esc o Cancelar lo cierran: un clic afuera no tira la evidencia escrita.
            if !busy && ui.input(|i| i.key_pressed(Key::Escape)) {
                cancel = true;
            }
        });
        if cancel {
            return;
        }
        if submit {
            let cited: Vec<String> = f.criteria.iter().map(|(id, _)| id.clone()).collect();
            f.problems = cauce::check_fields(&f.fields, &cited);
            f.error = None;
            if f.problems.is_empty() {
                let (tx, rx) = mpsc::channel();
                let (root, task, runner, fields) = (f.root.clone(), f.task.clone(), f.runner.clone(), f.fields.clone());
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let _ = tx.send(cauce::done(&root, &task, &runner, &fields));
                    ctx.request_repaint();
                });
                f.running = Some(rx);
            }
        }
        self.cauce_done = Some(f);
    }

    /// Ganchos de demo: `NICTALOPE_DEMO_CAUCE_FIELDS='done=…|qa=…|tests=C1 → x|…'` llena el formulario
    /// abierto (`\n` = salto de línea), como si se hubiera escrito; ⌘↩ (`NICTALOPE_DEMO_INPUT`) lo envía.
    pub(super) fn dev_cauce(&mut self) {
        let Some(f) = self.cauce_done.as_mut() else { return };
        if f.demo_filled {
            return;
        }
        f.demo_filled = true;
        let Ok(spec) = std::env::var("NICTALOPE_DEMO_CAUCE_FIELDS") else { return };
        for part in spec.split('|') {
            if let Some((k, v)) = part.split_once('=')
                && cauce::DONE_KEYS.contains(&k.trim())
            {
                *f.fields.get_mut(k.trim()) = v.replace("\\n", "\n");
            }
        }
    }
}

/// Gancho de demo: `NICTALOPE_DEMO_CLICKS='ms:x:y,ms:x:y'` hace clics reales (en puntos de la ventana)
/// a esos milisegundos del arranque. Van por la entrada cruda, antes del cuadro, para que los vean los
/// botones y menús de egui (los de `NICTALOPE_DEMO_INPUT` llegan tarde para eso).
pub(super) fn dev_clicks(ctx: &egui::Context, raw: &mut egui::RawInput) {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};
    type Clicks = (Instant, Vec<(u64, egui::Pos2)>);
    static CLICKS: OnceLock<Clicks> = OnceLock::new();
    static STEP: AtomicUsize = AtomicUsize::new(0);
    let (start, clicks) = CLICKS.get_or_init(|| {
        let spec = std::env::var("NICTALOPE_DEMO_CLICKS").unwrap_or_default();
        let clicks = spec
            .split(',')
            .filter_map(|c| {
                let mut it = c.split(':').map(str::trim);
                Some((it.next()?.parse().ok()?, egui::pos2(it.next()?.parse().ok()?, it.next()?.parse().ok()?)))
            })
            .collect();
        (Instant::now(), clicks)
    });
    let step = STEP.load(Ordering::Relaxed);
    let Some((ms, pos)) = clicks.get(step / 3) else { return };
    ctx.request_repaint_after(Duration::from_millis(50));
    if start.elapsed() < Duration::from_millis(*ms) {
        return;
    }
    // Un paso por cuadro: mover, apretar y soltar, como un clic de verdad.
    raw.events.push(match step % 3 {
        0 => egui::Event::PointerMoved(*pos),
        phase => egui::Event::PointerButton {
            pos: *pos,
            button: egui::PointerButton::Primary,
            pressed: phase == 1,
            modifiers: Default::default(),
        },
    });
    STEP.store(step + 1, Ordering::Relaxed);
}
