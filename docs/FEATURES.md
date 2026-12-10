# Funciones de nictalope

**Español** · [English](FEATURES.en.md) · [← README](../README.md)

![nictalope: Claude Code a la izquierda, los tests a la derecha, y el sidebar con las sesiones, la tarea de cauce, el perfil y las mascotas](img/hero.webp)

<p align="center"><i>Claude Code trabajando en vista dividida junto a los tests. El sidebar muestra cada sesión con su estado exacto, la tarea que tiene tomada en cauce y el perfil de cuenta, y la barra de abajo las cuotas reales de 5 h y 7 días.</i></p>

## Qué hace hoy

- **Emulador y entrada moderna:** `alacritty_terminal` con ANSI/256/truecolor, imágenes por el protocolo gráfico de kitty y sixel (`[images]`), emoji a color y ligaduras opt-in (`[font] ligatures`), negrita real, subrayados con estilo y color, scrollback, doble/triple clic, *bracketed paste*, IME para teclas muertas (`´ ¨ ñ`), protocolo de teclado kitty (`⇧⏎`, `Esc`, `Tab` y `Ctrl+letra` sin ambigüedad) y ratón SGR (`⇧ + arrastrar` selecciona igual).
- **Avisos de escritorio desde el terminal:** los programas pueden mandar notificaciones con OSC 9, 99 y 777 (máximo 3 seguidos por panel y el número del panel al frente del título, para que nadie se haga pasar por nictalope; `[notify] osc = false` los apaga).
- **Notificaciones que llevan a la conversación (macOS):** salen con el ícono de nictalope y al hacerles clic traen la ventana y enfocan el panel que avisó (aprobaciones, «terminó», atascado, presupuesto, OSC y `nictalope notify`). La primera vez macOS pide permiso; sin él, o fuera de `nictalope.app`, se mandan como antes con `osascript`.
- **Mascota y colores de los avisos:** en **Ajustes › Avisos** eliges la mascota de las notificaciones (la del sidebar, otra o ninguna) y un color por tipo: te necesita (amarillo), terminó (verde), error (rojo) e info (azul). En macOS la notificación lleva una miniatura con la mascota sobre el color de su tipo, y el aviso de la app usa el mismo color y la misma mascota (`[notify] pet` y `color_*`).
- **Navegación en pantalla:** marcas de prompt OSC 133 (`⌘↑`/`⌘↓`, `⌘⇧G`, aviso en comandos largos), búsqueda en el historial (`⌘F`), links OSC 8 y `archivo:línea` (`⌘ + clic`), selección rápida (`⌘E`), arrastrar archivos e imágenes y miniaturas sobre `[Image #1]`.
- **Paneles y ventana:** pestañas reordenables, splits arrastrables, vista dividida soltando pestañas o tarjetas del sidebar en cualquier borde, visor de navegador integrado por CDP (`⌘⇧I`) con «Elegir» (`⌘⇧C`: clic en un elemento de la página y le mandas al agente su selector, HTML, estilos y una captura, con lo que hay que cambiar), notas y checklists en markdown por proyecto o generales (`⌘⇧J`), panel lateral de métricas de sistema y espacio (RAM, CPU por panel, disco de proyectos abiertos con `target/` y `node_modules/`, limpieza con confirmación de caché y restos temporales de Níctalope y tiempos de sesión, acoplable a derecha o izquierda con `⇄`), 8 distribuciones (`[layout] default`), layouts por repo (`.nictalope.toml`), terminal rápida global (`[quick_terminal]`) y fondo translúcido con desenfoque en macOS y Windows 11.
- **Agentes y continuidad:** detecta `claude`, `codex`, `agy`, `gemini`, `opencode`, `aider`, `cursor-agent` y `copilot`, y también Amp, Goose, Qwen Code, Crush, Droid, Cline, Kilo Code, Auggie, Kimi, Kiro, Continue (`cn`), Grok, Vibe, Codebuff, Plandex, OpenHands, Devin for Terminal, Hermes Agent, MiMo Code, OpenClaude, CodeBuddy Code, Command Code (`commandcode`) y Freebuff (también bajo node/bun/python; Goose cuenta solo con `session`, `run`, `web` o sin subcomando, para no confundirlo con las migraciones de pressly/goose; el puente completo es para Claude, Codex, `agy` y `opencode`, y en los demás el estado sale de la pantalla). Los instalados se ofrecen en la bienvenida, en «Nueva tarea» y en los intentos; al cerrar pregunta si deseas conservar o descartar tus datos (`[terminal] on_close = "ask" | "keep" | "discard"`), retoma conversaciones de Claude con `--session-id` / `claude --resume` y, si la app se cierra inesperadamente, reabre automáticamente con el último estado guardado.
- **Terminal web remota local (LAN y Tailscale):** controla tus sesiones y aprueba permisos desde el celular en tu propia red sin pasar por la nube (`[remote]`, QR + token de un solo uso y acceso desde `⌘P` o la barra de estado). La pestaña **Tareas** lista tus tareas con el estado de su agente y su diff, muestra el diff y los commits de cada una (con los secretos tapados) y, con `allow_spawn`, crea una nueva en el repo de un panel con su primer prompt. Con `[integrations.push] click = true`, tocar un aviso de ntfy abre el remoto (el enlace va sin el token). Para seguir una sesión de Claude desde cualquier red, el menú del panel tiene «Seguir en el teléfono», que le manda `/remote-control` (Remote Control de Claude: pasa por Anthropic y pide login de claude.ai).
- **Modo voz y Nocturnal Iris:** dictado por micrófono y lectura en voz alta de respuestas de agentes tanto en escritorio (con visualizador animado Nocturnal Iris y asistente de voz nativo en macOS) como desde el móvil (`[voice]`, `⌘P` o la barra de estado).
- **Procesos que sobreviven al cierre (opcional, macOS y Linux):** con `[daemon] enabled = true`, un daemon es dueño de los PTY; cerrar la ventana solo desconecta, y al reabrir cada panel vuelve a su lugar con lo último de su pantalla y su proceso corriendo (`nictalope daemon list | stop`). Mientras la ventana está cerrada, cualquier programa con tu usuario puede leer y escribir esos paneles ([SECURITY.md](../SECURITY.md)).
- **Puente local con token por panel (`127.0.0.1`):** estado exacto, bandeja «Te necesitan» y archivos editados en Claude Code, Codex, `agy` (permisos vía `OSC 7501` validados en pantalla) y `opencode`; cuotas reales de 5 h y 7 días, tareas, subagentes, `claude agents` en segundo plano, Claude como IDE (diffs nativos y `⌘⌥K`) y avisos de escritorio o ntfy.
- **Sidebar y vigilancia:** tarjetas por proyecto con rama/worktree, PR + CI (`gh`), puertos activos, costo de la rama (o del PR, sumando sus ramas y worktrees), tokens y alerta de contexto (`/compact`), choques entre agentes (si otro agente ya editó un archivo, Claude te pregunta antes de pisarlo: `[integrations.claude] clash_guard`), detector de agente atascado y gestión de tareas de `cauce` (incluido `ops done`).
- **Revisar, escribir, medir y compartir:** diff con comentarios por línea (`⌘⇧R`) y commit, push y PR desde ahí, compositor con `@archivos`, biblioteca e historial (`⌘⇧E`), lector markdown (`⌘⇧M`), línea de tiempo (`⌘⇧L`), grabación asciicast (`⌘⇧O`), tarjeta PNG, resumen de la semana en tarjeta (tokens y costo contra la semana anterior, una barra por día y los proyectos con más uso; ⌘P › *Resumen de la semana* o el panel de métricas) y métricas locales (`⌘⇧U`).
- **Automatización y extensión:** difusión, cola, relevo, tareas en su worktree desde un nombre o un issue (`⌘⌥N`), mismo prompt a 2–4 agentes en worktrees persistentes (`⌘⇧N`), API CLI (`split | send | read-screen | notify | list`), horario programado (`[[schedule]]`) con modo despierto (`[awake]`), flujos TOML, MCP compartido (`mcp.toml`) y plugins declarativos aprobados por hash (Playwright y Archify incluidos).
- **Cuentas y seguridad local:** perfiles por panel o carpeta (Claude + Codex + `gh` + git) con la última cuota de cada cuenta en «Nueva sesión» y «Abrir con otro perfil» en la tarjeta, bóveda en el llavero del sistema (`secret:nombre`), guardia de secretos en pantalla y al copiar/pegar/enviar, confirmación de pegado multilínea, control de OSC 52 y archivos de estado `0600` ([SECURITY.md](../SECURITY.md)).
- **Personalización y accesibilidad:** panel de Ajustes en vivo (`⌘,`) que preserva comentarios en `config.toml` (con recarga en caliente), 8 diseños, 8 temas, 17 mascotas + `[[pet.custom]]`, español/inglés/portugués, lectores de pantalla (AccessKit) y aviso opcional de versiones.

