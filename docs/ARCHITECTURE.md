# Arquitectura

## Mapa de módulos

El código separa la lógica y los protocolos en `src/*.rs` (probables sin abrir ventana) de la interfaz en `egui`, que vive en `src/app.rs` y sus submódulos `src/app/*.rs` (extensiones de `impl App` por vista).

### Núcleo, terminal y ventana

| Archivo | Qué hace |
|---|---|
| `src/main.rs` | Punto de entrada: subcomandos CLI (`hook`, `statusline`, API, `secret`, `plugin`, `schedule`, `daemon`, `--export-icon`), limpieza de variables heredadas y arranque de `eframe`. |
| `src/app.rs` | Dueño del estado de la ventana (`App`): pestañas, splits, sidebar, barra de estado, bucle de eventos, animaciones y guardado periódico. |
| `src/pane.rs` | Un panel: PTY de `alacritty_terminal::tty` (o `RemotePty` del daemon) + `Term<Listener>` + su hilo `EventLoop` + el pintado de la grilla. |
| `src/daemon.rs` | Daemon opcional dueño de los PTY (`nictalope daemon`, `[daemon] enabled`): protocolo (`proto.rs`), búfer y repetición (`ring.rs`), servidor (`server.rs`), cliente `RemotePty` (`remote.rs`) y par/claves (`peer.rs`). Solo macOS y Linux. |
| `src/layout.rs` | Árbol binario de splits (`Node::Leaf` / `Node::Split`), geometría y divisores arrastrables. |
| `src/distribution.rs` | Esquemas predefinidos de ventana (lado/ancho del sidebar y disposición de paneles por pestaña). |
| `src/dock.rs` | Paneles acoplados alrededor de los terminales (Navegador, Notas, Métricas de sistema): en qué panel de egui va cada uno, cuáles comparten como pestañas, en qué orden se dibujan y cuánto pueden crecer sin aplastar los terminales. Lo dibuja `app/workspace_view.rs`. |
| `src/waker.rs` | `Waker`: el aviso de "hay novedades, dibuja" que reciben los hilos en segundo plano en vez del contexto de egui. |
| `src/keys.rs` | Atajos configurables, soporte para teclado español (`option_as_alt`) y traducción de teclas a secuencias VT/kitty. |
| `src/finder.rs` | Búsqueda regex sobre la grilla y el historial, detección de URLs/`archivo:línea`/hashes y etiquetas rápidas (`⌘E`). |
| `src/cursor.rs` | Cursor estable: histéresis para que esconderlo o cambiarle la forma solo se vea si dura, y parpadeo opcional (`[terminal] cursor_blink`, cada 530 ms, fijo mientras escribes). |
| `src/glyphs.rs` | Ligaduras opt-in (`[font] ligatures`; apagadas, se vacían `liga`/`clig`/`calt` del `GSUB`) y emoji a color con la fuente del sistema (`[font] color_emoji`). |
| `src/graphics.rs` | Imágenes por el protocolo gráfico de kitty y sixel (`[images]`): se reconocen en el lector del PTY, se anclan a la grilla con links OSC 8 privados y se decodifican en el hilo `nictalope-img` con tope de memoria por panel. |
| `src/sixel.rs` | Decodificador propio de sixel a RGBA, por partes y con topes de tamaño y de trabajo. |
| `src/osc_notify.rs` | Lector de los avisos OSC 9, 99 y 777 en la salida cruda del PTY, con tope por panel (`[notify] osc`). |
| `src/underline.rs` | Pintado de subrayados SGR `4:1` a `4:5` (simple, doble, ondulado, punteado y rayado) y su color. |
| `src/translucency.rs` | Opacidad diferenciada entre terminal y cromo (`0.3`–`1.0`) y desenfoque: `NSVisualEffectView` en macOS y Acrylic o Mica de DWM en Windows 11 (`[window] backdrop`). |
| `src/a11y.rs` | Foto incremental de las líneas visibles y el cursor de cada panel para lectores de pantalla (AccessKit). |
| `src/ui_kit.rs` | Tokens de diseño, contraste WCAG, fuente negrita embebida (Geist SemiBold) y controles accesibles compartidos. |
| `src/shell_integration.rs` | Inyección sin tocar dotfiles de marcas OSC 133 en `zsh` (`ZDOTDIR` puente) y `bash` (`PROMPT_COMMAND` / `PS0`). |
| `src/shell_marks.rs` | Filtro en el lector del PTY que captura OSC 133, mide comandos y convierte los prompts en links OSC 8 internos. |
| `src/record.rs` | Grabación en asciicast v3 (`.cast`, con marcadores de los hooks y el código de salida) y envoltorio `RecPty` sobre el lector, escritor y `on_resize` del PTY. |
| `src/pasted_images.rs` | Copia local de imágenes pegadas o soltadas y asociación con los marcadores `[Image #N]` en pantalla. |
| `src/quick.rs` | Terminal rápida desplegable: registro del atajo global (`global-hotkey`, o el portal `GlobalShortcuts` en Wayland), deslizamiento de 180 ms (`[quick_terminal] animate`, nunca con «Reducir movimiento») y manejo de foco entre aplicaciones. |

### Puentes, protocolos de agentes y monitoreo

