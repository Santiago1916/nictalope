# Hoja de ruta

Ordenada por valor para una terminal de uso diario con agentes. La dificultad va entre paréntesis. El detalle de dónde copiar cada cosa está en [docs/COMPARISON.md](docs/COMPARISON.md), y las 20 funciones «con esteroides» (con cómo implementarlas) en [docs/IDEAS.md](docs/IDEAS.md).

## Plan por versiones

- **v0.2 «Saber y decidir»** (en curso; ya están el puente de hooks, la bandeja de aprobaciones, las cuotas, las tareas y subagentes, el segundo plano, los avisos al celular, el aviso de choques, la búsqueda en el historial, los links clicables, la selección rápida, el arrastre de archivos, y el teclado kitty con ratón SGR: lista para publicar):
  - puente de hooks y statusLine de Claude sin tocar tu `settings.json`;
  - bandeja de aprobaciones en el sidebar;
  - cuotas reales de 5 h y 7 días, y costo;
  - sesiones en segundo plano (`claude agents`);
  - plan y subagentes visibles;
  - avisos al teléfono (opt-in);
  - arrastrar archivos e imágenes;
  - selección rápida;
  - búsqueda en el historial, enlaces clicables y teclado kitty.
- **v0.3 «Revisar sin salir»** (hecha):
  - el mismo puente para Codex, agy y opencode;
  - archivos tocados y choques entre agentes;
  - revisión de diffs con comentarios que vuelven al agente;
  - nictalope como «IDE» de Claude Code;
  - compositor de prompts;
  - lector en markdown.
- **v0.4 «Orquestar»** (hecha):
  - mismo prompt a N agentes en worktrees;
  - cola de prompts y relevo entre agentes;
  - layouts por proyecto;
  - difusión a paneles;
  - grabación asciicast;
  - tarjeta para compartir.
- **Extender** (hecho): plugins declarativos con el de Playwright de ejemplo, flujos guardados y panel de métricas.
- **Integraciones:** cauce, fases 1 y 2 hechas: estado, sidecar `<repo>-ops` al lado del repo, tomar y soltar tareas con confirmación y abrir su worktree. Falta cerrar una tarea (`done`) desde la app, que necesita la evidencia que escribe el runner.
- **Lo que sigue:** probar a mano en Linux y Windows; Codex y opencode reales; la aprobación de agy desde la bandeja (OSC 7501); recordar los grupos de intentos entre reinicios.

## v0.2: lo que más falta frente a las demás

- **Búsqueda en el historial (⌘F)** con `alacritty_terminal::term::search::RegexSearch`, resaltando las coincidencias en el render. Modelo: Ghostty. *(baja-media)*
- **Enlaces y rutas clicables:** OSC 8 vía `cell.hyperlink()`, URLs y `src/x.rs:42` con ⌘-clic que abren el navegador o el editor. Clave con agentes. *(baja)*
- **Estado exacto en vez de heurística:**
  - reemplazar el `EventLoop` por un lector propio que también procese OSC 133/7/9/99/777/7501 (alacritty_terminal los descarta);
  - hooks de Claude Code (`SessionStart`, `UserPromptSubmit`, `Notification`, `Stop`) que avisen por socket con `NICTALOPE_PANE_ID`.

  Modelos: cmux, herdr, iTerm2 3.7. *(media)*
- **Protocolo de teclado kitty y mouse SGR**, para que ⇧⏎ y los clics funcionen en las TUIs de los agentes. Se puede portar de Alacritty. *(media)*
- **Paleta de comandos (⌘P) y workflows guardados**, como Warp. *(media)*
- **Panel de métricas:** tokens por día, proyecto, modelo, agente y perfil, con las ventanas de 5 h y de 7 días. Indexador incremental en SQLite. *(media)*
- **Semáforo de contexto por panel:** aviso al 80 % de la ventana de contexto y sugerencia de `/compact`. Los datos ya están. *(baja)*
- **Validación en navegador:** lanzador de Playwright (`npx playwright test --ui`, `codegen`), previsualización del dev server y Claude con el MCP de Playwright. *(media)*
- **Nueva sesión de Claude en la misma carpeta** con un clic desde el grupo del sidebar. *(baja)*

## Después

- **API por socket** (`nictalope split`, `notify`, `read-screen`, `send`) para que los agentes manejen la terminal. Modelos: cmux, herdr, Kitty. *(media)*
- **OSC 133:** saltar entre prompts, copiar la salida de un comando y avisar cuando termina un comando largo. *(media)*
- **Rama git, PR y puertos en el sidebar; worktree por agente.** Modelo: cmux. *(baja-media)*
- **Undercurl y color de subrayado** (`Flags::UNDERCURL`, `cell.underline_color()`). *(baja)*
- **Quick terminal con hotkey global.** Modelos: Ghostty, Kitty. *(media)*
- **Transparencia y blur.** *(baja-media)*
- **Accesibilidad:** activar AccessKit y exponer el texto de la grilla. *(media)*
- **Daemon dueño de los PTY** (detach/attach) con launchd. Modelos: herdr, WezTerm. *(alta)*
- **Imágenes (protocolo kitty)** evaluando `ghostty-vt`; **ligaduras y emoji a color** con cosmic-text. *(alta)*

## Ideas propias (ninguna terminal las tiene, según lo revisado)

- **Detector de choques entre agentes:** «Claude (panel 2) y Codex (panel 4) están editando `src/app.rs`», leyendo los `tool_use` de los transcripts.
- **Archivos tocados por sesión:** lista y `+120/−8` por agente desde que empezó la tarea.
- **Detector de agente atascado:** misma herramienta o mismo error N veces, o tokens sin cambios en archivos.
- **Costo por rama o worktree:** cuánto costó cada PR.
- **Guardia de secretos:** tapar API keys en la salida y avisar antes de copiarlas o pegarlas a un agente.
- **Grabadora de vuelo:** línea de tiempo por panel con tramos de Working/Waiting, herramientas y tokens.

## Hecho

- **v0.1:** emulador, pestañas y splits, sidebar de agentes, tokens por sesión, retomado con `claude --resume`, temas con vista previa, mascotas, bienvenida y sugerencias, aviso de versiones, seguridad de pegado y portapapeles, `nictalope.app`.
- **Sin publicar:** perfiles de cuenta (Claude + GitHub + git) y reglas open source del repo.