## Así se ve

### Te necesitan: aprueba desde el sidebar
Cuando un agente pide permiso, aparece en el sidebar con **Permitir**, **En la sesión** y **Denegar**, sin buscar en qué pestaña está. Si no respondes, el agente pregunta en su terminal como siempre.

<p align="center"><img src="img/approvals-card.webp" width="380" alt="Tarjeta Te necesitan con un pedido de Write"></p>

![Claude pide permiso para crear un archivo y nictalope lo muestra en la bandeja](img/approvals.webp)

### Rama, PR, puertos y contexto en cada tarjeta
Cada tarjeta del sidebar dice:
- en qué rama está el panel (`⧉` si es un worktree);
- si esa rama tiene un PR abierto y cómo va su CI (`✓` `✗` `●`); clic en el PR lo abre en GitHub;
- qué puertos dejaron escuchando sus procesos; clic en uno abre `http://localhost:PUERTO`;
- cuánto lleva gastado Claude en esa rama.

Todo se consulta en segundo plano (el PR con `gh`, si tienes sesión) y cada dato se apaga en `[sidebar.git]`.

Cuando la conversación pasa el 80 % de su ventana de contexto (`[sidebar] context_warn`), la tarjeta avisa en naranja y ofrece mandarle `/compact`. Cada carpeta del sidebar tiene además un **＋** (o clic derecho › *Nueva sesión de Claude aquí*).