| Archivo | Qué hace |
|---|---|
| `src/bridge.rs` | Servidor TCP local (`127.0.0.1:0`) autenticado con token por panel, `nictalope hook` y `nictalope statusline`. En `bridge/event.rs`, el evento tipado (`Hook`, `HookEvent`); en `bridge/state.rs`, la máquina de estados por panel (`HookState::apply`) y sus efectos (`Effect`). |
| `src/agent_bridge.rs` | Adaptadores de lanzamiento y traducción de eventos para Claude Code, Codex, `agy` y `opencode`. |
| `src/agy_osc.rs` | Escáner de secuencias `OSC 7501` de `agy` para detectar bloqueos de permiso y responder su menú en el PTY. |
| `src/ide.rs` | Servidor WebSocket local (MCP / JSON-RPC 2.0) por panel para integrar nictalope como IDE de Claude Code. |
| `src/api.rs` | API CLI para procesos dentro de un panel (`split`, `send`, `read-screen`, `notify`, `list`) sobre el canal de `bridge.rs`. |
| `src/mcp.rs` | Lectura de `mcp.toml` e inyección por sesión en Claude (`--mcp-config`), Codex (`-c`) y sincronización con `agy`. |
| `src/cauce.rs` | Detección e hilo lector de instancias de `cauce` (`runners`, `human`, `inbox`, `tree`, `recurring --json`) y operaciones confirmadas. |
| `src/sessions.rs` | Hilo monitor con `sysinfo`: árbol de procesos por PTY, `pgid` en primer plano, agente activo, `cwd`, RSS y transcripts en curso. |
| `src/git_info.rs` | Hilos de estado por panel para el sidebar: rama/worktree leyendo `.git`, puertos en escucha, PR/CI con `gh` y costo de la rama. |
| `src/context.rs` | Umbral de ventana de contexto usada y sugerencia de `/compact` a partir del `statusLine`. |
| `src/stuck.rs` | Detector incremental de agentes en bucle (llamadas repetidas, errores repetidos o turnos largos sin editar). |
| `src/flight.rs` | Grabadora de vuelo: combina cambios de estado en vivo (`flight/<sesión>.jsonl`) con lo reconstruido del transcript. |
| `src/metrics.rs` | Indexador incremental de transcripts (`metrics-index.json`) y cálculo de tokens y costo por tiempo, proyecto, modelo, perfil y rama. |
| `src/system_metrics.rs` | Hilo `nictalope-sysmetrics` del panel de métricas de sistema: RAM y CPU de la app y de cada panel con `sysinfo`, uso de disco de `data_dir` y de los proyectos abiertos (con `target/`, `node_modules/` y otras carpetas pesadas) y limpieza de las entradas de `data_dir` que están en una lista permitida. |
| `src/remote.rs`, `src/remote/` | Terminal web remota local (`[remote]`, apagada por defecto): PWA embebida (`remote/ui.html`) y WebSocket en un solo puerto con `tungstenite`, token efímero por arranque (rotable) cambiado por una cookie `HttpOnly`, validación de `Origin`, `read_only` y `allow_spawn` aplicados en el servidor, y QR del enlace (`remote/qr.rs`, sin dependencias). |

### Flujo de trabajo, automatización y extensibilidad

| Archivo | Qué hace |
|---|---|
| `src/composer.rs` | Compositor multilínea de prompts con autocompletado `@archivo`, biblioteca (`prompts/*.md` y comandos) e historial. |
| `src/notes.rs` | Notas en Markdown: generales (junto a `config.toml`), privadas por proyecto (`<data_dir>/notes/<proyecto-hash>/`) y compartidas del repo (`.nictalope/notes/`), con checklists y bloques de comandos para pegar en el panel. |
| `src/browser.rs` | Visor de navegador por Chrome DevTools Protocol, sin ventana externa: se engancha al puerto CDP que abre Playwright MCP en un panel (`nictalope-cdp-probe`) o lanza Chrome, Chromium o Edge del sistema en `--headless=new` con un perfil temporal, y transmite la página (`Page.startScreencast`, JPEG a la densidad de la pantalla en el Chrome propio) reenviando clics, rueda y teclado (`keyDown`/`keyUp`, con los comandos de edición de macOS) y contestando sus `alert`, `confirm` y `prompt` (`nictalope-cdp`). Al Chrome de un agente no le cambia el tamaño, la densidad ni el agente de usuario. |
| `src/design_pick.rs` | «Elegir» del visor: resalta lo que hay bajo el puntero (`DOM.getNodeForLocation` + `Overlay.highlightNode`) y, al clic, lee el selector, el `outerHTML` recortado, los estilos calculados y la caja del elemento (`DOM.resolveNode` + `Runtime.callFunctionOn`) y guarda una captura de su zona (`Page.captureScreenshot` con `clip`). La secuencia (`Flow`) corre en el hilo `nictalope-cdp`; `app/browser_view.rs` dibuja la tarjeta «¿Qué cambiar?» y manda el prompt al agente por la guardia de secretos. |
| `src/orchestrate.rs` | `Outbox` (separa el pegado del `Enter` para TUIs), difusión a varios paneles, colas tras `Stop` y relevo de respuestas. |
| `src/attempts.rs` | Ejecución paralela de un mismo prompt en varios agentes sobre worktrees git aislados y comparación de sus diffs. |
| `src/api_tasks.rs` | Más de la API de los agentes: `nictalope task new/list`, `wait` (espera el fin de turno consultando `list`) y el servidor MCP por stdio (`nictalope mcp`) con las mismas acciones como herramientas. |
| `src/triggers.rs` | Disparadores: issues etiquetados (`gh`), webhook local en 127.0.0.1 con token y las propuestas que esperan en el sidebar (`triggers.json`). |
| `src/tasks.rs` | Tareas: un worktree con su rama y su agente desde un nombre o un issue de GitHub, copia de archivos ignorados, resumen del diff, PR fusionado y plan de archivado; guardadas en `tasks.json`. |
| `src/pr_feedback.rs` | Lo que dice el PR: hilos de revisión sin resolver (GraphQL), comentarios y checks en rojo con el final de su log, armados como un prompt. |
| `src/ship.rs` | Commit, push y PR desde la revisión: estado del repo (`git status --porcelain`), plan de comandos `git`/`gh` que se muestra antes de correrlos y su ejecución con el entorno del perfil. |
| `src/review.rs` | Diff del repositorio desde el commit base de la sesión (`SessionStart`) y armado de comentarios por línea como prompt. |
| `src/reader.rs` | Extracción de las respuestas del agente desde la cola del transcript para mostrarlas en Markdown. |
| `src/workflows.rs` | Carga y parametrización (`{{variable}}`) de flujos de comandos de usuario y de repositorio (`.nictalope/workflows`). |
| `src/project.rs` | Layouts declarativos por repositorio (`.nictalope.toml`) con verificación de confianza por hash SHA-256. |
| `src/share.rs` | Datos y recorte de la tarjeta PNG para compartir el resumen de una sesión de agente. |
| `src/awake.rs` | Inhibidor de reposo del sistema (`off` / `on` / `auto`) con IOKit (macOS), Win32 (Windows) y `systemd-inhibit` (Linux). |
| `src/schedule.rs` | Programador de activadores por horario (`oneshot` o `pane`), candado de instancia líder y bitácora `schedule-log.jsonl`. |
| `src/verify.rs` | Verificación al terminar el turno: corre en un hilo el `[verify] command` de un `.nictalope.toml` confiado, una corrida por repo, y guarda el final de la salida. |
| `src/checkpoints.rs` | Puntos de control por turno: el árbol de trabajo en `refs/nictalope/checkpoints/<clave>/<n>` con un índice temporal (`GIT_INDEX_FILE`), y la vista previa y restauración. |
| `src/budget.rs` | Freno de gasto por panel (`[budget]`): umbrales de aviso y retención contra el costo de la sesión, y su rearme. |
| `src/plugins.rs` | Manifiestos declarativos (`plugin.toml`), aprobación por SHA-256 de carpeta, acciones, MCP, eventos y barra de estado. |
| `src/plugin_files.rs` | Vigilante de archivos generados por agentes (`[[outputs]]` por glob) que avisa cuando el archivo se estabiliza. |

