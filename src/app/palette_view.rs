//! Paleta de comandos, modales de confirmación y vista previa de temas.

use super::*;

impl App {
    /// Barra de búsqueda: arma los resultados y ejecuta lo que se elija.
    pub(super) fn show_palette(&mut self, ui: &mut egui::Ui) {
        if !self.palette.visible(ui.ctx()) {
            return;
        }
        let mut items = Vec::new();
        let rec_key = if self.focused_id().is_some_and(|id| self.is_recording(id)) { "act.record_stop" } else { "act.record" };
        let actions: [(Action, &'static str); 31] = [
            (Action::Search, "act.search"),
            (Action::QuickSelect, "act.quick_select"),
            (Action::Review, "act.review"),
            (Action::Ship, "act.ship"),
            (Action::PrFeedback, "act.pr_feedback"),
            (Action::Compose, "act.compose"),
            (Action::Reader, "act.reader"),
            (Action::SendToClaude, "act.send_to_claude"),
            (Action::Record, rec_key),
            (Action::Share, "act.share"),
            (Action::Week, "act.week"),
            (Action::RemoteControl, "act.remote_control"),
            (Action::Metrics, "act.metrics"),
            (Action::NewTab, "act.new_tab"),
            (Action::NewClaude, "act.new_claude"),
            (Action::SplitRight, "act.split_right"),
            (Action::SplitDown, "act.split_down"),
            (Action::ClosePane, "act.close_pane"),
            (Action::ToggleSidebar, "act.toggle_sidebar"),
            (Action::ToggleRail, "act.toggle_rail"),
            (Action::NextTheme, "act.next_theme"),
            (Action::FontBigger, "act.font_bigger"),
            (Action::FontSmaller, "act.font_smaller"),
            (Action::FontReset, "act.font_reset"),
            (Action::Clear, "act.clear"),
            (Action::OpenConfig, "act.open_config"),
            (Action::PrevPrompt, "act.prev_prompt"),
            (Action::NextPrompt, "act.next_prompt"),
            (Action::CopyLastOutput, "act.copy_last_output"),
            (Action::Flight, "act.flight"),
            (Action::Checkpoints, "act.checkpoints"),
        ];
        for (a, key) in actions {
            items.push(Item { choice: Choice::Action(a), title: t(key).into(), detail: String::new(), cat: "cat.action" });
        }
        for (a, key) in [(Action::Broadcast, "act.broadcast"), (Action::ProjectLayout, "act.project_layout")] {
            items.push(Item { choice: Choice::Action(a), title: t(key).into(), detail: String::new(), cat: "cat.action" });
        }
        if self.cfg.tasks.enabled {
            let (a, key) = (Action::NewTask, "act.new_task");
            items.push(Item { choice: Choice::Action(a), title: t(key).into(), detail: String::new(), cat: "cat.action" });
        }
        for (a, key) in [
            (Action::Attempts, "act.attempts"),
            (Action::CompareAttempts, "act.compare_attempts"),
            (Action::SweepAttempts, "act.sweep_attempts"),
        ] {
            items.push(Item { choice: Choice::Action(a), title: t(key).into(), detail: String::new(), cat: "cat.action" });
        }
        let (a, key) = (Action::RevealSecrets, "act.reveal_secrets");
        items.push(Item { choice: Choice::Action(a), title: t(key).into(), detail: String::new(), cat: "cat.action" });
        let (a, key) = (Action::Settings, "act.settings");
        items.push(Item { choice: Choice::Action(a), title: t(key).into(), detail: String::new(), cat: "cat.action" });
        self.distribution_items(&mut items);
        items.push(Item {
            choice: Choice::Action(Action::QuickTerminal),
            title: t("act.quick_terminal").into(),
            detail: String::new(),
            cat: "cat.action",
        });
        for (a, key) in [
            (Action::Schedule, "act.schedule"),
            (Action::Awake, "act.awake"),
            (Action::Browser, "act.browser"),
            (Action::DesignPick, "act.design_pick"),
            (Action::Notes, "act.notes"),
            (Action::SystemMetrics, "act.system_metrics"),
            (Action::Remote, "act.remote"),
            (Action::Voice, "act.voice"),
            (Action::CheckUpdates, "act.check_updates"),
        ] {
            items.push(Item { choice: Choice::Action(a), title: t(key).into(), detail: String::new(), cat: "cat.action" });
        }
        items.extend(notes_view::palette_items(&self.cfg, self.focused_cwd().as_deref()));
        items.push(Item {
            choice: Choice::Welcome,
            title: t("act.show_welcome").into(),
            detail: String::new(),
            cat: "cat.action",
        });
        // Sesiones abiertas.
        for tab in &self.tabs {
            for id in leaves(&tab.root) {
                let proc = self.procs.get(&id);
                let where_ = proc.and_then(|x| x.cwd.as_ref()).map(|c| short_path(c)).unwrap_or_default();
                let agent = proc.and_then(|x| x.agent).unwrap_or("");
                items.push(Item {
                    choice: Choice::Session(id),
                    title: self.display_name(id),
                    detail: format!("{agent} {where_}").trim().to_string(),
                    cat: "cat.session",
                });
            }
        }
        // Lanzadores (con cada perfil, si hay).
        for l in &self.cfg.launchers {
            if self.cfg.profiles.is_empty() {
                items.push(Item {
                    choice: Choice::Launch { command: l.command.clone(), profile: None },
                    title: l.name.clone(),
                    detail: l.command.clone(),
                    cat: "cat.launch",
                });
            }
            for p in &self.cfg.profiles {
                items.push(Item {
                    choice: Choice::Launch { command: l.command.clone(), profile: Some(p.name.clone()) },
                    title: format!("{} · {}", l.name, p.name),
                    detail: l.command.clone(),
                    cat: "cat.launch",
                });
            }
        }
        self.workflow_items(&mut items);
        if self.focused_id().and_then(|id| self.procs.get(&id)).and_then(|p| p.cauce.as_ref()).is_some() {
            for (cmd, key) in [("/onboard", "cauce.onboard"), ("/flow", "cauce.flow"), ("/autobuild", "cauce.autobuild")] {
                items.push(Item { choice: Choice::Cauce(cmd), title: cmd.into(), detail: t(key).into(), cat: "cat.cauce" });
            }
        }
        // MCP y secretos.
        items.push(Item { choice: Choice::OpenMcp, title: t("act.open_mcp").into(), detail: String::new(), cat: "cat.action" });
        items.push(Item { choice: Choice::AgySync, title: t("act.agy_sync").into(), detail: String::new(), cat: "cat.action" });
        items.push(Item {
            choice: Choice::NewSecret,
            title: t("act.new_secret").into(),
            detail: String::new(),
            cat: "cat.action",
        });
        for s in &self.mcp {
            let agents = if s.agents.is_empty() { "claude, codex, agy".to_string() } else { s.agents.join(", ") };
            items.push(Item { choice: Choice::OpenMcp, title: s.name.clone(), detail: agents, cat: "cat.mcp" });
        }
        items.extend(self.plugin_items());
        for s in crate::secrets::list() {
            items.push(Item {
                choice: Choice::Secret(s.name.clone()),
                title: s.name.clone(),
                detail: if s.note.is_empty() { tf("secret.use", &[("name", &s.name)]) } else { s.note.clone() },
                cat: "cat.secret",
            });
        }
        let current_theme = self.cfg.theme.as_deref().unwrap_or("nictalope");
        for th in themes::PRESETS {
            let detail = if *th == current_theme { "✓".to_string() } else { String::new() };
            items.push(Item { choice: Choice::Theme(th.to_string()), title: th.to_string(), detail, cat: "cat.theme" });
        }
        let pets = self.pet_names();
        for p in pet::BUILTIN.iter().map(|s| s.to_string()).chain(self.cfg.pet.custom.iter().map(|c| c.name.clone())) {
            let detail = if pets.contains(&p) { "✓".to_string() } else { String::new() };
            items.push(Item { choice: Choice::Pet(p.clone()), title: p, detail, cat: "cat.pet" });
        }
        items.push(Item { choice: Choice::PetOff, title: t("act.pet_off").into(), detail: String::new(), cat: "cat.pet" });
        for l in Lang::ALL {
            let detail = if i18n::current() == l { "✓".to_string() } else { String::new() };
            items.push(Item { choice: Choice::Lang(l), title: l.native_name().into(), detail, cat: "cat.lang" });
        }
        // Archivos de la carpeta del panel (solo cuando se escribe algo).
        let (mode, needle) = self.palette.mode();
        if (mode == Some('/') || (mode.is_none() && needle.len() >= 2))
            && let Some(cwd) = self.focused_cwd()
        {
            for f in self.palette.files(&cwd) {
                let rel = f.strip_prefix(&cwd).unwrap_or(&f).to_string_lossy().into_owned();
                items.push(Item { choice: Choice::File(f), title: rel, detail: short_path(&cwd), cat: "cat.file" });
            }
        }

        let colors = crate::palette::Colors {
            bg: self.ui.bg,
            surface: self.ui.surface,
            text: self.ui.text,
            muted: self.ui.muted,
            accent: self.ui.accent,
        };
        let Some((choice, alt)) = self.palette.show(ui.ctx(), items, &colors) else { return };
        match choice {
            Choice::Action(a) => self.run_action(a),
            Choice::Welcome => self.welcomed = false,
            Choice::Session(id) => self.focus_pane(id),
            Choice::Launch { command, profile } => self.new_tab_with(Some(&command), profile),
            Choice::Theme(name) => self.set_theme(&name),
            Choice::Distribution(id) => self.apply_distribution(id),
            Choice::Pet(name) => {
                let _ = self.toggle_pet(&name);
            }
            Choice::PetOff => {
                let _ = self.set_pets(Vec::new());
            }
            Choice::Lang(l) => self.set_language(l),
            // Las claves se guardan en Ajustes › Claves (el valor no queda en memoria ni en el borrador).
            Choice::NewSecret => self.open_settings(settings_view::Section::Keys),
            Choice::Secret(name) => {
                if alt {
                    self.confirm = Some(Confirm::DeleteSecret(name));
                } else {
                    self.ctx.copy_text(format!("secret:{name}"));
                    self.toast(tf("secret.copied", &[("name", &name)]));
                }
            }
            Choice::OpenMcp => {
                let _ = crate::mcp::load();
                platform::open_text(&crate::mcp::path());
            }
            Choice::AgySync => self.confirm = Some(Confirm::AgySync),
            Choice::Plugin(pick) => self.plugin_pick(pick),
            // ⌘⏎ abre el archivo del flujo para editarlo.
            Choice::Workflow(w) if alt => platform::open_text(&w.path),
            Choice::Workflow(w) => self.start_workflow(*w),
            Choice::SaveWorkflow => self.open_save_workflow(),
            Choice::OpenWorkflows => self.open_workflows_dir(),
            Choice::NoteOpen(path) => {
                if alt {
                    platform::open_text(&path);
                } else {
                    self.with_features(|fs, cx| fs.notes.open(cx, Some(path)));
                }
            }
            Choice::NoteNew(project) => self.with_features(|fs, cx| fs.notes.start_new(cx, project)),
            Choice::Cauce(cmd) => {
                let repo =
                    self.focused_id().and_then(|id| self.procs.get(&id)).and_then(|p| p.cauce.as_ref()).map(|c| c.repo.clone());
                self.new_tab_in(repo, Some(&format!("claude \"{cmd}\"")), None);
            }
            Choice::File(path) => {
                if alt {
                    platform::open(&path.to_string_lossy());
                } else if let Some(id) = self.focused_id() {
                    // Claude menciona archivos con @ruta; en un shell va la ruta entre comillas.
                    let cwd = self.focused_cwd();
                    let rel =
                        cwd.as_ref().and_then(|c| path.strip_prefix(c).ok()).map(|p| p.to_path_buf()).unwrap_or(path.clone());
                    let is_claude = self.procs.get(&id).and_then(|p| p.agent) == Some("claude");
                    let text = if is_claude {
                        format!("@{} ", rel.to_string_lossy())
                    } else {
                        format!("'{}' ", rel.to_string_lossy().replace('\'', "'\\''"))
                    };
                    if let Some(p) = self.panes.get_mut(&id) {
                        p.write(text.into_bytes());
                    }
                    self.ctx.memory_mut(|m| m.request_focus(Id::unique(TERM_ID)));
                }
            }
        }
    }

    pub(super) fn modal_frame(&self, danger: bool) -> egui::Frame {
        self.kit().modal_frame(danger)
    }

    /// Confirmaciones: borrar un secreto o escribir en la config global de agy.
    pub(super) fn confirm_modal(&mut self, ui: &mut egui::Ui) {
        self.poll_confirm_jobs();
        let Some(c) = self.confirm.take() else { return };
        let agy_cmds = matches!(c, Confirm::AgySync).then(|| crate::mcp::agy_sync_commands(&self.mcp, None));
        let (title, body, ok, danger) = match &c {
            Confirm::DeleteSecret(name) => {
                (tf("secret.delete_title", &[("name", name)]), t("secret.delete_body").to_string(), t("common.delete"), true)
            }
            Confirm::AgySync => {
                let cmds = agy_cmds.as_deref().unwrap_or_default();
                if cmds.is_empty() {
                    self.toast(t("agy.none"));
                    return;
                }
                let names = cmds.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ");
                (tf("agy.title", &[("n", &cmds.len().to_string())]), tf("agy.body", &[("names", &names)]), t("agy.ok"), false)
            }
            Confirm::Cauce { op, task, runner, .. } => {
                let args = [("task", task.as_str()), ("runner", runner.as_str())];
                match op {
                    crate::cauce::Op::Claim => {
                        (tf("cauce.claim_title", &args), tf("cauce.claim_body", &args), t("cauce.claim"), false)
                    }
                    crate::cauce::Op::Release => {
                        (tf("cauce.release_title", &args), tf("cauce.release_body", &args), t("cauce.release"), true)
                    }
                    crate::cauce::Op::Worktree => {
                        (tf("cauce.worktree_title", &args), tf("cauce.worktree_body", &args), t("cauce.worktree"), false)
                    }
                    // Cerrar va por su formulario (`open_cauce`); no llega a esta confirmación.
                    crate::cauce::Op::Done => (tf("cauce.close_title", &args), String::new(), t("cauce.close_ok"), false),
                }
            }
        };
        let kit = self.kit();
        let resp = kit.modal(ui.ctx(), Id::unique("confirm-dialog"), danger, 420.0, &title, &body, |ui| {
            ui.add_space(10.0);
            kit.modal_actions(ui, ok, danger)
        });
        let mut choice = resp.inner;
        if resp.should_close() && choice.is_none() {
            choice = Some(false);
        }
        match choice {
            Some(true) => match c {
                Confirm::DeleteSecret(name) => {
                    let _ = crate::secrets::delete(&name);
                }
                // `cauce` and `agy` are CLIs that can take seconds: they run off the UI thread and
                // `poll_confirm_jobs` reports when they end.
                Confirm::Cauce { root, op, task, runner } => {
                    let job = Job::spawn("nictalope-cauce-act", &self.ctx, move || {
                        let res = crate::cauce::act(&root, op, &task, &runner);
                        ConfirmDone::Cauce { op, task, res }
                    });
                    self.confirm_jobs.push(job);
                }
                Confirm::AgySync => {
                    let cmds = agy_cmds.unwrap_or_default();
                    let job = Job::spawn("nictalope-agy-sync", &self.ctx, move || {
                        let mut failed = Vec::new();
                        for (name, args) in &cmds {
                            let ok = std::process::Command::new("agy").args(args).status().map(|s| s.success()).unwrap_or(false);
                            if !ok {
                                failed.push(name.clone());
                            }
                        }
                        ConfirmDone::Agy { n: cmds.len(), failed }
                    });
                    self.confirm_jobs.push(job);
                }
            },
            Some(false) => {}
            None => self.confirm = Some(c),
        }
    }

    /// What the confirmed cauce and agy actions answered, as toasts (and the worktree's tab).
    fn poll_confirm_jobs(&mut self) {
        let mut done = Vec::new();
        self.confirm_jobs.retain(|j| match j.poll() {
            Poll::Running => true,
            Poll::Done(d) => {
                done.push(d);
                false
            }
            Poll::Lost => false,
        });
        for d in done {
            match d {
                ConfirmDone::Cauce { op, task, res } => match res {
                    Ok(path) if op == crate::cauce::Op::Worktree => {
                        self.new_tab_in(Some(PathBuf::from(path)), None, None);
                        self.toast(tf("cauce.worktree_done", &[("task", &task)]));
                    }
                    Ok(_) => self.toast(tf("cauce.done", &[("task", &task)])),
                    Err(e) => self.toast(tf("cauce.failed", &[("e", &e)])),
                },
                ConfirmDone::Agy { n, failed } if failed.is_empty() => self.toast(tf("agy.done", &[("n", &n.to_string())])),
                ConfirmDone::Agy { failed, .. } => self.toast(tf("agy.failed", &[("names", &failed.join(", "))])),
            }
        }
    }

    pub(super) fn preview_theme(&mut self, name: Option<String>) {
        if self.theme_preview == name {
            return;
        }
        self.theme_preview = name;
        self.reload_config();
    }
}

/// What a confirmed action that ran off the UI thread answered.
pub(super) enum ConfirmDone {
    Cauce { op: crate::cauce::Op, task: String, res: Result<String, String> },
    Agy { n: usize, failed: Vec<String> },
}