![Tarjetas del sidebar con rama, PR y su CI, puertos y costo](img/sidebar-git.webp)

### Avisa cuando un agente da vueltas
nictalope lee de a poco el transcript de cada sesión de Claude Code y marca la tarjeta cuando el agente se atasca en el turno actual:
- la misma herramienta con la misma entrada 4 veces;
- el mismo error 4 veces (normalizando números, horas y rutas temporales);
- 150k tokens de salida o 20 minutos sin editar ningún archivo.

Con clic derecho le mandas «Para y dime qué intentaste y qué falló» o ignoras el aviso. Se limpia solo al editar un archivo o empezar otro turno. Los umbrales van en `[stuck]`.

![Tarjeta de un agente atascado con el motivo del aviso](img/stuck-agent.webp)

### Busca lo que sea con Ctrl+Espacio
Acciones, sesiones, archivos, temas, distribuciones, mascotas, idiomas, flujos, plugins, secretos y servidores MCP (`Ctrl+Espacio` o `⌘P`). Admite prefijos (`>` acciones, `@` sesiones, `/` archivos, `#` temas); si eliges un archivo con Claude en el panel inserta `@ruta`, y en un shell pega la ruta.

| Archivos | Temas |
|---|---|
| ![Barra de búsqueda con archivos de src](img/palette.webp) | ![Barra de búsqueda filtrando temas](img/palette-themes.webp) |

### Busca, abre y copia sin soltar el teclado
- **⌘F** busca en todo el historial, con contador de coincidencias (`Enter` anterior, `⇧Enter` siguiente).
- **⌘ + clic** (`Ctrl + clic` en Linux/Windows) abre URLs y enlaces OSC 8 en el navegador, y `archivo:línea:columna` en tu editor (VS Code, Cursor, Zed o `[terminal] editor`).
- **⌘E** pone una etiqueta sobre cada link, ruta, hash o IP visible: la letra lo copia y en mayúscula lo pega en el prompt.
- **Arrastra archivos o imágenes** sobre un panel y su ruta escapada queda en el prompt.
- **Ves lo que pegaste:** al pegar una imagen (`⌃V` o `⌘V`) o soltarla sobre el panel, queda en una tira inferior mientras escribes el prompt y su miniatura aparece encima del marcador `[Image #1]`; al pasar el ratón se agranda y con un clic se abre (Ajustes › Ventana o `[terminal] image_previews` e `image_strip`).

![Búsqueda en el historial con las coincidencias resaltadas](img/search.webp)

![Selección rápida: una etiqueta sobre cada ruta, link, hash e IP](img/hints.webp)