### Configuración, seguridad, interfaz y plataforma

| Archivo | Qué hace |
|---|---|
| `src/config.rs` | Esquema y plantilla de `config.toml`, comprobación de permisos en Unix y recarga en caliente con `notify`. |
| `src/paths.rs` | Dónde guarda Níctalope sus propios archivos: `paths::data_dir()` (o `NICTALOPE_DATA_DIR`). La ruta de `config.toml` sigue en `config.rs`. |
| `src/settings.rs` | Diseños completos (`Look`), previsualización reversible y escritura selectiva en `config.toml` con `toml_edit`. |
| `src/themes.rs` | Paletas de color incluidas. |
| `src/state.rs` | Persistencia atómica (`0600`) de `state.json` y comandos para retomar conversaciones al reabrir. |
| `src/profiles.rs` | Perfiles de cuenta (`CLAUDE_CONFIG_DIR`, token de `gh`, autor git y `env`) aplicados solo al entorno del panel. |
| `src/secrets.rs` | Bóveda en el llavero del sistema (`keyring`), índice sin valores (`secrets.json`) y referencias `secret:nombre`. |
| `src/secrets_guard.rs` | Detección local de API keys, PEM, JWT y asignaciones aleatorias para taparlas en la grilla y advertir al copiar/pegar. |
| `src/vault.rs` | Modelo de la pestaña «Claves»: cruce de referencias en `config.toml`/`mcp.toml` y limpieza en memoria de entradas ocultas. |
| `src/palette.rs` | Paleta de búsqueda difusa (`⌘P` / `⌃Espacio`) unificada para acciones, sesiones, archivos, flujos, temas, mascotas e idiomas. |
| `src/voice.rs` | Modo voz (`[voice]`, opcional): lectura en voz alta nativa (`say`, `spd-say`/`espeak-ng`, `System.Speech`), dictado por micrófono (`SFSpeechRecognizer` en macOS o un `stt_cmd` local como `whisper-cli`) y limpieza de Markdown, código y secretos antes de hablar. |
| `src/i18n.rs` | Catálogo de textos en español, inglés y portugués con detección del idioma del sistema (`sys-locale`). |
| `src/pet.rs`, `src/tips.rs` | Mascotas en pixel art que reaccionan al estado de los agentes, generación del ícono y tarjetas de sugerencias. |
| `src/sidebar_rail.rs` | Lógica del riel de solo íconos (`[sidebar] style = "rail"`): qué estado gana, qué glifo va y qué dice el tooltip de cada panel. |
| `src/welcome.rs` | Pasos de la bienvenida, sus puntos con el atajo de cada plataforma (de `DEFAULT_KEYS`) y detección de agentes instalados. |
| `src/updates.rs` | Comprobación diaria opcional de nuevas versiones en GitHub Releases con caché en disco. |
| `src/platform.rs` | Abstracción de macOS, Linux y Windows: fuentes, enlaces, editor, notificaciones locales y push (`ntfy`), `curl`, `gh`, `node`. |
| `src/image.rs` | Codificadores mínimos de PNG e ICO para exportar el ícono de la aplicación. |

### Submódulos de interfaz (`src/app/`)

