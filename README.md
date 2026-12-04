# nictalope

**Español** · [English](README.en.md)

[![CI](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml/badge.svg)](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml) [![Licencia MIT](https://img.shields.io/badge/licencia-MIT-4ade80)](LICENSE) ![Plataformas](https://img.shields.io/badge/macOS%20%C2%B7%20Linux%20%C2%B7%20Windows-131313) [![Release](https://img.shields.io/github/v/release/Santiago1916/nictalope?color=4ade80)](https://github.com/Santiago1916/nictalope/releases/latest)

> *nictálope: que ve en la oscuridad.*

Terminal para macOS, Linux y Windows hecha en Rust, pensada para trabajar con agentes de IA (Claude Code, Codex, Antigravity `agy`, Gemini, opencode, aider…). Liviana, sin telemetría y configurable de punta a punta.

![nictalope: Claude Code a la izquierda, los tests a la derecha, y el sidebar con las sesiones, la tarea de cauce, el perfil y las mascotas](docs/img/hero.webp)

<p align="center"><i>Claude Code trabajando en vista dividida junto a los tests. El sidebar muestra cada sesión con su estado exacto, la tarea que tiene tomada en cauce y el perfil de cuenta, y la barra de abajo las cuotas reales de 5 h y 7 días.</i></p>

**English:** a lightweight, telemetry-free terminal for macOS, Linux and Windows, written in Rust (egui + alacritty_terminal), built around AI coding agents: a sidebar of agent sessions with live status, per-session token usage, and conversations that come back when you reopen the app. Issues and PRs in English or Spanish are welcome.

## Así se ve

### Te necesitan: aprueba desde el sidebar
Cuando un agente pide permiso, aparece en el sidebar con **Permitir**, **En la sesión** y **Denegar**, sin buscar en qué pestaña está. Si no respondes, el agente pregunta en su terminal como siempre.

<p align="center"><img src="docs/img/approvals-card.webp" width="380" alt="Tarjeta Te necesitan con un pedido de Write"></p>

![Claude pide permiso para crear un archivo y nictalope lo muestra en la bandeja](docs/img/approvals.webp)

### Rama, PR, puertos y contexto en cada tarjeta
Cada tarjeta del sidebar dice:
- en qué rama está el panel (`⧉` si es un worktree);
- si esa rama tiene un PR abierto y cómo va su CI (`✓` `✗` `●`); clic en el PR lo abre en GitHub;
- qué puertos dejaron escuchando sus procesos; clic en uno abre `http://localhost:PUERTO`;
- cuánto lleva gastado Claude en esa rama.

Todo se consulta en segundo plano (el PR con `gh`, si tienes sesión) y cada dato se apaga en `[sidebar.git]`.

Cuando la conversación pasa el 80 % de su ventana de contexto (`[sidebar] context_warn`), la tarjeta avisa en naranja y ofrece mandarle `/compact`. Cada carpeta del sidebar tiene además un **＋** (o clic derecho › *Nueva sesión de Claude aquí*).

![Tarjetas del sidebar con rama, PR y su CI, puertos y costo](docs/img/sidebar-git.webp)

### Avisa cuando un agente da vueltas
nictalope lee de a poco el transcript de cada sesión de Claude Code y marca la tarjeta cuando el agente se atasca en el turno actual:
- la misma herramienta con la misma entrada 4 veces;
- el mismo error 4 veces (normalizando números, horas y rutas temporales);
- 150k tokens de salida o 20 minutos sin editar ningún archivo.

Con clic derecho le mandas «Para y dime qué intentaste y qué falló» o ignoras el aviso. Se limpia solo al editar un archivo o empezar otro turno. Los umbrales van en `[stuck]`.

![Tarjeta de un agente atascado con el motivo del aviso](docs/img/stuck-agent.webp)

### Busca lo que sea con Ctrl+Espacio
Acciones, sesiones, archivos, temas, distribuciones, mascotas, idiomas, flujos, plugins, secretos y servidores MCP (`Ctrl+Espacio` o `⌘P`). Admite prefijos (`>` acciones, `@` sesiones, `/` archivos, `#` temas); si eliges un archivo con Claude en el panel inserta `@ruta`, y en un shell pega la ruta.

| Archivos | Temas |
|---|---|
| ![Barra de búsqueda con archivos de src](docs/img/palette.webp) | ![Barra de búsqueda filtrando temas](docs/img/palette-themes.webp) |

### Busca, abre y copia sin soltar el teclado
- **⌘F** busca en todo el historial, con contador de coincidencias (`Enter` anterior, `⇧Enter` siguiente).
- **⌘ + clic** (`Ctrl + clic` en Linux/Windows) abre URLs y enlaces OSC 8 en el navegador, y `archivo:línea:columna` en tu editor (VS Code, Cursor, Zed o `[terminal] editor`).
- **⌘E** pone una etiqueta sobre cada link, ruta, hash o IP visible: la letra lo copia y en mayúscula lo pega en el prompt.
- **Arrastra archivos o imágenes** sobre un panel y su ruta escapada queda en el prompt.
- **Ves lo que pegaste:** al pegar una imagen (`⌃V` o `⌘V`) o soltarla sobre el panel, queda en una tira inferior mientras escribes el prompt y su miniatura aparece encima del marcador `[Image #1]`; al pasar el ratón se agranda y con un clic se abre (Ajustes › Ventana o `[terminal] image_previews` e `image_strip`).

![Búsqueda en el historial con las coincidencias resaltadas](docs/img/search.webp)

![Selección rápida: una etiqueta sobre cada ruta, link, hash e IP](docs/img/hints.webp)

![Miniaturas de dos imágenes pegadas sobre sus marcadores [Image #1] y [Image #2], con la primera agrandada](docs/img/image-previews.webp)

![Tira inferior de imágenes pegadas mientras escribes el prompt, sin tapar el texto y con vista ampliada al pasar el ratón](docs/img/image-strip.webp)

### Salta entre comandos y copia su salida
nictalope reconoce las marcas de prompt OSC 133, y en zsh y bash las inyecta sin tocar tu `~/.zshrc` ni `~/.bashrc` (`[shell] integration = false` lo apaga).
- **⌘↑ y ⌘↓** saltan al prompt anterior o siguiente.
- **⌘⇧G** copia la salida del último comando; **clic derecho** copia la del comando bajo el ratón, aunque ya esté en el historial.
- Si un comando tarda más de 15 s y estás en otra ventana, avisa al terminar con su código de salida (`[shell] notify_after_secs`).
- Dibuja subrayados ondulados, dobles, punteados y rayados con su color propio.

![Marcas de prompt: saltar entre comandos y copiar la salida de uno](docs/img/shell-marks.webp)

### Tapa las API keys antes de que se escapen
Reconoce en local keys de GitHub, OpenAI, Anthropic, AWS, Slack, Google y Stripe, claves privadas PEM, JWT y asignaciones `*_KEY=valor` / `TOKEN` / `SECRET` / `PASSWORD` con valor aleatorio, y las dibuja tapadas (`ghp_••••2Ua4`).
- **⌘⌥V** (o `⌘ + clic` sobre una) las muestra unos segundos.
- Antes de copiar, pegar o mandar una a un agente (compositor, difusión, acciones de plugins, `nictalope send`), pide confirmación y ofrece mandarla tapada.
- `nictalope read-screen`, los lectores de pantalla y las notificaciones también las reciben tapadas. Se configura con `mask` y `warn` en `[secrets]`.

![Guardia de secretos: una key tapada en pantalla y el aviso antes de pegarla](docs/img/secret-guard.webp)

### Revisa lo que hizo el agente y coméntale por línea
**⌘⇧R** (o clic derecho › *Revisar cambios*) abre el diff de todo lo que cambió en el repo desde que arrancó la sesión de Claude, incluido lo ya commiteado (en otros agentes o shells compara contra `HEAD`). Los archivos tocados por ese agente van primero, con filtro propio.
- **Clic en una línea** la comenta (los borradores se conservan por panel); **doble clic** la abre en tu editor.
- **Enviar al agente** manda todos los comentarios en un solo prompt con `archivo:línea` y el fragmento de código.

![Revisión de cambios con comentarios por línea](docs/img/review.webp)

### Escribe prompts largos sin pelear con la TUI
**⌘⇧E** abre un editor multilínea sobre el panel:
- **`@` menciona archivos** con búsqueda difusa; si tenías texto seleccionado en el terminal, entra citado.
- **Biblioteca** (`~/.config/nictalope/prompts/*.md`, prompts de plugins y comandos `/nombre` de Claude) e **historial** de envíos.
- **⌘⏎ envía** (o **Encolar** si el agente está trabajando); **Esc** guarda el borrador de ese panel.

![Compositor de prompts con @archivo](docs/img/compose.webp)

### Lee las respuestas en markdown y mira la línea de tiempo
- **Lector en markdown (⌘⇧M):** muestra las respuestas de Claude con títulos, tablas y bloques de código completos con botón de copiar (`←` / `→` cambian de turno y se actualiza solo).
- **Grabadora de vuelo (⌘⇧L):** dibuja la sesión como línea de tiempo (tramos trabajando, esperando e inactivo; cada herramienta con comando, duración y error; tus mensajes y tokens por turno). Clic en un mensaje lo abre en el lector.

![Lector en markdown con tabla y bloque de código](docs/img/reader.webp)

![Grabadora de vuelo: la línea de tiempo de una sesión de Claude](docs/img/flight.webp)

### nictalope como IDE de Claude y puente para Codex, agy y opencode
El `claude` abierto desde nictalope recibe hooks, `statusLine` (`--settings`, sin tocar tu `settings.json`) y un servidor WebSocket local (`~/.claude/ide/`, `/ide` muestra «nictalope»):
- **Estado exacto, cuotas reales (5 h y 7 días), tareas, subagentes y sesiones en segundo plano** (`claude agents`, con botón para `claude attach`), más aviso si dos paneles editan el mismo archivo y notificaciones opcionales al celular vía [ntfy](https://ntfy.sh) (`[integrations.push]`).
- **Diffs y contexto de IDE:** con `--permission-mode default`, cada edición llega como diff nativo con **Aceptar** (`⌘⏎`) y **Rechazar** (`⌘⌫`); **⌘⌥K** manda a Claude la selección del terminal o una línea de la revisión (`[integrations.claude]`).
- **Codex, `agy` y `opencode`** usan el mismo puente sin tocar su configuración global (`[integrations.agents]`): hooks por `-c` en Codex, carpeta temporal con `--add-dir` en `agy` y plugin por entorno en `opencode`. Los tres reportan estado, archivos editados, último mensaje, tokens y costo por sesión, y pedidos de permiso en «Te necesitan» (`agy` por `OSC 7501`, verificando que coincida con el prompt en pantalla antes de mostrarlo o responder; su menú se lee por la estructura, en inglés, español o portugués).

![Diff de Claude en nictalope con Aceptar y Rechazar](docs/img/claude-ide.webp)

![Un pedido de permiso de agy en la bandeja Te necesitan](docs/img/agy-approvals.webp)

### Los agentes manejan la terminal
Desde cualquier panel, un agente o script puede abrir paneles, escribir en ellos, leer su pantalla, avisar y listar lo abierto:

```bash
nictalope split -- npm run dev                # abre un panel al lado e imprime su id
nictalope send --pane 5 --enter "npm test"    # escribe y pulsa Enter
nictalope read-screen --pane 5 --lines 100    # lee pantalla e historial en texto plano
nictalope notify "Listo" "los tests pasan"    # notificación del sistema
nictalope list --json                         # paneles abiertos
```

Viaja por el canal local (`127.0.0.1`) y **cada panel recibe su propio token** al abrirse (revocado al cerrarlo), así que ningún panel puede hacerse pasar por otro. Leer o escribir en paneles ajenos viene apagado (`read_other_panes = false`, `send_other_panes = false`; los paneles creados por ese mismo panel con `nictalope split` sí cuentan como suyos) y se cambia en **⚙ Ajustes › Privacidad** o `[api]`. Detalle en [docs/API.md](docs/API.md).

![Un agente abre un panel, le manda los tests y lee su salida](docs/img/api.webp)

### Orquestación, intentos en paralelo y layouts por proyecto
- **Difusión, cola y relevo:** `⌘ + clic` (`Ctrl + clic` en Linux/Windows) elige tarjetas en el sidebar para enviarles el mismo texto con confirmación previa; el compositor encola prompts mientras el agente trabaja; clic derecho › *Pasar la última respuesta a…* se la manda a otro panel.
- **Layouts por proyecto (`.nictalope.toml`):** pestañas, splits, comandos y perfil listos para abrir desde el sidebar tras revisar y confiar en el archivo ([docs/LAYOUTS.md](docs/LAYOUTS.md)).
- **Verificar al terminar el turno:** con `[verify] command = "cargo test -q"` en el `.nictalope.toml` (confiado), nictalope corre la verificación aparte cada vez que un agente termina un turno; si falla, un clic le manda al agente el final de la salida, con los secretos tapados.
- **Puntos de control por turno:** en cada turno de cualquier agente se guarda el árbol de trabajo en `refs/nictalope/checkpoints` sin tocar el índice, la rama ni el stash; desde la grabadora de vuelo o el menú del panel se restaura uno, con vista previa. Quedan 20 por sesión y las sesiones sin turnos en 14 días se borran, también en los repos que dejas de usar (`nictalope checkpoints prune [--all] [--dry-run]` lo hace a mano).
- **Freno de gasto por panel (`[budget] session_usd`):** con el costo de Claude, Codex, `agy` u `opencode`, aviso al 80 % y, al 100 %, la sesión queda retenida (permisos, cola, relevos y `nictalope send`) hasta subir el presupuesto o elegir «Seguir».
- **Mismo prompt a varios agentes (⌘⇧N):** lanza la misma tarea en 2–4 agentes (Claude, Codex, `agy`, `opencode`), cada uno en su worktree (`<repo>-intentos/<slug>-<n>`, rama `intento/<slug>-<n>`). Compara sus diffs, fusiona el elegido (`git merge --no-ff`) mostrando antes los comandos exactos y descarta el resto; los grupos sobreviven al reinicio. Al fusionar ofrece quitar también el worktree del elegido, y **Limpiar intentos viejos** (paleta, o «Revisar» junto al peso de `<repo>-intentos` en el panel de métricas) lista los que llevan 14 días o más sin actividad, marca solo los ya fusionados y muestra los comandos antes de quitar nada.

![Layout del proyecto con Claude, el dev server y los tests](docs/img/layout-proyecto.webp)

![Comparar los intentos de varios agentes](docs/img/intentos.webp)

### Grabar, compartir, flujos y métricas
- **Grabar (⌘⇧O) y compartir:** graba el panel en [asciicast v2](https://docs.asciinema.org/manual/asciicast/v2/) en `~/Movies/nictalope` (`~/Videos/nictalope` en Linux/Windows; lo tecleado no se graba salvo `[recording] input = true`). «Compartir esta sesión» guarda en `~/Pictures/nictalope` y copia al portapapeles una tarjeta PNG con agente, modelo, duración, tokens, costo, archivos y mascota.
- **Flujos guardados:** comandos con `{{parámetros}}` en `~/.config/nictalope/workflows/` o `.nictalope/workflows/` del repo, ejecutables desde `⌘P` ([docs/WORKFLOWS.md](docs/WORKFLOWS.md)).
- **Métricas (⌘⇧U):** indexa en segundo plano los transcripts de `~/.claude` y de cada perfil para mostrar tokens y costo estimado por día, proyecto, modelo, agente y perfil, con ventanas de 5 h y 7 días (`[metrics.prices]`).

![Tarjeta para compartir una sesión](docs/img/share-card.webp)

![Métricas de uso de Claude Code](docs/img/metrics.webp)

### Plugins: suma lo que quieras sin que pese
Un plugin es una carpeta con `plugin.toml` en `~/.config/nictalope/plugins/` ([docs/PLUGINS.md](docs/PLUGINS.md)). Sin motor de scripts: declara comandos externos, acciones o pedidos al agente (`prompt` / `ask`) en `⌘P`, servidores MCP, prompts para el compositor, hooks ante eventos (`stop`, `file_edit`, `permission`), segmentos en la barra de estado, variables `env` y patrones de archivos generados (`[[outputs]]`) para ofrecer abrirlos cuando están listos. Nada corre sin tu aprobación explícita (revalida si cambia algún archivo).

```bash
nictalope plugin add playwright   # incluidos: playwright y archify (también acepta carpeta o URL git)
nictalope plugin add archify
nictalope plugin list             # también: approve | enable | disable | revoke | remove <nombre>
```

**Playwright** suma tests con UI, `codegen`, el último reporte y `@playwright/mcp` en modo headless con visor integrado por CDP (`⌘⇧I`, `[browser]`), donde ves e interactúas con la página, `localhost`, `playwright test --ui` o `show-report` sin ventanas sueltas. **[Archify](https://github.com/tt-a1i/archify)** instala el skill solo en el proyecto actual y le pide al agente diagramas HTML interactivos del repo, de la rama o de una pregunta, avisando con un botón para abrir el HTML apenas queda escrito. También se gestionan desde **⚙ Ajustes › Plugins**.

![Acciones de Playwright en la barra de búsqueda](docs/img/plugins.webp)

### Terminal rápida con un atajo global
Un atajo del sistema (`⌃\`` por defecto; `Ctrl+\`` en Linux/Windows) baja una terminal desde el borde superior encima de cualquier app y al repetirlo devuelve el foco a donde estabas (`Esc` también la esconde si el shell está en su prompt). Viene apagada para no pisar atajos de otras apps: actívala y graba otro atajo (p. ej. `⌥Espacio`) en **⚙ Ajustes › Privacidad** o `[quick_terminal]`. Sin activarla igual abre desde `⌘P`. En macOS no pide permisos de accesibilidad; en Linux funciona en X11 y en Wayland (mediante el portal XDG `GlobalShortcuts` de GNOME, KDE o Hyprland; si el escritorio no lo ofrece, avisa). Baja y sube deslizándose en 180 ms (respeta «Reducir movimiento» de macOS; `[quick_terminal] animate = false` la saca de una).

![Terminal rápida bajando desde el borde superior de la pantalla](docs/img/quick-terminal.webp)

### Ajustes en vivo, diseños y distribuciones
**⚙ Ajustes** (`⌘,`) reúne nueve secciones: **Diseño** (8 diseños —Nictálope, Papel, Neón, Mínimo, Vidrio, Retro, Nórdico y Pastel— que se previsualizan en toda la ventana al pasar el ratón), **Distribución** (Clásico, Enfoque, Compacto, Sidebar a la derecha, Destacado, Columnas, Mosaico 2×2 y Pila, para la pestaña actual o para pestañas nuevas con `[layout] default`), **Colores**, **Mascota**, **Ventana**, **Privacidad**, **Claves**, **Horario** y **Plugins**. «Guardar» modifica en `config.toml` únicamente las claves tocadas, conservando tus comentarios; `Esc` revierte.

![Panel de ajustes con la galería de diseños](docs/img/settings.webp)

![Distribución Destacado con tres paneles y la galería de distribuciones](docs/img/layouts.webp)

**Compacto** deja el sidebar como un riel de solo íconos (`[sidebar] style = "rail"`, `⌘⌥B` alterna con el normal): una fila por panel con el ícono del agente en el color de su estado (trabajando, esperándote, listo, atascado, contexto alto, pide permiso), un punto si te necesita y la tarjeta completa en el tooltip; respeta el lado (`side`) y la transparencia.

![Riel de solo íconos con siete paneles en estados distintos: inactivo, trabajando, pide permiso, listo, contexto alto, atascado y esperando](docs/img/sidebar-rail.webp)

### Horario y modo despierto
Las ventanas de 5 h del modelo empiezan con tu primer mensaje. Con `[[schedule]]`, nictalope manda uno corto a la hora programada: en `mode = "oneshot"` lanza un proceso barato sin herramientas ni MCP (`claude -p` con haiku, respetando el perfil); en `mode = "pane"` abre un panel nuevo en esa carpeta sin tocar paneles existentes. Si la app estaba cerrada o el equipo dormido y pasó `grace_mins`, queda «saltado» (no dispara tarde), y con varias ventanas abiertas solo una ejecuta. La vista **Horario** (`⌘P` o Ajustes › Horario) muestra tu jornada, las ventanas de 5 h, la próxima corrida y «Probar ahora»; en CLI: `nictalope schedule list | run <nombre o id>` (`run` solo con los `oneshot`).

El **modo despierto** (`☕` en la barra de estado, Ajustes › Horario o `[awake] mode = "off" | "on" | "auto"`; un clic en el `☕` pasa de apagado a siempre y a auto, y mientras actúa se ve como una pastilla «☕ despierto» en el color de acento) inhibe el reposo por inactividad mientras trabaja un agente o se acerca un activador (IOKit en macOS, `SetThreadExecutionState` en Windows, `systemd-inhibit` en Linux) y se libera solo al cerrar.

![Horario con la jornada y las ventanas de 5 h](docs/img/schedule.webp)

### Transparencia, temas, mascotas, idiomas y lector de pantalla
- **Fondo translúcido:** `[window] opacity` de `0.3` a `1.0` (0–70 % de transparencia en Ajustes › Ventana) manteniendo el texto opaco; `blur = true` desenfoca el fondo en macOS y en Windows 11 22H2+ (Acrylic o Mica con `[window] backdrop`; en Windows 10 y Linux solo hay opacidad), y en Linux/Windows activarlo o bajar de `1.0` la primera vez pide reiniciar.
- **8 temas en vivo (`⌘⌥T`):** `nictalope` (por defecto), `grafito`, `tokyo-night`, `catppuccin-mocha`, `gruvbox-dark`, `dracula`, `nord` y `github-light`, combinables con `[colors]`.
- **13 mascotas en pixel art:** `buho`, `gato`, `zorro`, `fantasma`, `robot`, `perro`, `pinguino`, `rana`, `pulpo`, `capibara`, `ajolote`, `mapache` y `dragon`. Reaccionan al estado de los agentes, tienen voz propia al hacerles clic y admiten diseños propios en `[[pet.custom]]`.
- **Bienvenida en cuatro pasos e idiomas:** idioma (español, inglés o portugués, `[ui] language`) y lo que hace la app con el atajo de tu plataforma, diseño con vista previa en vivo, mascota y un botón por cada agente instalado (Claude Code, Codex, `agy`, opencode, Gemini). Vuelve con `⌘P` › *Ver la bienvenida otra vez*.
- **Cursor quieto:** el cursor no parpadea ni titila aunque el programa lo esconda y lo muestre a cada rato (un spinner); `[terminal] cursor_blink = true` lo hace parpadear suave, cada 530 ms, y se queda fijo mientras escribes.
- **Accesibilidad:** expone cada panel y control a VoiceOver, Narrador y Orca mediante AccessKit (`[ui] accessibility = "auto" | "on" | "off"`), respetando los secretos tapados.

![Ventana translúcida que deja ver lo que hay detrás](docs/img/translucent.webp)

![Cuatro temas lado a lado](docs/img/themes.webp)

<p align="center"><img src="docs/img/pets.webp" width="520" alt="Las trece mascotas en pixel art, dormidas en el pie del sidebar"></p>

![Primer paso de la bienvenida: idioma y lo que hace nictalope, con sus atajos](docs/img/welcome.webp)

## Qué hace hoy

- **Emulador y entrada moderna:** `alacritty_terminal` con ANSI/256/truecolor, imágenes por el protocolo gráfico de kitty y sixel (`[images]`), emoji a color y ligaduras opt-in (`[font] ligatures`), negrita real, subrayados con estilo y color, scrollback, doble/triple clic, *bracketed paste*, IME para teclas muertas (`´ ¨ ñ`), protocolo de teclado kitty (`⇧⏎`, `Esc`, `Tab` y `Ctrl+letra` sin ambigüedad) y ratón SGR (`⇧ + arrastrar` selecciona igual).
- **Avisos de escritorio desde el terminal:** los programas pueden mandar notificaciones con OSC 9, 99 y 777 (máximo 3 seguidos por panel y el número del panel al frente del título, para que nadie se haga pasar por nictalope; `[notify] osc = false` los apaga).
- **Navegación en pantalla:** marcas de prompt OSC 133 (`⌘↑`/`⌘↓`, `⌘⇧G`, aviso en comandos largos), búsqueda en el historial (`⌘F`), links OSC 8 y `archivo:línea` (`⌘ + clic`), selección rápida (`⌘E`), arrastrar archivos e imágenes y miniaturas sobre `[Image #1]`.
- **Paneles y ventana:** pestañas reordenables, splits arrastrables, vista dividida soltando pestañas o tarjetas del sidebar en cualquier borde, visor de navegador integrado por CDP (`⌘⇧I`), notas y checklists en markdown por proyecto o generales (`⌘⇧J`), panel lateral de métricas de sistema y espacio (RAM, CPU por panel, disco de proyectos abiertos con `target/` y `node_modules/`, limpieza con confirmación de caché y restos temporales de Níctalope y tiempos de sesión, acoplable a derecha o izquierda con `⇄`), 8 distribuciones (`[layout] default`), layouts por repo (`.nictalope.toml`), terminal rápida global (`[quick_terminal]`) y fondo translúcido con desenfoque en macOS y Windows 11.
- **Agentes y continuidad:** detecta `claude`, `codex`, `agy`, `gemini`, `opencode`, `aider`, `cursor-agent` y `copilot` (también bajo node/bun/python); al cerrar pregunta si deseas conservar o descartar tus datos (`[terminal] on_close = "ask" | "keep" | "discard"`), retoma conversaciones de Claude con `--session-id` / `claude --resume` y, si la app se cierra inesperadamente, reabre automáticamente con el último estado guardado.
- **Terminal web remota local (LAN y Tailscale):** controla tus sesiones y aprueba permisos desde el celular en tu propia red sin pasar por la nube (`[remote]`, QR + token de un solo uso y acceso desde `⌘P` o la barra de estado).
- **Modo voz y Nocturnal Iris:** dictado por micrófono y lectura en voz alta de respuestas de agentes tanto en escritorio (con visualizador animado Nocturnal Iris y asistente de voz nativo en macOS) como desde el móvil (`[voice]`, `⌘P` o la barra de estado).
- **Procesos que sobreviven al cierre (opcional, macOS y Linux):** con `[daemon] enabled = true`, un daemon es dueño de los PTY; cerrar la ventana solo desconecta, y al reabrir cada panel vuelve a su lugar con lo último de su pantalla y su proceso corriendo (`nictalope daemon list | stop`). Mientras la ventana está cerrada, cualquier programa con tu usuario puede leer y escribir esos paneles ([SECURITY.md](SECURITY.md)).
- **Puente local con token por panel (`127.0.0.1`):** estado exacto, bandeja «Te necesitan» y archivos editados en Claude Code, Codex, `agy` (permisos vía `OSC 7501` validados en pantalla) y `opencode`; cuotas reales de 5 h y 7 días, tareas, subagentes, `claude agents` en segundo plano, Claude como IDE (diffs nativos y `⌘⌥K`) y avisos de escritorio o ntfy.
- **Sidebar y vigilancia:** tarjetas por proyecto con rama/worktree, PR + CI (`gh`), puertos activos, costo de la rama (o del PR, sumando sus ramas y worktrees), tokens y alerta de contexto (`/compact`), choques entre agentes, detector de agente atascado y gestión de tareas de `cauce` (incluido `ops done`).
- **Revisar, escribir, medir y compartir:** diff con comentarios por línea (`⌘⇧R`), compositor con `@archivos`, biblioteca e historial (`⌘⇧E`), lector markdown (`⌘⇧M`), línea de tiempo (`⌘⇧L`), grabación asciicast (`⌘⇧O`), tarjeta PNG y métricas locales (`⌘⇧U`).
- **Automatización y extensión:** difusión, cola, relevo, mismo prompt a 2–4 agentes en worktrees persistentes (`⌘⇧N`), API CLI (`split | send | read-screen | notify | list`), horario programado (`[[schedule]]`) con modo despierto (`[awake]`), flujos TOML, MCP compartido (`mcp.toml`) y plugins declarativos aprobados por hash (Playwright y Archify incluidos).
- **Cuentas y seguridad local:** perfiles por panel o carpeta (Claude + `gh` + git), bóveda en el llavero del sistema (`secret:nombre`), guardia de secretos en pantalla y al copiar/pegar/enviar, confirmación de pegado multilínea, control de OSC 52 y archivos de estado `0600` ([SECURITY.md](SECURITY.md)).
- **Personalización y accesibilidad:** panel de Ajustes en vivo (`⌘,`) que preserva comentarios en `config.toml` (con recarga en caliente), 8 diseños, 8 temas, 13 mascotas + `[[pet.custom]]`, español/inglés/portugués, lectores de pantalla (AccessKit) y aviso opcional de versiones.

## Instalar

Funciona en **macOS (Apple Silicon e Intel)**, con compilaciones en **beta** para **Linux y Windows 10/11** (compiladas y verificadas con prueba de humo de interfaz en CI, pendientes de prueba manual completa en [#12](https://github.com/Santiago1916/nictalope/issues/12)).

### Descargar un release (lo más fácil)

En [Releases](https://github.com/Santiago1916/nictalope/releases/latest) baja el paquete de tu sistema. Cada uno trae su `.sha256` para verificar la descarga.

| Sistema | Paquete | Cómo instalarlo |
|---|---|---|
| macOS (Apple Silicon e Intel) | `nictalope-vX.Y.Z-macos-universal.zip` | Descomprime y mueve `nictalope.app` a `/Applications` (ver nota abajo). |
| Linux x86_64 | `nictalope-vX.Y.Z-linux-x86_64.tar.gz` | `tar xzf` el archivo y corre `./linux/install.sh`: queda en `~/.local/bin` y en el menú de apps. |
| Windows x86_64 | `nictalope-vX.Y.Z-windows-x86_64.zip` | Descomprime en una carpeta y abre `nictalope.exe`. |

**Nota para macOS:** la app no está notarizada por Apple y la primera vez macOS la bloquea. Para permitirla:

```bash
xattr -dr com.apple.quarantine /Applications/nictalope.app
```

**Nota para Windows:** SmartScreen puede mostrar «Windows protegió tu PC»; elige «Más información › Ejecutar de todas formas».

### Compilar desde el código

Necesitas [Rust estable](https://rustup.rs). Opcional: los agentes que uses (`claude`, `codex`, `agy`…) y [`gh`](https://cli.github.com) para los perfiles con cuentas de GitHub y PRs en el sidebar.

**macOS** (requiere `xcode-select --install`) y **Linux**:

```bash
git clone https://github.com/Santiago1916/nictalope.git && cd nictalope && ./scripts/install.sh
```

- En macOS arma `nictalope.app` con su ícono y la deja en `/Applications` (o en `~/Applications` si no puedes escribir ahí), registrada en Spotlight para que la encuentres buscando «nictalope».
- En Linux deja el binario en `~/.local/bin` y agrega nictalope al menú de aplicaciones. Primero instala las librerías de ventana (Debian/Ubuntu):

```bash
sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev libgl1-mesa-dev
```

**Windows** (PowerShell, con [Build Tools de Visual Studio](https://visualstudio.microsoft.com/visual-cpp-build-tools/) para Rust):

```powershell
git clone https://github.com/Santiago1916/nictalope.git; cd nictalope; .\scripts\install.ps1
```

Queda en `%LOCALAPPDATA%\Programs\nictalope` y en el Menú Inicio. Si clonas, usa la rama `main`: es la versión estable.

### Primer uso, actualizar y desinstalar

1. Abre **nictalope** (Spotlight/Launchpad, menú de aplicaciones o Menú Inicio), elige idioma, diseño y mascota en la bienvenida, abre tu agente desde el último paso y fíjala en el Dock o la barra de tareas.
2. Ajusta todo desde **⚙ Ajustes** (`⌘,` / `Ctrl+Shift+,`) o editando `~/.config/nictalope/config.toml` (`%APPDATA%\nictalope\config.toml` en Windows) con `⌘⌥,` / `Ctrl+Shift+Alt+,`.
3. **Actualizar:** la app avisa cuando sale un release nuevo. Si compilaste: `cd nictalope && git pull && ./scripts/install.sh` (Windows: `git pull; .\scripts\install.ps1`).
4. **Desinstalar** (las conversaciones viven en `~/.claude` y similares, no se tocan):
   - **macOS:** `rm -rf /Applications/nictalope.app ~/Applications/nictalope.app ~/.config/nictalope ~/Library/Application\ Support/nictalope`
   - **Linux:** `rm -f ~/.local/bin/nictalope ~/.local/share/applications/nictalope.desktop && rm -rf ~/.config/nictalope ~/.local/share/nictalope`
   - **Windows:** borra `%LOCALAPPDATA%\Programs\nictalope`, `%APPDATA%\nictalope` y el acceso directo del Menú Inicio.

### Problemas comunes

| Síntoma | Solución |
|---|---|
| macOS: «no se puede abrir porque es de un desarrollador no identificado» | Corre el `xattr` de arriba, o clic derecho › Abrir. |
| `claude` o `gh` «command not found» dentro de nictalope | En macOS y Linux se abre un shell de login: revisa que tu `PATH` esté en `~/.zprofile`, `~/.zshrc` o `~/.bashrc`. |
| Linux: no abre la ventana | Faltan las librerías de X11/Wayland de arriba, o los drivers de OpenGL. |
| Windows: quiero otro shell | `[terminal] shell = "pwsh.exe"` (o `cmd.exe`) en la config. |
| No veo tokens en la barra | Aparecen en paneles con Claude Code, Codex, `agy` u `opencode`, después de su primera respuesta. |
| La config no carga | El error aparece en la barra de estado; mientras tanto sigue la config anterior. |

## Atajos por defecto

| Acción | macOS | Linux / Windows |
|---|---|---|
| Nueva pestaña | `⌘T` | `Ctrl+Shift+T` |
| Nueva pestaña con Claude Code | `⌘⇧T` | `Ctrl+Shift+Alt+T` |
| Ajustes | `⌘,` | `Ctrl+Shift+,` |
| Dividir a la derecha / abajo | `⌘D` / `⌘⇧D` | `Ctrl+Shift+D` / `Ctrl+Shift+Alt+D` |
| Ver otra pestaña al lado | arrastrar pestaña al terminal, o clic derecho › *Ver junto a la pestaña actual* | igual |
| Cerrar panel | `⌘W` | `Ctrl+Shift+W` |
| Panel siguiente / anterior | `⌘]` / `⌘[` (o `⌘⌥→` / `⌘⌥←`) | `Ctrl+Shift+]` / `Ctrl+Shift+[` (o `Ctrl+Shift+Alt+→` / `←`) |
| Pestaña siguiente / anterior | `⌃Tab` / `⌃⇧Tab` (o `⌘⇧]` / `⌘⇧[`) | `Ctrl+Tab` / `Ctrl+Shift+Tab` (o `Ctrl+Shift+Alt+]` / `[`) |
| Ir a la pestaña 1–9 | `⌘1` … `⌘9` | `Alt+1` … `Alt+9` |
| Mostrar u ocultar sidebar | `⌘B` | `Ctrl+Shift+B` |
| Sidebar de solo íconos o normal | `⌘⌥B` | `Ctrl+Shift+Alt+B` |
| Barra de búsqueda | `Ctrl+Espacio` o `⌘P` | `Ctrl+Espacio` o `Ctrl+Shift+P` |
| Buscar en el historial | `⌘F` | `Ctrl+Shift+F` |
| Selección rápida | `⌘E` | `Ctrl+Shift+E` |
| Prompt anterior / siguiente | `⌘↑` / `⌘↓` | `Ctrl+Shift+↑` / `Ctrl+Shift+↓` |
| Copiar la salida del último comando | `⌘⇧G` | `Ctrl+Shift+Alt+G` |
| Revisar los cambios del agente | `⌘⇧R` | `Ctrl+Shift+Alt+R` |
| Compositor de prompts | `⌘⇧E` | `Ctrl+Shift+Alt+E` |
| Lector en markdown | `⌘⇧M` | `Ctrl+Shift+Alt+M` |
| Línea de tiempo del agente | `⌘⇧L` | `Ctrl+Shift+Alt+L` |
| Visor de navegador integrado | `⌘⇧I` | `Ctrl+Shift+Alt+I` |
| Notas y checklists en markdown | `⌘⇧J` | `Ctrl+Shift+Alt+J` |
| Mandarle a Claude la selección | `⌘⌥K` | `Ctrl+Shift+Alt+K` |
| Mostrar los secretos tapados | `⌘⌥V` | `Ctrl+Shift+Alt+V` |
| Mismo prompt a varios agentes | `⌘⇧N` | `Ctrl+Shift+Alt+N` |
| Grabar el panel | `⌘⇧O` | `Ctrl+Shift+Alt+O` |
| Métricas de uso | `⌘⇧U` | `Ctrl+Shift+Alt+U` |
| Terminal rápida (si la activas) | `⌃\`` (global, `[quick_terminal] hotkey`) | `Ctrl+\`` (global en Win/Linux) |
| Siguiente tema | `⌘⌥T` | `Ctrl+Shift+Alt+Y` |
| Tamaño de fuente (+ / − / normal) | `⌘=` (o `⌘+`) / `⌘-` / `⌘0` | `Ctrl+Shift+=` (o `Ctrl+Shift+Alt+=`) / `Ctrl+Shift+-` / `Ctrl+Shift+0` |
| Limpiar pantalla e historial | `⌘K` | `Ctrl+Shift+K` |
| Abrir `config.toml` | `⌘⌥,` | `Ctrl+Shift+Alt+,` |

En Linux y Windows `cmd` se traduce a `Ctrl+Shift` (para que `Ctrl+letra` llegue al shell), `cmd+shift` y `cmd+alt` suman `Alt`, `Ctrl+C` copia si hay selección y si no interrumpe, y `Ctrl+Shift+C` / `Ctrl+Shift+V` copian y pegan. En macOS `⌘←`/`⌘→` van al inicio/fin de línea y `⌘⌫` borra la línea.

Todos se personalizan en `[keys]` (también las acciones sin atajo de fábrica: `broadcast`, `project_layout`, `share`, `compare_attempts`, `sweep_attempts`, `checkpoints`, `quick_terminal`, `schedule` y `awake`). En teclado español `⌥` escribe `@ # | [ ]`, por eso `option_as_alt` viene apagado: `⌥←`/`⌥→` saltan palabras igual.

## Configuración y perfiles de cuenta

`config.toml` se crea comentado la primera vez y se recarga al guardar:

```toml
theme = "tokyo-night"

[font]
path = "~/Library/Fonts/JetBrainsMono-Regular.ttf"
size = 14.0

[colors]            # solo lo que quieras pisar sobre el tema
accent = "#ff9e64"

[[launchers]]
name = "Claude en modo plan"
command = "claude --permission-mode plan"

[[profiles]]
name = "Personal"
default = true
claude_config_dir = "~/.claude"
github_user = "tu-usuario"          # ya logueado con `gh auth login`
git_email = "tu-usuario@users.noreply.github.com"
paths = ["~/Documents/Private"]

[[profiles]]
name = "Trabajo"
color = "#7aa2d9"
claude_config_dir = "~/.claude-trabajo"   # la primera vez, /login dentro de Claude
github_user = "tu-usuario-trabajo"
paths = ["~/Documents/Working"]
```

«Nueva sesión» pregunta con qué perfil abrir y las carpetas de `paths` lo eligen solas, aislando `CLAUDE_CONFIG_DIR`, el token de `gh` y la identidad de git por panel sin tocar la cuenta global del sistema.

## MCP compartido y bóveda de secretos

Declara tus servidores MCP una vez en `~/.config/nictalope/mcp.toml` (`%APPDATA%\nictalope\mcp.toml` en Windows):

```toml
[[servers]]
name = "bitbucket"
command = "npx"
args = ["-y", "@aashari/mcp-server-atlassian-bitbucket"]
env = { ATLASSIAN_USER_EMAIL = "tu@correo.com", ATLASSIAN_API_TOKEN = "secret:bitbucket" }
agents = ["claude", "codex", "agy"]   # vacío = todos
profiles = ["Trabajo"]                # vacío = todos
```

| Agente | Cómo lo recibe |
|---|---|
| Claude Code | `--mcp-config` por sesión: el archivo generado lleva `${NICTALOPE_SECRET_…}` y el valor real va solo en el entorno de ese panel. |
| Codex | `-c mcp_servers.…` por sesión (servidores sin secretos). |
| agy | Barra de búsqueda › «Sincronizar MCP con agy» (`agy mcp add` tras confirmar). |

La barra de estado muestra **⚡ MCP n** en los paneles con servidores inyectados.

Las referencias `secret:nombre` (en `mcp.toml` o en el `env` de `[[profiles]]`) se guardan cifradas en el **llavero del sistema** (Keychain, Credential Manager o Secret Service); nictalope solo persiste la lista de nombres:
- **Desde la app:** **⚙ Ajustes › Claves** (o `⌘P` › «Guardar un secreto») muestra los nombres guardados, dónde se usa cada uno y las referencias que faltan, para agregar (el valor se escribe oculto y se limpia de memoria), reemplazar, borrar o copiar `secret:nombre`.
- **Desde la terminal:** `nictalope secret set bitbucket < token.txt`, `nictalope secret list` y `nictalope secret rm bitbucket`.

![Sección Claves del panel de ajustes con claves de prueba, dónde se usan y una que falta](docs/img/settings-vault.webp)

> **Importante:** un agente puede leer las variables de su entorno y enviarlas a su proveedor; usa tokens acotados y revocables. En macOS, elige «Permitir siempre» cuando el llavero pida permiso tras instalar o actualizar.

## Integración con cauce

Si un repo usa [cauce](https://github.com/ingeniomaps/cauce) (planificación verificable para agentes), nictalope lo detecta en `ops/`, en la raíz o en un repo hermano `<repo>-ops`:
- **Sidebar y barra de estado:** muestra **◆ cauce** con decisiones humanas pendientes, ideas del inbox, recurrentes vencidos y la tarea tomada por cada agente.
- **Acciones (siempre con confirmación):** lanzar `/onboard`, `/flow` o `/autobuild`; **tomar** o **soltar** una tarea; **abrir su worktree**; o **Cerrar…**, que valida y ejecuta `ops done` con su formulario de evidencia (`tests` precargado por criterio `CN → ` y último `commit` de `task/<tarea>`).

![Formulario para cerrar una tarea de cauce con su evidencia](docs/img/cauce-done.webp)

Refresca con los comandos `--json` de su CLI cada 30 s en segundo plano (requiere Node.js; `[integrations.cauce] enabled = false` lo apaga).

## Privacidad

Sin telemetría. Por su cuenta solo consulta una vez al día si hay release nuevo en GitHub (`[updates] check = false` lo apaga); los avisos push (`[integrations.push]`) son opt-in y el estado de PR usa tu `gh` local si tienes sesión (`[sidebar.git] pr = false`). Procesos, ramas, puertos y tokens se leen en local (`.git`, `lsof`/`netstat` y los transcripts en tu disco). Más en [SECURITY.md](SECURITY.md).

## Estado y hoja de ruta

Publicada `v0.4.0`, con las épicas 001 a 007 hechas. Lo que queda está en [ROADMAP.md](ROADMAP.md):
- probar a mano en Linux y Windows, y con sesiones reales de Codex y `opencode`;
- endurecer el daemon (hardened runtime y claves en el llavero) para que no confíe en cualquier proceso del mismo usuario;
- una o dos semanas de uso diario sin funciones nuevas, para estabilizar antes de la v1.0.

La arquitectura está en [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) y la comparativa función por función frente a Warp, Ghostty, iTerm2, WezTerm, Kitty, Alacritty, Wave, Tabby, cmux y herdr en [docs/COMPARISON.md](docs/COMPARISON.md).

## Contribuir

- [CONTRIBUTING.md](CONTRIBUTING.md): ramas (`main` = producción, `develop` = desarrollo), flujo y Conventional Commits.
- [Guía de code review](docs/REVIEW.md) · [Principios del proyecto](docs/PRINCIPLES.md) · [Código de conducta](CODE_OF_CONDUCT.md) · [Seguridad](SECURITY.md) · [CHANGELOG](CHANGELOG.md).

Licencia [MIT](LICENSE).