![Miniaturas de dos imágenes pegadas sobre sus marcadores [Image #1] y [Image #2], con la primera agrandada](img/image-previews.webp)

![Tira inferior de imágenes pegadas mientras escribes el prompt, sin tapar el texto y con vista ampliada al pasar el ratón](img/image-strip.webp)

### Salta entre comandos y copia su salida
nictalope reconoce las marcas de prompt OSC 133, y en zsh y bash las inyecta sin tocar tu `~/.zshrc` ni `~/.bashrc` (`[shell] integration = false` lo apaga).
- **⌘↑ y ⌘↓** saltan al prompt anterior o siguiente.
- **⌘⇧G** copia la salida del último comando; **clic derecho** copia la del comando bajo el ratón, aunque ya esté en el historial.
- Si un comando tarda más de 15 s y estás en otra ventana, avisa al terminar con su código de salida (`[shell] notify_after_secs`).
- Dibuja subrayados ondulados, dobles, punteados y rayados con su color propio.

![Marcas de prompt: saltar entre comandos y copiar la salida de uno](img/shell-marks.webp)

### Tapa las API keys antes de que se escapen
Reconoce en local keys de GitHub, OpenAI, Anthropic, AWS, Slack, Google y Stripe, claves privadas PEM, JWT y asignaciones `*_KEY=valor` / `TOKEN` / `SECRET` / `PASSWORD` con valor aleatorio, y las dibuja tapadas (`ghp_••••2Ua4`).
- **⌘⌥V** (o `⌘ + clic` sobre una) las muestra unos segundos.
- Antes de copiar, pegar o mandar una a un agente (compositor, difusión, acciones de plugins, `nictalope send`), pide confirmación y ofrece mandarla tapada.
- `nictalope read-screen`, los lectores de pantalla y las notificaciones también las reciben tapadas. Se configura con `mask` y `warn` en `[secrets]`.

![Guardia de secretos: una key tapada en pantalla y el aviso antes de pegarla](img/secret-guard.webp)

### Revisa lo que hizo el agente y coméntale por línea
**⌘⇧R** (o clic derecho › *Revisar cambios*) abre el diff de todo lo que cambió en el repo desde que arrancó la sesión de Claude, incluido lo ya commiteado (en otros agentes o shells compara contra `HEAD`). Los archivos tocados por ese agente van primero, con filtro propio.
- **Clic en una línea** la comenta (los borradores se conservan por panel); **doble clic** la abre en tu editor.
- **Enviar al agente** manda todos los comentarios en un solo prompt con `archivo:línea` y el fragmento de código.
- **Commit…** (o ⌘P › *Commit, push y PR…*) elige los archivos, pide el mensaje y hace commit, push y el PR (`gh pr create`, con la plantilla del repo y opción de borrador), con los comandos exactos a la vista antes de correrlos. Si estás en la rama principal, propone una rama nueva sacada del mensaje (`feat(x): algo` → `feat/algo`). Corre con la identidad de git y la cuenta de `gh` del perfil del panel; si un comando falla, muestra cuál y lo que dijo, y lo anterior queda hecho. `[review] ship = false` lo apaga y `pr_draft = true` abre los PR en borrador.
- **Del PR…** (en la revisión o en la tarjeta de la tarea, con un PR abierto; también ⌘P) junta lo que dice el PR: los hilos de revisión sin resolver con su `archivo:línea`, los comentarios y los checks en rojo con las últimas 80 líneas de su log (`gh run view --log-failed`). Marcas lo que quieres y va al agente en un solo prompt, con los secretos tapados.

![Revisión de cambios con comentarios por línea](img/review.webp)

### Escribe prompts largos sin pelear con la TUI
**⌘⇧E** abre un editor multilínea sobre el panel:
- **`@` menciona archivos** con búsqueda difusa; si tenías texto seleccionado en el terminal, entra citado.
- **Biblioteca** (`~/.config/nictalope/prompts/*.md`, prompts de plugins y comandos `/nombre` de Claude) e **historial** de envíos.
- **⌘⏎ envía** (o **Encolar** si el agente está trabajando); **Esc** guarda el borrador de ese panel.

![Compositor de prompts con @archivo](img/compose.webp)

### Lee las respuestas en markdown y mira la línea de tiempo
- **Lector en markdown (⌘⇧M):** muestra las respuestas de Claude con títulos, tablas y bloques de código completos con botón de copiar (`←` / `→` cambian de turno y se actualiza solo).
- **Vista previa de archivos `.md`:** ⌘ + clic en la ruta de un `.md` en el terminal (`docs/IDEAS.md`) lo abre con formato en el mismo lector, sin salir de nictalope: títulos y negritas en color, enlaces que se abren ahí mismo (con «← Volver»), recarga sola si el archivo cambia y botón «Abrir en el editor». Con `archivo.md:12` sigue abriendo el editor; `[terminal] markdown_preview = false` lo apaga.
- **Grabadora de vuelo (⌘⇧L):** dibuja la sesión como línea de tiempo (tramos trabajando, esperando e inactivo; cada herramienta con comando, duración y error; tus mensajes y tokens por turno). Clic en un mensaje lo abre en el lector.

![Lector en markdown con tabla y bloque de código](img/reader.webp)

![Grabadora de vuelo: la línea de tiempo de una sesión de Claude](img/flight.webp)

### nictalope como IDE de Claude y puente para Codex, agy y opencode
El `claude` abierto desde nictalope recibe hooks, `statusLine` (`--settings`, sin tocar tu `settings.json`) y un servidor WebSocket local (`~/.claude/ide/`, `/ide` muestra «nictalope»):
- **Estado exacto, cuotas reales (5 h y 7 días), tareas, subagentes y sesiones en segundo plano** (`claude agents`, con botón para `claude attach`), más aviso si dos paneles editan el mismo archivo y notificaciones opcionales al celular vía [ntfy](https://ntfy.sh) (`[integrations.push]`).
- **Diffs y contexto de IDE:** con `--permission-mode default`, cada edición llega como diff nativo con **Aceptar** (`⌘⏎`) y **Rechazar** (`⌘⌫`); **⌘⌥K** manda a Claude la selección del terminal o una línea de la revisión (`[integrations.claude]`).
- **Codex, `agy` y `opencode`** usan el mismo puente sin tocar su configuración global (`[integrations.agents]`): hooks por `-c` en Codex, carpeta temporal con `--add-dir` en `agy` y plugin por entorno en `opencode`. Los tres reportan estado, archivos editados, último mensaje, tokens y costo por sesión, y pedidos de permiso en «Te necesitan» (`agy` por `OSC 7501`, verificando que coincida con el prompt en pantalla antes de mostrarlo o responder; su menú se lee por la estructura, en inglés, español o portugués).

![Diff de Claude en nictalope con Aceptar y Rechazar](img/claude-ide.webp)

![Un pedido de permiso de agy en la bandeja Te necesitan](img/agy-approvals.webp)

### Los agentes manejan la terminal
Desde cualquier panel, un agente o script puede abrir paneles, escribir en ellos, leer su pantalla, avisar y listar lo abierto:

```bash
nictalope split -- npm run dev                # abre un panel al lado e imprime su id
nictalope send --pane 5 --enter "npm test"    # escribe y pulsa Enter
nictalope read-screen --pane 5 --lines 100    # lee pantalla e historial en texto plano
nictalope notify "Listo" "los tests pasan"    # notificación del sistema
nictalope list --json                         # paneles abiertos
nictalope task new "Arreglar el login" --prompt "…"   # una tarea con su worktree y su agente
nictalope wait --pane 7                       # espera a que ese agente termine su turno
```

Un agente coordinador reparte trabajo en tareas (`[api] create_tasks`, la primera de cada panel la confirmas tú) y
las sigue con `task list` y `wait`. Lo mismo está como herramientas MCP con `nictalope mcp` (`[api] mcp = true` se
lo pasa a Claude y Codex).

Viaja por el canal local (`127.0.0.1`) y **cada panel recibe su propio token** al abrirse (revocado al cerrarlo), así que ningún panel puede hacerse pasar por otro. Leer o escribir en paneles ajenos viene apagado (`read_other_panes = false`, `send_other_panes = false`; los paneles creados por ese mismo panel con `nictalope split` sí cuentan como suyos) y se cambia en **⚙ Ajustes › Privacidad** o `[api]`. Detalle en [docs/API.md](API.md).

![Un agente abre un panel, le manda los tests y lee su salida](img/api.webp)

### Orquestación, intentos en paralelo y layouts por proyecto
- **Difusión, cola y relevo:** `⌘ + clic` (`Ctrl + clic` en Linux/Windows) elige tarjetas en el sidebar para enviarles el mismo texto con confirmación previa; el compositor encola prompts mientras el agente trabaja; clic derecho › *Pasar la última respuesta a…* se la manda a otro panel.
- **Layouts por proyecto (`.nictalope.toml`):** pestañas, splits, comandos y perfil listos para abrir desde el sidebar tras revisar y confiar en el archivo ([docs/LAYOUTS.md](LAYOUTS.md)).
- **Verificar al terminar el turno:** con `[verify] command = "cargo test -q"` en el `.nictalope.toml` (confiado), nictalope corre la verificación aparte cada vez que un agente termina un turno; si falla, un clic le manda al agente el final de la salida, con los secretos tapados.
- **Puntos de control por turno:** en cada turno de cualquier agente se guarda el árbol de trabajo en `refs/nictalope/checkpoints` sin tocar el índice, la rama ni el stash; desde la grabadora de vuelo o el menú del panel se restaura uno, con vista previa. Quedan 20 por sesión y las sesiones sin turnos en 14 días se borran, también en los repos que dejas de usar (`nictalope checkpoints prune [--all] [--dry-run]` lo hace a mano).
- **Freno de gasto por panel (`[budget] session_usd`):** con el costo de Claude, Codex, `agy` u `opencode`, aviso al 80 % y, al 100 %, la sesión queda retenida (permisos, cola, relevos y `nictalope send`) hasta subir el presupuesto o elegir «Seguir».
- **Tareas (⌘⌥N, ⌘P › *Nueva tarea…* o «＋ Tarea» en el sidebar):** una tarea es un worktree con su rama y su agente. Se crea desde un nombre o desde un issue de GitHub (lista de `gh issue list`, con filtro); del issue, el título y el cuerpo van como primer prompt, que ves y editas antes de crearla. Se crea en `<repo>-tareas/<nombre>` con la rama `feat/<nombre>` (o `feat/<n.º>-<título>`), con el agente que elijas y el perfil que le toca a esa carpeta, y copia los `.env` del repo (`[tasks] copy`) para que arranque. Cada tarea es una tarjeta en el sidebar con el estado del agente, el diff (`+/−` y archivos), el PR con su CI y sus puertos (clic en uno lo abre en el visor), y botones para **Revisar** (⌘⇧R), **Commit…** (commit, push y PR) o **Abrir** de nuevo su agente. Con `[triggers]` (apagado por defecto) llegan solas como propuestas: issues con una etiqueta, el CI en rojo del PR de una tarea o un webhook local en `127.0.0.1` (para reenviar Slack, Sentry…), y cada una abre «Nueva tarea» ya rellena para que la confirmes. Las tareas sobreviven al cierre de la app; cuando GitHub dice que el PR se fusionó, la tarjeta ofrece **Archivar**: cierra su panel, quita el worktree y la rama local, con los comandos a la vista y siempre con confirmación.
- **Mismo prompt a varios agentes (⌘⇧N):** lanza la misma tarea en 2–4 agentes (Claude, Codex, `agy`, `opencode`), cada uno en su worktree (`<repo>-intentos/<slug>-<n>`, rama `intento/<slug>-<n>`). Compara sus diffs, fusiona el elegido (`git merge --no-ff`) mostrando antes los comandos exactos y descarta el resto; los grupos sobreviven al reinicio. Al fusionar ofrece quitar también el worktree del elegido, y **Limpiar intentos viejos** (paleta, o «Revisar» junto al peso de `<repo>-intentos` en el panel de métricas) lista los que llevan 14 días o más sin actividad, marca solo los ya fusionados y muestra los comandos antes de quitar nada.

![Layout del proyecto con Claude, el dev server y los tests](img/layout-proyecto.webp)

![Comparar los intentos de varios agentes](img/intentos.webp)

### Grabar, compartir, flujos y métricas
- **Grabar (⌘⇧O) y compartir:** graba el panel en [asciicast v3](https://docs.asciinema.org/manual/asciicast/v3/) en `~/Movies/nictalope`, con un marcador por cada evento del agente (prompt, permiso, subagente, compactación y fin de turno) para saltar entre capítulos en el reproductor (asciinema 3.0 o más nuevo) (`~/Videos/nictalope` en Linux/Windows; lo tecleado no se graba salvo `[recording] input = true`). «Compartir esta sesión» guarda en `~/Pictures/nictalope` y copia al portapapeles una tarjeta PNG con agente, modelo, duración, tokens, costo, archivos y mascota.
- **Flujos guardados:** comandos con `{{parámetros}}` en `~/.config/nictalope/workflows/` o `.nictalope/workflows/` del repo, ejecutables desde `⌘P` ([docs/WORKFLOWS.md](WORKFLOWS.md)).
- **Métricas (⌘⇧U):** indexa en segundo plano los transcripts de `~/.claude` y de cada perfil para mostrar tokens y costo estimado por día, proyecto, modelo, agente y perfil, con ventanas de 5 h y 7 días (`[metrics.prices]`).

![Tarjeta para compartir una sesión](img/share-card.webp)

![Métricas de uso de Claude Code](img/metrics.webp)

### Plugins: suma lo que quieras sin que pese
Un plugin es una carpeta con `plugin.toml` en `~/.config/nictalope/plugins/` ([docs/PLUGINS.md](PLUGINS.md)). Sin motor de scripts: declara comandos externos, acciones o pedidos al agente (`prompt` / `ask`) en `⌘P`, servidores MCP, prompts para el compositor, hooks ante eventos (`stop`, `file_edit`, `permission`), segmentos en la barra de estado, variables `env` y patrones de archivos generados (`[[outputs]]`) para ofrecer abrirlos cuando están listos. Nada corre sin tu aprobación explícita (revalida si cambia algún archivo).

```bash
nictalope plugin add playwright   # incluidos: playwright y archify (también acepta carpeta o URL git)
nictalope plugin add archify
nictalope plugin list             # también: approve | enable | disable | revoke | remove <nombre>
```

**Playwright** suma tests con UI, `codegen`, el último reporte y `@playwright/mcp` en modo headless con visor integrado por CDP (`⌘⇧I`, `[browser]`), donde ves e interactúas con la página, `localhost`, `playwright test --ui` o `show-report` sin ventanas sueltas. **[Archify](https://github.com/tt-a1i/archify)** instala el skill solo en el proyecto actual y le pide al agente diagramas HTML interactivos del repo, de la rama o de una pregunta, avisando con un botón para abrir el HTML apenas queda escrito. También se gestionan desde **⚙ Ajustes › Plugins**.

![Acciones de Playwright en la barra de búsqueda](img/plugins.webp)

### Terminal rápida con un atajo global
Un atajo del sistema (`⌃\`` por defecto; `Ctrl+\`` en Linux/Windows) baja una terminal desde el borde superior encima de cualquier app y al repetirlo devuelve el foco a donde estabas (`Esc` también la esconde si el shell está en su prompt). Viene apagada para no pisar atajos de otras apps: actívala y graba otro atajo (p. ej. `⌥Espacio`) en **⚙ Ajustes › Privacidad** o `[quick_terminal]`. Sin activarla igual abre desde `⌘P`. En macOS no pide permisos de accesibilidad; en Linux funciona en X11 y en Wayland (mediante el portal XDG `GlobalShortcuts` de GNOME, KDE o Hyprland; si el escritorio no lo ofrece, avisa). Baja y sube deslizándose en 180 ms (respeta «Reducir movimiento» de macOS; `[quick_terminal] animate = false` la saca de una).

![Terminal rápida bajando desde el borde superior de la pantalla](img/quick-terminal.webp)

### Ajustes en vivo, diseños y distribuciones
**⚙ Ajustes** (`⌘,`) reúne nueve secciones: **Diseño** (8 diseños —Nictálope, Papel, Neón, Mínimo, Vidrio, Retro, Nórdico y Pastel— que se previsualizan en toda la ventana al pasar el ratón), **Distribución** (Clásico, Enfoque, Compacto, Sidebar a la derecha, Destacado, Columnas, Mosaico 2×2 y Pila, para la pestaña actual o para pestañas nuevas con `[layout] default`), **Colores**, **Mascota**, **Ventana**, **Privacidad**, **Claves**, **Horario** y **Plugins**. «Guardar» modifica en `config.toml` únicamente las claves tocadas, conservando tus comentarios; `Esc` revierte.

![Panel de ajustes con la galería de diseños](img/settings.webp)

![Distribución Destacado con tres paneles y la galería de distribuciones](img/layouts.webp)

**Compacto** deja el sidebar como un riel de solo íconos (`[sidebar] style = "rail"`, `⌘⌥B` alterna con el normal): una fila por panel con el ícono del agente en el color de su estado (trabajando, esperándote, listo, atascado, contexto alto, pide permiso), un punto si te necesita y la tarjeta completa en el tooltip; respeta el lado (`side`) y la transparencia.

![Riel de solo íconos con siete paneles en estados distintos: inactivo, trabajando, pide permiso, listo, contexto alto, atascado y esperando](img/sidebar-rail.webp)

### Horario y modo despierto
Las ventanas de 5 h del modelo empiezan con tu primer mensaje. Con `[[schedule]]`, nictalope manda uno corto a la hora programada: en `mode = "oneshot"` lanza un proceso barato sin herramientas ni MCP (`claude -p` con haiku, respetando el perfil); en `mode = "pane"` abre un panel nuevo en esa carpeta sin tocar paneles existentes. Si la app estaba cerrada o el equipo dormido y pasó `grace_mins`, queda «saltado» (no dispara tarde), y con varias ventanas abiertas solo una ejecuta. La vista **Horario** (`⌘P` o Ajustes › Horario) muestra tu jornada, las ventanas de 5 h, la próxima corrida y «Probar ahora»; en CLI: `nictalope schedule list | run <nombre o id>` (`run` solo con los `oneshot`).

El **modo despierto** (`☕` en la barra de estado, Ajustes › Horario o `[awake] mode = "off" | "on" | "auto"`; un clic en el `☕` pasa de apagado a siempre y a auto, y mientras actúa se ve como una pastilla «☕ despierto» en el color de acento) inhibe el reposo por inactividad mientras trabaja un agente o se acerca un activador (IOKit en macOS, `SetThreadExecutionState` en Windows, `systemd-inhibit` en Linux) y se libera solo al cerrar.

![Horario con la jornada y las ventanas de 5 h](img/schedule.webp)

### Transparencia, temas, mascotas, idiomas y lector de pantalla
- **Fondo translúcido:** `[window] opacity` de `0.3` a `1.0` (0–70 % de transparencia en Ajustes › Ventana) manteniendo el texto opaco; `blur = true` desenfoca el fondo en macOS y en Windows 11 22H2+ (Acrylic o Mica con `[window] backdrop`; en Windows 10 y Linux solo hay opacidad), y en Linux/Windows activarlo o bajar de `1.0` la primera vez pide reiniciar.
- **8 temas en vivo (`⌘⌥T`):** `nictalope` (por defecto), `grafito`, `tokyo-night`, `catppuccin-mocha`, `gruvbox-dark`, `dracula`, `nord` y `github-light`, combinables con `[colors]`.
- **17 mascotas en pixel art:** `buho`, `gato`, `zorro`, `fantasma`, `robot`, `perro`, `pinguino`, `rana`, `pulpo`, `capibara`, `ajolote`, `mapache`, `dragon`, `conejo`, `panda`, `tortuga` y `abeja`, dibujadas a 24×24 con luz y sombra (en `assets/pets/`). Caminan con un ciclo de cuatro pasos que acelera y frena, respiran, mueven la cola, las orejas o las alas, bostezan y se echan para dormir, y al despertar se estiran. Los ojos siguen al cursor y, cuando un agente pide permiso, miran la tarjeta «Te necesitan». Si les pasas el cursor por encima de un lado a otro, las acaricias y sueltan corazones. Reaccionan a los agentes: tiemblan con un «!» cuando uno pide permiso, sudan si uno se atasca, celebran con confeti cuando uno termina y saludan según la hora. También avisan cuando un comando de más de 3 s falla, cuando el CI de un PR se pone en rojo (o en verde después de correr) y cuando a una sesión se le llena el contexto. Con el cursor encima muestran una tarjeta con cómo están, las sesiones, los tokens y el costo de hoy, el contexto más lleno y los PR en rojo. El clic te lleva a la sesión que te necesita, y el clic derecho abre un menú para ir a ella, silenciarlas una hora, cambiarlas por otra especie o quitar una. `[pet] talk = false` apaga los globos y `alerts = false` el rebote del Dock. Admiten diseños propios en `[[pet.custom]]`.
- **Bienvenida en cuatro pasos e idiomas:** idioma (español, inglés o portugués, `[ui] language`) y lo que hace la app con el atajo de tu plataforma, diseño con vista previa en vivo, mascota y, al final, un **agente de demostración** de 30 s que pide permiso para que veas la tarjeta «Te necesitan» y el aviso sin instalar nada (también `nictalope demo-agent`), además de un botón por cada agente instalado (Claude Code, Codex, `agy`, opencode, Gemini). Vuelve con `⌘P` › *Ver la bienvenida otra vez*.
- **Cursor quieto:** el cursor no parpadea ni titila aunque el programa lo esconda y lo muestre a cada rato (un spinner); `[terminal] cursor_blink = true` lo hace parpadear suave, cada 530 ms, y se queda fijo mientras escribes.
- **Accesibilidad:** expone cada panel y control a VoiceOver, Narrador y Orca mediante AccessKit (`[ui] accessibility = "auto" | "on" | "off"`), respetando los secretos tapados.

![Ventana translúcida que deja ver lo que hay detrás](img/translucent.webp)

![Cuatro temas lado a lado](img/themes.webp)

<p align="center"><img src="img/pets.webp" width="520" alt="Las mascotas en pixel art, dormidas en el pie del sidebar"></p>

![Primer paso de la bienvenida: idioma y lo que hace nictalope, con sus atajos](img/welcome.webp)