Cada vista o integración tiene su archivo bajo `src/app/`:
- **Terminal y ventana:** `workspace_view.rs` (la vista principal, `MainView`, y los paneles acoplados), `feature.rs` (el trait `Feature` y su contexto `Services`), `terminals_view.rs` (mosaico de terminales, enlaces y búsqueda), `chrome_view.rs` (pestañas, barra de estado y avisos), `palette_view.rs` (paleta de comandos, confirmaciones y vista previa de temas), `close_view.rs` (conservar o descartar la sesión al cerrar; `Feature`), `dev_view.rs` (hooks de automatización, entrada y capturas de demostración), `helpers.rs` (fuentes, formato y utilidades), `a11y_view.rs`, `daemon_view.rs`, `distribution_view.rs`, `image_preview_view.rs`, `osc_notify_view.rs`, `quick_view.rs`, `secrets_view.rs`, `shell_marks_view.rs`, `term_input.rs`, `translucency_view.rs`, `ui_kit_view.rs`.
- **Sidebar y puentes:** `sidebar_view.rs`, `bridge_view.rs` (eventos del canal local: corre `bridge::HookState` y ejecuta sus efectos), `pets_view.rs` (mascotas, consejos y aviso de actualizaciones), `agy_view.rs`, `api_view.rs`, `cauce_view.rs`, `git_info_view.rs`, `ide_view.rs`, `sidebar_context_view.rs`, `sidebar_rail_view.rs`, `stuck_view.rs`.
- **Paneles acoplados e integraciones:** `browser_view.rs`, y como `Feature`: `notes_view.rs`, `system_metrics_view.rs`, `remote_view.rs`, `voice_view.rs`.
- **Vistas de sesión y orquestación:** `attempts_view.rs`, `budget_view.rs`, `checkpoints_view.rs`, `composer_view.rs`, `flight_view.rs`, `metrics_view.rs`, `orchestrate_view.rs`, `project_view.rs`, `reader_view.rs`, `review_view.rs`, `ship_view.rs` (commit, push y PR; `Feature`), `pr_feedback_view.rs` (Del PR al agente; `Feature`), `tasks_view.rs` (Nueva tarea, tarjetas del sidebar y archivar), `triggers_view.rs` (propuestas, sondeo y webhook), `quota_view.rs` (cuota por perfil), `share_view.rs`, `unattended_view.rs`, `verify_view.rs`, `workflow_view.rs`.
- **Ajustes y plugins:** `plugin_agent_view.rs`, `plugins_view.rs`, `settings_plugins.rs`, `settings_view.rs`, `vault_view.rs`, `welcome_view.rs`.

Las vistas nuevas no deberían tocar `App`: una parte autocontenida de la ventana implementa `Feature` (`feature.rs`) con `tick`, `overlay`, `keys` y `shutdown`, todos opcionales, y es un campo de `Features` listado una vez en `Features::all`. El bucle del frame la recorre en ese orden sin que haya que sumarla a la lista de ticks, de overlays, a la cadena del teclado ni a `on_exit`; `keys` dice cuánto del teclado toma (`Pass`; `Shortcuts`, solo los atajos globales; `Block`, nada) y gana el más restrictivo. En vez de `&mut App` recibe `Services`: la configuración, un `Waker` para los hilos que arranque, los colores, el idioma, una vista de solo lectura de los paneles (orden, procesos, rama y nombre) y de los permisos pendientes, avisos (`toast`) y `Request`s para lo que solo la ventana puede hacer (enfocar un panel, escribir, pegar o mandar un prompt por el outbox, responder un permiso, abrir una pestaña o dividir, copiar con el guardián de secretos). Son `Feature` las métricas de sistema, el diálogo de cierre, las notas, la terminal remota y la voz, en ese orden. Entre features no hay `Request`: `Features::tick` le copia al remoto la opción de envío automático de la voz, y lo que la voz anuncia lo reenvía al celular `voice_on_agent_reply` / `voice_on_approval`, la entrada desde el puente de hooks.

## Flujo de la terminal

