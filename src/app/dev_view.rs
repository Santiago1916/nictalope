//! Hooks de automatización, inyección de entrada y capturas de demostración.

use super::*;

impl App {
    /// NICTALOPE_DEMO_INPUT="shift+enter,ctrl+c,escape,a,click:3:1" a los NICTALOPE_DEMO_INPUT_MS:
    /// eventos de teclado y ratón como si vinieran del sistema (prueban todo el camino, no solo los bytes).
    pub(super) fn dev_inject(&mut self, ui: &egui::Ui) {
        if !has_demo_env() {
            return;
        }
        let Some(started) = self.dev.started else { return };
        let ms = |var: &str, default: u64| std::env::var(var).ok().and_then(|v| v.parse().ok()).unwrap_or(default);
        // A second batch (`NICTALOPE_DEMO_INPUT2` at `NICTALOPE_DEMO_INPUT2_MS`) for what needs two
        // frames apart, like opening a menu and then hovering one of its entries.
        let spec = if !self.dev.injected && started.elapsed() >= Duration::from_millis(ms("NICTALOPE_DEMO_INPUT_MS", 4000)) {
            self.dev.injected = true;
            std::env::var("NICTALOPE_DEMO_INPUT")
        } else if self.dev.injected
            && !self.dev.injected2
            && started.elapsed() >= Duration::from_millis(ms("NICTALOPE_DEMO_INPUT2_MS", 5000))
        {
            self.dev.injected2 = true;
            std::env::var("NICTALOPE_DEMO_INPUT2")
        } else {
            return;
        };
        let Ok(spec) = spec else { return };
        let inner = self.last_area.shrink(self.cfg.window.padding);
        let mut events = Vec::new();
        for item in spec.split(',') {
            if let Some(rest) = item.strip_prefix("click:") {
                let mut it = rest.split(':').filter_map(|n| n.parse::<f32>().ok());
                let (Some(col), Some(row)) = (it.next(), it.next()) else { continue };
                let pos = inner.min + vec2((col + 0.5) * self.cell.x, (row + 0.5) * self.cell.y);
                events.push(egui::Event::PointerMoved(pos));
                for pressed in [true, false] {
                    events.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                }
                continue;
            }
            // `hover:X:Y` y `at:X:Y`: mover el puntero (o hacer clic) en puntos de la ventana (p. ej. el sidebar).
            if let Some((kind, rest)) = item.split_once(':').filter(|(k, _)| matches!(*k, "hover" | "at")) {
                let mut it = rest.split(':').filter_map(|n| n.parse::<f32>().ok());
                let (Some(x), Some(y)) = (it.next(), it.next()) else { continue };
                let pos = egui::pos2(x, y);
                self.dev.raw.push(egui::Event::PointerMoved(pos));
                for pressed in [true, false].into_iter().filter(|_| kind == "at") {
                    self.dev.raw.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                }
                continue;
            }
            let mut m = egui::Modifiers::default();
            let mut key = None;
            for part in item.split('+') {
                match part {
                    "shift" => m.shift = true,
                    "ctrl" => m.ctrl = true,
                    "alt" => m.alt = true,
                    "cmd" => {
                        m.command = true;
                        m.mac_cmd = IS_MAC;
                        m.ctrl |= !IS_MAC;
                    }
                    k => key = crate::keys::parse_key_name(k),
                }
            }
            if let Some(key) = key {
                events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: m });
                if item.len() == 1 {
                    events.push(egui::Event::Text(item.to_string()));
                }
            }
        }
        ui.ctx().input_mut(|i| i.events.extend(events));
        if !self.dev.raw.is_empty() {
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn dev_hooks(&mut self) {
        if !has_demo_env() {
            return;
        }
        let started = *self.dev.started.get_or_insert_with(Instant::now);
        let t = started.elapsed();
        self.dev_orchestrate(t);
        self.dev_attempts(t);
        self.dev_sidebar(t);
        self.dev_rail(t);
        self.dev_cauce();
        self.dev_stuck(t);
        self.dev_budget(t);
        self.dev_verify(t);
        self.dev_browser(t);
        let ms = |k: &str, d: u64| Duration::from_millis(std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d));
        // NICTALOPE_DEMO_APPROVE=allow|session|deny: responde el primer pedido de permiso pasado
        // NICTALOPE_DEMO_APPROVE_MS (para probar la bandeja sin hacer clic).
        if let Ok(decision) = std::env::var("NICTALOPE_DEMO_APPROVE")
            && !self.approvals.is_empty()
            && t > ms("NICTALOPE_DEMO_APPROVE_MS", 15000)
        {
            self.answer_approval(0, &decision);
        }
        self.ide_dev_hooks(t);
        self.secrets_dev_hooks(t);
        self.settings_dev_hooks(t);
        self.welcome_dev_hooks(t);
        // NICTALOPE_DEMO_PALETTE="texto": abre la barra de búsqueda con esa consulta.
        if !self.dev.palette && t > Duration::from_millis(1200) {
            self.dev.palette = true;
            if let Ok(q) = std::env::var("NICTALOPE_DEMO_PALETTE") {
                self.palette.toggle();
                self.palette.query = q;
            }
        }
        // NICTALOPE_DEMO_ARRANGE=1: abre una segunda pestaña y la pone en vista dividida con la primera.
        if !self.dev.arranged && t > Duration::from_millis(800) && std::env::var_os("NICTALOPE_DEMO_ARRANGE").is_some() {
            self.dev.arranged = true;
            let second = std::env::var("NICTALOPE_DEMO_SECOND")
                .unwrap_or_else(|_| "echo 'pestaña 2: llegó arrastrada a la vista dividida'".into());
            let cwd = std::env::var_os("NICTALOPE_CWD").map(PathBuf::from);
            self.new_tab_in(cwd, Some(&second), None);
            self.active = 0;
            self.apply_arrange(Arrange::Attach(DragItem::Tab(1), Zone::Right));
            // El foco vuelve al primer panel (donde se teclea la demo).
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.focused = leaves(&tab.root)[0];
            }
        }
        // NICTALOPE_KEYS: teclas crudas antes del texto (\\e = Esc, \\r = Enter), p. ej. para aceptar un diálogo.
        if !self.dev.keys_sent && t > ms("NICTALOPE_KEYS_MS", 6000) {
            self.dev.keys_sent = true;
            if let Ok(k) = std::env::var("NICTALOPE_KEYS")
                && let Some(p) = self.focused_id().and_then(|id| self.panes.get_mut(&id))
            {
                p.write(k.replace("\\e", "\x1b").replace("\\r", "\r").into_bytes());
            }
        }
        if !self.dev.typed && t > ms("NICTALOPE_TYPE_DELAY_MS", 1500) {
            self.dev.typed = true;
            if let Ok(text) = std::env::var("NICTALOPE_TYPE")
                && let Some(p) = self.focused_id().and_then(|id| self.panes.get_mut(&id))
            {
                // Un Enter final se manda aparte: las TUIs toman un texto largo como pegado y el Enter
                // pegado sería un salto de línea, no «enviar».
                let (body, enter) = match text.strip_suffix("\\n") {
                    Some(b) => (b.to_string(), true),
                    None => (text.clone(), false),
                };
                p.write(body.replace("\\n", "\r").into_bytes());
                self.dev.enter_at = enter.then(|| Instant::now() + Duration::from_millis(900));
            }
        }
        if let Some(at) = self.dev.enter_at
            && Instant::now() >= at
        {
            self.dev.enter_at = None;
            if let Some(p) = self.focused_id().and_then(|id| self.panes.get_mut(&id)) {
                p.write(vec![b'\r']);
            }
        }
        // NICTALOPE_DEMO_ACTION="search:texto" o "hints": abre la búsqueda o la selección rápida
        // a los NICTALOPE_DEMO_ACTION_MS (para las capturas).
        if !self.dev.action && t > ms("NICTALOPE_DEMO_ACTION_MS", 3500) {
            self.dev.action = true;
            match std::env::var("NICTALOPE_DEMO_ACTION").ok().as_deref() {
                Some("hints") => self.run_action(Action::QuickSelect),
                // "browser:URL": abre esa página en el visor de navegador.
                Some(a) if a.starts_with("browser:") => self.open_browser_url(&a["browser:".len()..]),
                // "task": the "New task" dialog; "task:Title": a real task in the focused pane's repo
                // (worktree and branch), with its sidebar card.
                Some("task") => self.open_new_task(),
                // "prfb": "From the PR" with a sample PR (no network).
                Some("prfb") => {
                    if let Some(id) = self.focused_id() {
                        self.features.prfb.demo(id);
                    }
                }
                Some(a) if a.starts_with("task:") => self.demo_task(&a["task:".len()..]),
                // "ship": the review of the focused pane with its commit dialog open.
                Some("ship") => {
                    if let Some(id) = self.focused_id() {
                        self.open_review(id);
                        self.open_ship(id);
                    }
                }
                // "click:línea:columna": lo mismo que ⌘ + clic en esa celda de la pantalla.
                Some(a) if a.starts_with("click:") => {
                    let mut it = a["click:".len()..].split(':').filter_map(|n| n.parse::<usize>().ok());
                    if let (Some(line), Some(col), Some(id)) = (it.next(), it.next(), self.focused_id())
                        && let Some(p) = self.panes.get(&id)
                    {
                        let term = p.term.lock();
                        let offset = term.grid().display_offset() as i32;
                        let point = alacritty_terminal::index::Point::new(
                            alacritty_terminal::index::Line(line as i32 - offset),
                            alacritty_terminal::index::Column(col),
                        );
                        let found = hyperlink_at(&term, point).or_else(|| self.patterns.at(&term, point));
                        drop(term);
                        eprintln!("demo click {line}:{col} -> {found:?}");
                        if let Some(f) = found.filter(|f| f.kind != Kind::Url) {
                            self.open_found(id, &f);
                        }
                    }
                }
                // "drop:ruta|ruta": lo mismo que soltar esos archivos sobre el panel enfocado.
                Some(a) if a.starts_with("drop:") => {
                    let paths: Vec<PathBuf> = a["drop:".len()..].split('|').map(PathBuf::from).collect();
                    if let Some(p) = self.focused_id().and_then(|id| self.panes.get_mut(&id)) {
                        p.paste(&finder::quote_dropped(&paths));
                    }
                    if let Some(id) = self.focused_id() {
                        self.images_dropped(id, &paths);
                    }
                }
                // "review" o "review:archivo:línea:texto|…": abre la revisión del panel enfocado con esos
                // comentarios; NICTALOPE_DEMO_REVIEW_DRAFT="índice:texto" deja uno a medio escribir.
                Some(a) if a.starts_with("review") => {
                    if let Some(id) = self.focused_id() {
                        self.open_review(id);
                    }
                    if let Some(r) = self.review.as_mut() {
                        for spec in a.strip_prefix("review:").unwrap_or("").split('|').filter(|s| !s.is_empty()) {
                            let mut it = spec.splitn(3, ':');
                            if let (Some(file), Some(Ok(line)), Some(text)) = (it.next(), it.next().map(str::parse), it.next()) {
                                let code = r
                                    .files
                                    .iter()
                                    .find(|f| f.path == file)
                                    .and_then(|f| f.lines.iter().find(|l| l.new == Some(line)))
                                    .map(|l| l.text.clone())
                                    .unwrap_or_default();
                                r.comments.push(crate::review::Comment {
                                    file: file.into(),
                                    line,
                                    removed: false,
                                    code,
                                    text: text.into(),
                                });
                            }
                        }
                        if let Some(i) = r.comments.first().and_then(|c| r.files.iter().position(|f| f.path == c.file)) {
                            r.selected = i;
                        }
                        if let Ok(d) = std::env::var("NICTALOPE_DEMO_REVIEW_DRAFT")
                            && let Some((i, text)) = d.split_once(':')
                            && let Ok(i) = i.parse()
                        {
                            r.draft = Some((r.selected, i, text.to_string()));
                        }
                    }
                }
                // "compose:texto": abre el compositor con ese texto (\\n = salto de línea).
                Some(a) if a.starts_with("compose") => {
                    self.toggle_composer();
                    if let Some(c) = self.composer.as_mut() {
                        c.text = a.strip_prefix("compose:").unwrap_or("").replace("\\n", "\n");
                        c.set_cursor = Some(c.text.chars().count());
                    }
                }
                Some("reader") => self.run_action(Action::Reader),
                Some("flight") => self.run_action(Action::Flight),
                Some("schedule") => self.run_action(Action::Schedule),
                Some("checkpoints") => self.run_action(Action::Checkpoints),
                // "menu:col:fila": abre el menú del clic derecho en esa celda del panel enfocado.
                Some(a) if a.starts_with("menu:") => self.demo_term_menu(&a["menu:".len()..]),
                // "cauce:claim|release|worktree|done:tarea:runner": abre la confirmación de esa acción de
                // cauce (done: el formulario de cierre).
                Some(a) if a.starts_with("cauce:") => {
                    let mut it = a["cauce:".len()..].splitn(3, ':');
                    let op = match it.next() {
                        Some("release") => crate::cauce::Op::Release,
                        Some("worktree") => crate::cauce::Op::Worktree,
                        Some("done") => crate::cauce::Op::Done,
                        _ => crate::cauce::Op::Claim,
                    };
                    let (task, runner) = (it.next().unwrap_or("").to_string(), it.next().unwrap_or("nictalope").to_string());
                    let cwd = self.focused_cwd().unwrap_or_default();
                    if let Some((root, _)) = crate::cauce::find_root(&cwd) {
                        self.open_cauce(root, op, task, runner);
                    }
                }
                // "record": empieza a grabar el panel enfocado; "share": la tarjeta de su sesión.
                Some("record") => self.run_action(Action::Record),
                Some("share") => self.run_action(Action::Share),
                Some("week") => self.run_action(Action::Week),
                // "metrics" o "metrics:project|model|agent|profile": abre el panel por esa dimensión.
                Some(a) if a.starts_with("metrics") => {
                    self.run_action(Action::Metrics);
                    if let Some(m) = self.metrics.as_mut() {
                        m.dim = match a.strip_prefix("metrics:") {
                            Some("project") => crate::metrics::Dim::Project,
                            Some("model") => crate::metrics::Dim::Model,
                            Some("agent") => crate::metrics::Dim::Agent,
                            Some("profile") => crate::metrics::Dim::Profile,
                            _ => crate::metrics::Dim::Day,
                        };
                    }
                }
                // "workflow:Nombre|param=valor|…": abre el flujo con esos valores (Enter lo escribe).
                Some(a) if a.starts_with("workflow:") => {
                    let mut parts = a["workflow:".len()..].split('|');
                    let name = parts.next().unwrap_or("").to_string();
                    let cwd = self.focused_cwd();
                    if let Some(w) = self.workflows.list(cwd.as_deref()).iter().find(|w| w.name == name).cloned() {
                        self.start_workflow(w);
                    }
                    if let Some(d) = self.workflows.run.as_mut() {
                        for kv in parts {
                            if let Some((k, v)) = kv.split_once('=')
                                && let Some(slot) = d.values.iter_mut().find(|(p, _)| p.name == k)
                            {
                                slot.1 = v.to_string();
                            }
                        }
                    }
                }
                Some(a) if a.starts_with("search:") => {
                    self.term_search.query = a["search:".len()..].to_string();
                    self.run_action(Action::Search);
                }
                _ => {}
            }
        }
        // NICTALOPE_DEMO_REVIEW_SEND_MS: manda los comentarios de la revisión abierta al agente.
        if !self.dev.review_sent
            && let Some(at) = std::env::var("NICTALOPE_DEMO_REVIEW_SEND_MS").ok().and_then(|v| v.parse::<u64>().ok())
            && t > Duration::from_millis(at)
            && let Some(mut r) = self.review.take()
        {
            self.dev.review_sent = true;
            self.send_review(&mut r);
        }
        if self.dev.shot.is_some() {
            // Two frames after it comes due: what a hook opened in the frame before (drawn on the
            // next one, and a new Area is invisible on its first, sizing pass) is on screen even
            // when a loaded machine skipped every frame between the hook and the capture.
            let frame = self.ctx.cumulative_frame_nr();
            let due = (t > ms("NICTALOPE_SHOT_DELAY_MS", 4500)).then(|| *self.dev.shot_due.get_or_insert(frame));
            if due.is_some_and(|d| frame >= d + 2) {
                let path = self.dev.shot.take().unwrap_or_default();
                let ctx = self.ctx.clone();
                self.ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let _ = write_bmp(&path, &img);
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                })));
            }
            self.ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    /// NICTALOPE_DEMO_BROWSER="page:40:60,text:hola,key:tab,key:cmd+a,key:cmd+c,pagedbl:40:90,…"
    /// desde NICTALOPE_DEMO_BROWSER_MS: ratón y teclado sobre la página del visor, como si vinieran del
    /// sistema, un paso cada 300 ms. Las posiciones van en píxeles CSS de la página.
    /// - `page:X:Y`, `pagedbl:X:Y`, `pagetriple:X:Y`: uno, dos o tres clics.
    /// - `down:X:Y`, `move:X:Y`, `up:X:Y`; `drag:X1:Y1:X2:Y2` (fuera de la página también vale).
    /// - `text:abc` (cada letra con su tecla), `key:shift+left`, `key:cmd+a`, `paste:texto`, `wait:MS`.
    /// - `pick`: el botón «Elegir» (elegir un elemento con el próximo clic).
    fn dev_browser(&mut self, t: Duration) {
        if self.dev.browser_steps.is_none() {
            let Ok(spec) = std::env::var("NICTALOPE_DEMO_BROWSER") else { return };
            self.dev.browser_steps = Some(spec.split(',').filter(|s| !s.is_empty()).map(str::to_string).collect());
            let ms = std::env::var("NICTALOPE_DEMO_BROWSER_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(5000);
            self.dev.browser_next = Duration::from_millis(ms);
        }
        if self.dev.browser_steps.as_ref().is_none_or(|s| s.is_empty()) {
            return;
        }
        self.ctx.request_repaint_after(Duration::from_millis(50));
        if t < self.dev.browser_next {
            return;
        }
        self.dev.browser_next = t + Duration::from_millis(300);
        let Some(step) = self.dev.browser_steps.as_mut().and_then(|s| s.pop_front()) else { return };
        let (kind, rest) = step.split_once(':').unwrap_or((step.as_str(), ""));
        let nums: Vec<f32> = rest.split(':').filter_map(|n| n.parse().ok()).collect();
        let at = |i: usize| nums.get(i).zip(nums.get(i + 1)).and_then(|(x, y)| self.browser_page_pos(*x, *y));
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let mut events = Vec::new();
        match kind {
            "wait" => self.dev.browser_next = t + Duration::from_millis(nums.first().copied().unwrap_or(500.0) as u64),
            "pick" => self.design_pick_toggle(),
            "page" | "pagedbl" | "pagetriple" | "down" | "move" | "up" => {
                // Sin cuadro todavía: el paso espera.
                let Some(pos) = at(0) else {
                    if let Some(s) = self.dev.browser_steps.as_mut() {
                        s.push_front(step);
                    }
                    return;
                };
                events.push(egui::Event::PointerMoved(pos));
                let clicks = match kind {
                    "page" => 1,
                    "pagedbl" => 2,
                    "pagetriple" => 3,
                    _ => 0,
                };
                for _ in 0..clicks {
                    events.extend([button(pos, true), button(pos, false)]);
                }
                match kind {
                    "down" => events.push(button(pos, true)),
                    "up" => events.push(button(pos, false)),
                    _ => {}
                }
            }
            "drag" if nums.len() == 4 => {
                let (x1, y1, x2, y2) = (nums[0], nums[1], nums[2], nums[3]);
                if let Some(s) = self.dev.browser_steps.as_mut() {
                    let mid = format!("move:{}:{}", (x1 + x2) / 2.0, (y1 + y2) / 2.0);
                    for st in [format!("up:{x2}:{y2}"), format!("move:{x2}:{y2}"), mid, format!("down:{x1}:{y1}")] {
                        s.push_front(st);
                    }
                }
                self.dev.browser_next = t;
            }
            "text" => {
                for c in rest.chars() {
                    let key = crate::keys::parse_key_name(&c.to_string());
                    let modifiers = egui::Modifiers { shift: c.is_uppercase(), ..Default::default() };
                    let ev = |pressed| egui::Event::Key {
                        key: key.unwrap_or(Key::A),
                        physical_key: key,
                        pressed,
                        repeat: false,
                        modifiers,
                    };
                    if key.is_some() {
                        events.push(ev(true));
                    }
                    events.push(egui::Event::Text(c.to_string()));
                    if key.is_some() {
                        events.push(ev(false));
                    }
                }
            }
            "paste" => events.push(egui::Event::Paste(rest.to_string())),
            "key" => {
                let mut m = egui::Modifiers::default();
                let mut key = None;
                for part in rest.split('+') {
                    match part {
                        "shift" => m.shift = true,
                        "ctrl" => m.ctrl = true,
                        "alt" => m.alt = true,
                        "cmd" => {
                            m.command = true;
                            m.mac_cmd = IS_MAC;
                            m.ctrl |= !IS_MAC;
                        }
                        k => key = crate::keys::parse_key_name(k),
                    }
                }
                let Some(key) = key else { return };
                // Como egui-winit: ⌘C y ⌘X (Ctrl fuera de macOS) llegan como copiar y cortar, sin tecla.
                match key {
                    Key::C if m.command && !m.shift && !m.alt => events.push(egui::Event::Copy),
                    Key::X if m.command && !m.shift && !m.alt => events.push(egui::Event::Cut),
                    _ => {
                        for pressed in [true, false] {
                            events.push(egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers: m });
                        }
                    }
                }
            }
            _ => eprintln!("NICTALOPE_DEMO_BROWSER: paso desconocido «{step}»"),
        }
        eprintln!("demo browser: {step}");
        self.dev.raw.extend(events);
    }
}

/// ¿Se pasó alguna variable de automatización o captura al arrancar? Evita consultar `getenv` 20 veces por cuadro.
pub(super) fn has_demo_env() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| {
        std::env::vars_os().any(|(k, _)| {
            let s = k.to_string_lossy();
            s.starts_with("NICTALOPE_DEMO_")
                || s.starts_with("NICTALOPE_SHOT")
                || s == "NICTALOPE_SCREENSHOT"
                || s.starts_with("NICTALOPE_TYPE")
                || s.starts_with("NICTALOPE_KEYS")
                || s.starts_with("NICTALOPE_QUICK_DEMO")
        })
    })
}