```text
Shell / Agente (PTY de alacritty_terminal::tty)
   │  ▲
   │  └─ io::Write + OnResize ◀── Notifier ◀── UI / Outbox (teclas, paste, resize)
   ▼
RecPty (record.rs)
   ├─▶ record::Tap ──────────▶ hilo nictalope-rec (.cast asciicast v3)
   ├─▶ agy_osc::Watch ───────▶ cola de estados OSC 7501 (permisos de agy)
   ├─▶ osc_notify::Watch ────▶ cola de avisos OSC 9 / 99 / 777
   └─▶ shell_marks::Tracker ─▶ mide C/D en Marks y reemplaza OSC 133 por OSC 8 (nictalope:prompt)
         └─▶ graphics::Filter ▶ reemplaza APC kitty / DCS sixel por OSC 8 (nictalope-img) + hilo nictalope-img
   │
   ▼
EventLoop (1 hilo por panel) ──▶ Arc<FairMutex<Term<Listener>>> ──▶ Wakeup/Title/Bell/Exit a la UI
   │
   ▼
Pane::paint (egui + glow)
   ├─ corridas de celdas de ancho 1 y mismo color (ASCII y Unicode monoespaciado), emoji a color (glyphs.rs),
   │  fallback de glifos y subrayados SGR 4:1..4:5 (underline.rs)
   ├─ imágenes kitty/sixel sobre sus celdas (graphics.rs) y cursor estable (cursor.rs)
   ├─ resaltados de búsqueda/etiquetas (finder.rs) y fondo translúcido (translucency.rs)
   ├─ celdas enmascaradas con `•` para secretos visibles (secrets_guard.rs)
   ├─ miniaturas sobre marcadores `[Image #N]` (pasted_images.rs)
   └─ foto bajo demanda para el árbol de AccessKit (a11y.rs)
```

- **PTY de `alacritty_terminal`:** cada panel abre su pseudoterminal con `alacritty_terminal::tty::new` (PTY Unix o ConPTY en Windows) registrado con `polling` a través de `RecPty`.
- **Marcas OSC 133 en la grilla:** como `alacritty_terminal` 0.26 descarta OSC 133, `shell_marks::Tracker` las intercepta antes del parser VT y envuelve cada prompt entre `A` y `C`/`D` (o `B` en shells sin `PS0`) en un link OSC 8 con URI `nictalope:prompt`. Así las posiciones viven en las propias celdas y sobreviven al scroll, al tope del historial y al cambio de ancho sin pintarse ni abrirse como enlaces reales.
- **Escritura hacia TUIs:** el texto interactivo pasa por `Pane::write` / `Pane::paste` (respetando *bracketed paste*); cuando la app envía un prompt automático (`orchestrate::Outbox`), pega primero el texto y manda el `Enter` en un pulso posterior para que las TUIs no lo tomen como un salto de línea dentro del pegado.

## Puente de hooks y protocolos de agentes

### Canal local de hooks (`bridge.rs`)

Al arrancar, la app abre un `TcpListener` en `127.0.0.1:0` (máximo 64 conexiones concurrentes, líneas JSON de hasta 64 KiB con deadline de lectura de 5 s). Cada panel recibe en su entorno:
- `NICTALOPE_HOOK_ADDR`: dirección `127.0.0.1:<puerto>` del servidor de esta instancia.
- `NICTALOPE_HOOK_TOKEN`: token aleatorio de 64 caracteres hex único por panel (`bridge::Tokens`), revocado al cerrar el panel y validado en tiempo constante. El `PaneId` emisor sale **siempre** del token, nunca del JSON recibido.
- `NICTALOPE_PANE_ID` (informativo) y `NICTALOPE_BIN` (ruta al binario actual).

Los subcomandos `nictalope hook [--agent <id>] <Evento>` y `nictalope statusline` corren dentro de la sesión del agente, reenvían el evento al canal y terminan siempre con código `0` para no bloquear al agente si la ventana ya no está. En `PermissionRequest`, la conexión espera hasta 240 s la respuesta de la bandeja «Te necesitan» del sidebar; `statusline` reenvía además la entrada al `statusLine` que el usuario tuviera en su `settings.json`.

### Adaptadores por agente (`agent_bridge.rs` y `agy_osc.rs`)

`ADAPTERS` traduce los eventos de cada CLI al vocabulario común (`SessionStart`, `UserPromptSubmit`, `PostToolUse`, `Stop`, `PermissionRequest`, etc.) e inyecta la configuración solo en la sesión lanzada desde nictalope:
- **Claude Code (`claude`):** escribe `<datos>/hooks/claude-settings.json` con los 12 eventos y el `statusLine`, y lo pasa con `--settings` sin modificar `~/.claude/settings.json`.
- **Codex (`codex`):** pasa `-c hooks={...,state={...}}` (incluido `PostModelRequest` para los tokens) en la línea de comandos junto con el `trusted_hash` SHA-256 de sus propios hooks en la capa `/<session-flags>/config.toml`, sin tocar `~/.codex` ni desactivar la confianza de hooks ajenos.
- **Antigravity (`agy`):** suma con `--add-dir` una carpeta temporal privada (`nictalope-hooks/.agents/hooks.json`) para `SessionStart`, `PreInvocation`, `PostInvocation`, `PostToolUse` y `Stop` (solo si su ruta ordena después de `cwd`, para no alterar la carpeta principal). Como `PreToolUse` en `agy` exige decidir antes de cada herramienta sin indicar si habrá diálogo, los permisos van por **`agy_osc.rs`**: exporta `AGY_CLI_OSC7501=on`, lee `OSC 7501` en `RecPty`, comprueba que el detalle coincida con el prompt visible en la pantalla del panel (descartando secuencias forjadas por otros procesos) y responde enviando la tecla numérica correspondiente si el prompt sigue en pantalla. El menú se lee por su estructura (encabezado, opciones numeradas, sí/no, «en esta conversación», «persistir»), en inglés, español o portugués.
- **opencode (`opencode`):** genera un plugin JS (compatible con las APIs V1 y V2) en `<datos>/hooks/opencode` y lo añade mediante `OPENCODE_CONFIG_CONTENT`.

Los tres mandan además `AgentUsage` (tokens, contexto y costo de la sesión: el de opencode, o el estimado con `metrics::price_for` en Codex y `agy`), que alimenta la barra de estado, la tarjeta para compartir y el freno de gasto como el `statusLine` de Claude.

### Del evento al estado (`bridge/event.rs` y `bridge/state.rs`)

Cada evento se lee una sola vez: `Hook::parse` convierte el nombre y el JSON en un `HookEvent` (`SessionStart`, `Stop`, `PostToolUse(ToolUse)`, `PermissionRequest(Permission)`, `StatusLine`, `AgentUsage`, etc.) con los campos comunes (`session_id`, `transcript_path`, `cwd`). Nunca falla: lo que falta queda en `None` y un nombre desconocido es `HookEvent::Other` (los plugins igual reciben el nombre y el JSON crudos).

`HookState::apply(&Hook, precios) -> Vec<Effect>` es toda la máquina de estados de un panel: actualiza `working`, `needs_permission`, subagentes, tareas, archivos editados, cuota y tokens, y devuelve lo que necesita al resto de la app (`CaptureReviewBase`, `FileEdited`, `PermissionRequested`, `QuotaObserved`, `TurnStarted`, `AgentReplied`, `AgentStopped`…). No toca ventana, hilos ni disco, así que sus tests no necesitan `egui` y recorren payloads reales de Claude y, pasando por su adaptador, de Codex, `agy` y opencode. `app/bridge_view.rs` solo corre los efectos, en orden: la bandeja «Te necesitan», los avisos, la voz, el presupuesto, los puntos de control, los intentos y la verificación.

### Protocolo IDE para Claude Code (`ide.rs`)

Cuando un panel lanza `claude` con `[integrations.claude] ide = true`, `ide::Server` abre un servidor WebSocket local propio en `127.0.0.1:0` (MCP sobre JSON-RPC 2.0 con `tungstenite`), escribe `<CLAUDE_CONFIG_DIR o ~/.claude>/ide/<puerto>.lock` (`0600`) con el `authToken`, define `CLAUDE_CODE_SSE_PORT` en el panel y exige el encabezado `x-claude-code-ide-authorization` en tiempo constante.
- `openDiff` queda retenido hasta que la persona acepta o rechaza el diff en la UI (`FILE_SAVED` con el contenido nuevo o `DIFF_REJECTED`); Claude es quien escribe en disco.
- La app envía contexto al agente activo mediante notificaciones `selection_changed` y `at_mentioned` (`⌘⌥K`).

### MCP compartido (`mcp.rs`) y `cauce` (`cauce.rs`)

- **MCP:** lee `~/.config/nictalope/mcp.toml` y los servidores declarados por plugins aprobados. En Claude pasa `--mcp-config <datos>/mcp/claude-<perfil>.json` sustituyendo `secret:nombre` por `${NICTALOPE_SECRET_...}` (el secreto real solo viaja en el entorno del panel); en Codex usa `-c mcp_servers.<nombre>...` para servidores sin secretos; en `agy` ofrece sincronizar con `agy mcp add` bajo confirmación.
- **cauce:** detecta instancias en `ops/`, `<repo>-ops` o embebidas, ejecuta en segundo plano `node tools/ops.js <runners|human|inbox|tree|recurring> --json` con timeout y solo escribe (`claim`, `release`, worktree o `ops done` con evidencia) cuando la persona lo confirma en la interfaz.

## API local para agentes

`nictalope split | send | read-screen | notify | list` (`src/api.rs` y `src/app/api_view.rs`) no abre otro socket ni usa otro token: reutiliza el mismo canal TCP en `127.0.0.1` y las mismas variables por panel del puente de hooks (`NICTALOPE_HOOK_ADDR` y `NICTALOPE_HOOK_TOKEN`).

1. **Transporte y bandeja hacia la UI:** el CLI manda una línea JSON `{"token": "…", "cmd": "…", …}`. `bridge::handle` obtiene el `caller: PaneId` a partir del token y delega en `api::dispatch`, que envía un `BridgeEvent` (`event = "nictalope.api"`) con un `mpsc::Sender<String>` de respuesta, pide `request_repaint()` y espera hasta `REPLY_WAIT` (10 s).
2. **Ejecución en el hilo principal:** en el siguiente cuadro, `App::handle_api` descarta cualquier pedido que lleve más de `RUN_WITHIN` (8 s) esperando —así un comando cuyo CLI ya abortó por timeout no se ejecuta tarde ni dos veces al reintentar— y responde con `{"ok": true, "result": …}` o `{"ok": false, "error": "…"}`.
3. **Permisos entre paneles:** `[api] enabled = true` por defecto, pero `read_other_panes` y `send_other_panes` vienen en `false`. Sin activarlos, un panel solo puede leerse o escribirse a sí mismo y a los paneles que él mismo creó con `nictalope split` (cadena `Pane.opened_by`). Además, `read-screen` aplica `secrets_guard::redact` cuando `[secrets] mask = true`, y `send` pasa por la confirmación de secretos y por `Outbox` si lleva `--enter`.

## Hilos y concurrencia

```text
UI (hilo principal: única dueña de App)
  ├── Paneles (1 por PTY) ───────▶ EventLoop (RecPty + Term bajo FairMutex)
  │                                └─ nictalope-rec (escritura .cast bajo demanda)
  ├── Canal local ◀──────────────▶ nictalope-bridge + nictalope-bridge-conn (≤64: hooks, statusline, API)
  ├── IDE Claude (1 por panel) ──▶ nictalope-ide-<id> + nictalope-ide-conn (WebSocket MCP)
  ├── Procesos y sesiones ◀─────── nictalope-monitor (sysinfo + transcripts activos, cada 1,5 s; 3 s con todo en reposo)
  │                                ├─ nictalope-cauce (CLI --json de cauce, con caché por raíz)
  │                                └─ nictalope-bg (`claude agents --json --all`, cada 15 s)
  ├── Transcripts e índices ◀────┬─ nictalope-stuck (detección incremental de bucles, cada 1 s)
  │                              └─ nictalope-metrics (indexador único compartido: sesiones activas cada 15 s, todo cada 3 min)
  ├── Git, PR y puertos ◀───────── nictalope-git (`.git` + lsof/netstat + costo) y nictalope-gh (un `gh pr list` por repo)
  ├── Paneles acoplados ◀──────── nictalope-sysmetrics (RAM, CPU y disco), nictalope-cdp + nictalope-cdp-probe (navegador)
  ├── Remoto y voz ◀────────────▶ nictalope-remote + nictalope-remote-conn (PWA y WebSocket), nictalope-voice-stt (dictado)
  ├── Turnos ─────────────────────▶ nictalope-checkpoints-save / -view (git con índice temporal) e hilos de verify.rs
  ├── Daemon (opcional) ◀────────▶ nictalope-remote-pty(-out) por panel; en el daemon: nictalope-daemon-conn/-pty/-out/-tick
  ├── Sin supervisión ───────────▶ nictalope-schedule + nictalope-oneshot (reloj cada 15 s) y nictalope-awake
  └── Archivos, plugins y red ───▶ watchers `notify` (config/mcp y plugins), plugin-outputs (cada 2 s),
                                   plugin-<id> (segmentos), plugin-ev-<id> (≤8 hooks), nictalope-updates
                                   y nictalope-wayland-hotkey (portal GlobalShortcuts)
```

- **Propiedad única:** solo el hilo de `egui` lee y muta `App`. Los hilos en segundo plano reciben objetivos por `Arc<Mutex<…>>` o canales y despiertan el repintado con un `waker::Waker` (`Arc<dyn Fn() + Send + Sync>`), sin depender de egui: `App` arma uno con `waker::repaint(&ctx)` y lo reparte a sesiones, git, métricas, bloqueos, plugins, actualizaciones, canal local, navegador, métricas de sistema, IDE y remoto. Las pruebas pasan `waker::noop()`.
- **Drenajes en `logic()`:** los canales (PTY, puente de hooks, agy, OSC, config), el outbox, los ticks y `update_status` corren en `App::logic`, no en `ui()`. Con la ventana escondida, minimizada o tapada eframe solo corre `logic`, así que cada aviso de un hilo (su `Waker`) igual se atiende: no se acumulan eventos, la API (`nictalope list`) responde y los avisos de «terminó» siguen saliendo. El monitor de procesos deja su última foto en un slot (`sessions::Latest`) en vez de un canal: una foto nueva reemplaza a la que no se leyó.
- **Indexador compartido:** `metrics::shared_indexer` mantiene un único hilo `nictalope-metrics` compartido entre la vista de métricas (`⌘⇧U`) y el cálculo de costo por rama del sidebar (`git_info.rs`), evitando leer o escribir dos veces el mismo índice. Cada 15 s mira solo las sesiones cuyo transcript creció en los últimos 30 min (con sus subagentes) y las carpetas de proyecto cuyo listado cambió (una sesión nueva); cada 3 min recorre todas las carpetas de Claude. La copia que ve la interfaz se arma fuera del candado.
- **Repintado bajo demanda:** `egui` solo dibuja cuando llegan eventos del PTY, de los hilos o del usuario. Mientras algún agente está en *Working*, repinta a ~10 fps para animar el estado (o cada 0,5 s si `[ui] animations = false` o el sidebar está oculto).
- **Salida del PTY agrupada por panel (`pane::Wake`):** el hilo de cada panel manda un solo `Wakeup` hasta que la UI lo drena (los demás se descartan: el cuadro siguiente lee la grilla entera). Un panel en pantalla pide cuadro con el tope de `pane::RepaintClock` (~30 fps; ~60 fps durante 1 s después de teclear, hacer clic o usar la rueda); uno fuera de pantalla (otra pestaña, otra vista o la ventana escondida) despierta la UI cada 300 ms como mucho. Los paneles en pantalla son los que se pintaron en el último cuadro.
- **Tarjetas del sidebar en caché:** se rearman cuando sube `side_gen` (cambio de estado o título, foto del monitor, hooks, atascos, config o entrada del usuario), cuando cambian las pestañas o cada 1 s; las que quedan fuera del área visible no se dibujan. `git_info` publica cada `PaneGit` como `Arc` y solo reemplaza los que cambiaron, así que leerlo en cada cuadro no copia nada.

## Persistencia y almacenamiento

### Retomado de conversaciones

`state.json` guarda el árbol de pestañas y splits (`SavedNode`) junto con `{cwd, command, agent, session_id, profile, focused}` por panel.
- Al lanzar `claude`, `Pane::prepare_command` le asigna `--session-id <uuid>` y los hooks (`SessionStart`) actualizan el id si cambia durante la sesión (igual que los adaptadores de `agent_bridge.rs`).
- Al reabrir con `[terminal] restore_sessions = true`, `state::resume_command` ejecuta `claude --resume <id>` (o `claude --continue`), `codex resume --last`, `agy -c` o el comando original en su carpeta y con el mismo perfil de cuenta.

### Daemon dueño de los PTY (opcional)

Con `[daemon] enabled = true` (macOS y Linux), `nictalope daemon run` es dueño de los PTY y la app se conecta por un socket Unix en `<datos>/daemon/` (una conexión por panel). Al conectar recibe la salida reciente del panel (un búfer circular de `buffer_kib`, pasada por `vte` y limpia de consultas, avisos y portapapeles) y la repite en un `Term` nuevo; después, bytes crudos. `RemotePty` cumple lo que pide el `EventLoop` de alacritty, así que la grabación, las marcas, las imágenes y los avisos siguen igual. `state.json` guarda el id, la clave y el tamaño de cada panel en el daemon; si ya no está, se restaura como siempre. Cerrar un panel lo mata; cerrar la ventana desconecta lo que va al estado guardado. Un daemon de otra versión u otro binario se retira al abrir. **Seguridad:** otros usuarios quedan afuera, pero cualquier proceso con tu usuario puede leer y escribir los paneles desconectados; las verificaciones (uid, ejecutable, claves) no son una frontera. Decisiones y límites en el `//!` de `src/daemon.rs`.

### Archivos locales

- **En cada repo:** los puntos de control viven en `refs/nictalope/checkpoints/<clave>/<n>` (sin tocar el índice, la rama ni el stash). **Retención:** quedan los `keep` (20) más nuevos de cada sesión y una sesión sin puntos nuevos en `max_age_days` (14) se borra entera. La poda corre al guardar cada punto y, para los repos que dejas de usar, en un barrido en segundo plano al abrir la app sobre los repos anotados en `<datos>/checkpoint-repos.json` (los 100 más recientes; un repo que ya no existe o se queda sin puntos sale de la lista). Cada ref se borra con `git update-ref --stdin` solo si todavía apunta al commit listado. A mano: `nictalope checkpoints prune [--all] [--dry-run]`.
- **Configuración** (`~/.config/nictalope/` en macOS y Linux, `%APPDATA%\nictalope\` en Windows, o `NICTALOPE_CONFIG`):
  - `config.toml` (plantilla comentada; `⚙ Ajustes` edita claves puntuales con `toml_edit` sin borrar comentarios) y `mcp.toml`.
  - `prompts/*.md`, `workflows/*.toml` y `plugins/<nombre>/plugin.toml`.
- **Junto a cada repo:** los intentos viven en `<repo>-intentos/<slug>-<n>` con la rama `intento/<slug>-<n>`, y nada los borra solo. Al fusionar el elegido, la confirmación de descarte también lo trae marcado (su rama se borra con `branch -d`, que git rechaza si quedó algo sin fusionar). «Limpiar intentos viejos» (paleta, o «Revisar» junto al peso de `-intentos` en el panel de métricas) cruza `git worktree list --porcelain` con `git branch --merged` y lista los que llevan `attempts::STALE_DAYS` (14) días o más sin actividad: último commit de la rama, o la carpeta o el índice del worktree si son más nuevos. Vienen marcados solo los fusionados; los que tienen cambios sin commitear, están bloqueados o tienen un panel abierto no se tocan, y los comandos exactos se ven antes de correrlos.
- **Datos y estado** (`paths::data_dir()`: `~/Library/Application Support/nictalope/` en macOS, `$XDG_DATA_HOME/nictalope` en Linux, `%APPDATA%\nictalope` en Windows, o `NICTALOPE_DATA_DIR`; escritura atómica `tmp + rename` con permisos `0600` en Unix):
  - `state.json` (cada 3 s si cambió y al salir), `updates.json`, `attempts.json` (grupos de intentos), historial del compositor (`prompt-history.json`) y aprobaciones SHA-256 de plugins y `.nictalope.toml` (`plugins-approved.json`, `trusted-layouts.json`; al confiar un archivo se borran las entradas de rutas que ya no existen).
  - **Limpieza desde el panel de métricas** (siempre con una confirmación que muestra las rutas y el tamaño): `pasted-images/`, `flight/` y `voice/`, y los restos de más de 1 h que ya nadie usa: `updates/stage-*`, `daemon/daemon.log` (se vacía, no se borra), `$TMPDIR/nictalope-cdp-*` cuyo Chromium ya no corre y `$TMPDIR/nictalope-cp-*.index`; cada ruta se vuelve a comprobar justo antes de borrarla. `metrics-index.json` no se ofrece: guarda historia de costo que los transcripts ya no tienen. Las notas se guardan con `tmp + rename`.
  - `daemon/` (si el daemon está prendido): socket y clave (`0600`, carpeta `0700`), candado y `daemon.log`.
  - `metrics-index.json` (`0600`, se escribe como mucho cada 5 min y al cerrar): offsets por transcript, cubetas por hora y por rama, y las claves de respuestas ya contadas (`seen`). **Retención:** cada clave guarda el último día en que se leyó y cada transcript el primer día que contiene; las claves anteriores al transcript más antiguo que sigue existiendo se descartan (un transcript que se relee desde el inicio sigue existiendo, así que no cuenta dos veces), y las filas por hora de más de 90 días se juntan en una por día local. La historia de costo se conserva aunque Claude Code borre los transcripts.
  - `secrets.json` (solo nombres y notas; los secretos viven en el llavero del sistema vía `keyring`).
  - `metrics-index.json`, `flight/<sesión>.jsonl`, `schedule-log.jsonl` (y su candado de líder), copias temporales de imágenes pegadas y archivos generados por sesión en `hooks/` y `mcp/`.
  - **Retención de `flight/`** (carpeta `0700`, archivos `0600`): cada registro se recorta a su último MiB al pasar de 2 MiB (a un temporal que después se renombra, así nunca queda a medias); al abrir la app se borran los que no se escriben hace 60 días y después los más viejos hasta que la carpeta quede bajo 64 MiB.

## Decisiones

- **`eframe`/`egui` + `glow`:** OpenGL en vez de `wgpu` mantiene la huella gráfica cerca de ~100 MB (frente a ~175 MB), con `accesskit` integrado y emoji a color con la feature `color_fonts` de `epaint` (sin un segundo shaper ni atlas propio; ver `glyphs.rs`).
- **El grupo egui se sube junto y a mano donde Dependabot no llega:** `eframe` (las dos entradas de `Cargo.toml`, la general y la de Linux), `epaint`, `epaint_default_fonts` y `egui_commonmark` van en el mismo PR, y el `harfrust` de `[dev-dependencies]` va a la versión que pida `epaint` (`cargo tree -i harfrust`) para que los tests de `glyphs.rs` moldeen como la app. Al subir, conviene correr `scripts/ui-smoke.sh` con el binario de antes y el de después y comparar las capturas: en 0.38, por ejemplo, el texto dentro de los botones se alinea distinto y las ventanas hijas heredan la transparencia de la principal, y egui_commonmark 0.27 dejó en 0 el espacio entre columnas de las tablas (el lector y Notas pasan `table_column_spacing`).
- **Ventanas hijas con `transparent` explícito:** desde eframe 0.38, un `ViewportBuilder` sin `with_transparent` hereda el de la ventana principal. La terminal rápida (`quick_view.rs`) pide `with_transparent(false)` porque no tiene el desenfoque de la principal, y el fondo de demo (`translucency_view.rs`) también lo fija.
- **`alacritty_terminal` envuelto, no bifurcado:** la grabación `.cast`, `OSC 7501` de `agy`, los avisos `OSC 9/99/777`, el reemplazo de `OSC 133` y las imágenes kitty/sixel viven en `RecPty` antes del parser VT.
- **Sin runtime asíncrono ni TLS propio:** hilos nativos + canales estándar, `tungstenite` síncrono para el servidor IDE y `curl` del sistema para las dos únicas salidas opcionales de red (`updates.rs` una vez al día y avisos push `ntfy` opt-in). Cero telemetría.
- **Configuración ajena intacta:** hooks, servidores MCP, integración de shell y perfiles de cuenta se inyectan por bandera o entorno de sesión sin escribir en `~/.claude/settings.json`, `~/.codex` ni `~/.zshrc`.

## Desarrollo

- `NICTALOPE_CONFIG` y `NICTALOPE_DATA_DIR` redirigen archivos de configuración y datos para pruebas aisladas.
- `NICTALOPE_LAUNCH`, `NICTALOPE_CWD`, `NICTALOPE_KEYS`, `NICTALOPE_TYPE='texto\n'` y `NICTALOPE_SCREENSHOT=/tmp/x.bmp` automatizan paneles y guardan capturas de la propia ventana sin permisos de grabación de pantalla.
- `NICTALOPE_WINDOW_POS=x,y` abre la ventana en esa posición (`scripts/ui-smoke.sh` la usa para correr escenarios en paralelo sin que una ventana tape del todo a otra).
- `NICTALOPE_HOOK_LOG`, `NICTALOPE_AGY_OSC_LOG`, `NICTALOPE_IDE_DEBUG=1` y `NICTALOPE_A11Y_LOG=1` registran el tráfico de los puentes y del árbol de accesibilidad.
