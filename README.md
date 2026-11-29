# nictalope

[![CI](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml/badge.svg)](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml) [![Licencia MIT](https://img.shields.io/badge/licencia-MIT-4ade80)](LICENSE) ![Plataformas](https://img.shields.io/badge/macOS%20%C2%B7%20Linux%20%C2%B7%20Windows-131313) [![Release](https://img.shields.io/github/v/release/Santiago1916/nictalope?color=4ade80)](https://github.com/Santiago1916/nictalope/releases/latest)

> *nictálope: que ve en la oscuridad.*

Terminal para macOS, Linux y Windows hecha en Rust, pensada para trabajar con agentes de IA (Claude Code, Codex, Antigravity `agy`, Gemini, opencode, aider…). Liviana, sin telemetría y configurable de punta a punta.

![nictalope: Claude Code a la izquierda, los tests a la derecha, y el sidebar con las sesiones, la tarea de cauce, el perfil y las mascotas](docs/img/hero.png)

<p align="center"><i>Claude Code trabajando en vista dividida junto a los tests. El sidebar muestra cada sesión con su estado exacto, la tarea que tiene tomada en cauce y el perfil de cuenta, y la barra de abajo las cuotas reales de 5 h y 7 días.</i></p>

**English:** a lightweight, telemetry-free terminal for macOS, Linux and Windows, written in Rust (egui + alacritty_terminal), built around AI coding agents: a sidebar of agent sessions with live status, per-session token usage, and conversations that come back when you reopen the app. Issues and PRs in English or Spanish are welcome.

## Así se ve

### Te necesitan: aprueba desde el sidebar
Cuando un agente pide permiso, aparece en el sidebar con **Permitir**, **En la sesión** y **Denegar**. No hace falta buscar en qué pestaña está.

<p align="center"><img src="docs/img/approvals-card.png" width="380" alt="Tarjeta Te necesitan con un pedido de Write"></p>

![Claude pide permiso para crear un archivo y nictalope lo muestra en la bandeja](docs/img/approvals.png)

### Rama, PR, puertos y contexto en cada tarjeta
Cada tarjeta del sidebar dice:
- en qué rama está el panel (⧉ si es un worktree);
- si esa rama tiene un PR abierto y cómo va su CI (✓ ✗ ●); clic en el PR lo abre en GitHub;
- qué puertos dejaron escuchando sus procesos; clic en uno abre `http://localhost:PUERTO`;
- cuánto lleva gastado Claude en esa rama.

Todo se consulta en segundo plano (el PR con `gh`, si tienes sesión) y cada dato se apaga en `[sidebar.git]`.

Cuando la conversación de un panel pasa el 80 % de su ventana de contexto, la tarjeta lo marca en naranja con el porcentaje y un botón para mandarle `/compact` (el umbral va en `[sidebar] context_warn`). Y cada carpeta del sidebar tiene un **＋** (o clic derecho › *Nueva sesión de Claude aquí*) para abrir otra sesión ahí mismo.

![Tarjetas del sidebar con rama, PR y su CI, puertos y costo](docs/img/sidebar-git.png)

### Avisa cuando un agente da vueltas
nictalope lee de a poco el transcript de cada sesión de Claude Code y marca la tarjeta cuando el agente se atasca en el turno actual:
- la misma herramienta con la misma entrada 4 veces;
- el mismo error 4 veces (sin contar números, horas ni rutas temporales);
- 150k tokens o 20 minutos sin editar ningún archivo.

Con clic derecho le mandas «Para y dime qué intentaste y qué falló» o ignoras el aviso. Se quita solo cuando el agente cambia de rumbo o empieza un turno nuevo. Los umbrales van en `[stuck]`.

![Tarjeta de un agente atascado con el motivo del aviso](docs/img/stuck-agent.png)

### Busca lo que sea con Ctrl+Espacio
Acciones, sesiones, archivos, temas, mascotas, idiomas, secretos y servidores MCP. Con `/` buscas archivos, y si eliges uno con Claude en el panel, se inserta como `@ruta`.

| Archivos | Temas |
|---|---|
| ![Barra de búsqueda con archivos de src](docs/img/palette.png) | ![Barra de búsqueda filtrando temas](docs/img/palette-themes.png) |

### Busca, abre y copia sin soltar el teclado
- **⌘F** busca en todo el historial, también lo que ya se fue hacia arriba. Enter sube, ⇧Enter baja.
- **⌘ + clic** sobre un link lo abre en el navegador, y sobre `archivo:línea` abre tu editor justo en esa línea (VS Code, Cursor, Zed o el que pongas en `[terminal] editor`).
- **⌘E** pone una etiqueta sobre cada link, ruta, hash o IP en pantalla. Escribes la letra y se copia; en mayúscula, se pega en el prompt.
- **Arrastra archivos o imágenes** sobre un panel y su ruta queda en el prompt, lista para pasársela a Claude.
- **Ves lo que pegaste:** al pegar una imagen (⌃V o ⌘V) o soltarla sobre el panel, su miniatura aparece encima del `[Image #1]` del prompt; al pasar el ratón se agranda y con un clic se abre (`[terminal] image_previews`).

En Linux y Windows, ⌘ es Ctrl+Shift (⌘F = Ctrl+Shift+F) y el clic de los links va con Ctrl.

![Búsqueda en el historial con las coincidencias resaltadas](docs/img/search.png)

![Selección rápida: una etiqueta sobre cada ruta, link, hash e IP](docs/img/hints.png)

![Miniaturas de dos imágenes pegadas sobre sus marcadores [Image #1] y [Image #2], con la primera agrandada](docs/img/image-previews.png)

### Salta entre comandos y copia su salida
nictalope reconoce las marcas de prompt del shell (OSC 133), y en zsh y bash las agrega solo, sin tocar tu `~/.zshrc`.
- **⌘↑ y ⌘↓** saltan al prompt anterior o siguiente.
- **⌘⇧G** copia la salida del último comando; **clic derecho** copia la del comando que tengas debajo del ratón, aunque ya esté en el historial.
- Si un comando tarda más de 15 s y estás en otra ventana, te avisa al terminar con su código de salida (`[shell] notify_after_secs`).

Se apaga con `[shell] integration = false`. Aparte, el terminal dibuja el subrayado ondulado, doble, punteado y rayado, con su color.

![Marcas de prompt: saltar entre comandos y copiar la salida de uno](docs/img/shell-marks.png)

### Tapa las API keys antes de que se escapen
nictalope reconoce las keys de GitHub, OpenAI, Anthropic, AWS, Slack, Google y Stripe, las claves privadas PEM, los JWT y los `*_KEY=valor` con valor aleatorio, y las dibuja tapadas (`ghp_••••2Ua4`).
- **⌘⌥V** (o ⌘ + clic sobre una) las muestra unos segundos.
- Si lo que vas a copiar, pegar o mandar a un agente (compositor, difusión, `nictalope send`) trae una, te pregunta antes, con la opción de mandarla tapada.
- `nictalope read-screen` y los lectores de pantalla también la reciben tapada.

Todo se detecta en local. Se apaga con `mask` y `warn` en `[secrets]`.

![Guardia de secretos: una key tapada en pantalla y el aviso antes de pegarla](docs/img/secret-guard.png)

### Revisa lo que hizo el agente y coméntale por línea
**⌘⇧R** (o clic derecho sobre la sesión › *Revisar cambios*) abre el diff de todo lo que cambió en el repo desde que arrancó la sesión de Claude, también lo que ya commiteó. Los archivos que editó ese agente van primero, con un filtro para ver solo esos.

- **Clic en una línea** para comentarla; **doble clic** la abre en tu editor.
- **Enviar al agente** le pega todos los comentarios como un solo prompt, con `archivo:línea` y el código de cada uno, y Claude se pone a corregir.
- Los comentarios que no mandaste siguen ahí si vuelves a abrir la revisión del mismo panel.

En Linux y Windows es Ctrl+Shift+Alt+R. Con otros agentes, o en una terminal normal, compara lo que no está commiteado contra `HEAD`.

![Revisión de cambios con comentarios por línea](docs/img/review.png)

### Escribe prompts largos sin pelear con la TUI
**⌘⇧E** abre un editor encima del panel. Ahí escribes con el ratón, varias líneas y sin miedo a que un Enter lo mande antes de tiempo.

- **`@` menciona un archivo** con búsqueda difusa: ↑↓ eligen, Tab o Enter lo insertan.
- **Biblioteca:** tus prompts (los `.md` de `~/.config/nictalope/prompts/`, o *Guardar en la biblioteca*) y los comandos de Claude del proyecto y de tu usuario, que entran como `/nombre`.
- **Historial** de lo que ya mandaste, para repetirlo o ajustarlo.
- Si tenías texto seleccionado en el terminal (un error, por ejemplo), entra citado.
- **⌘⏎ lo envía** como un solo mensaje; **Esc** cierra y guarda el borrador de ese panel.

![Compositor de prompts con @archivo](docs/img/compose.png)

### Lee las respuestas en markdown
La TUI corta los bloques de código y no deja copiarlos enteros. **⌘⇧M** (o clic derecho sobre la sesión › *Leer respuestas*) muestra las respuestas de Claude con formato: títulos, listas, tablas y código con colores, con un botón para **copiar cada bloque completo**.

- **← y →** pasan de una respuesta a otra; arriba de cada una ves el prompt que la pidió.
- Se actualiza solo cuando Claude termina una respuesta nueva.
- **Copiar todo** copia la respuesta en markdown.

![Lector en markdown con tabla y bloque de código](docs/img/reader.png)

### Mira qué hizo el agente en una línea de tiempo
**⌘⇧L** (o «Línea de tiempo» en el menú del panel) muestra la sesión del agente como una grabadora de vuelo:
- tramos de trabajando, esperándote e inactivo;
- cada herramienta como una marca, con su comando, cuánto tardó y si falló;
- tus mensajes y los tokens de cada turno, con un resumen arriba.

Rueda para acercar, arrastrar para moverte y doble clic para ver todo. Clic en un mensaje abre ese turno en el lector.

![Grabadora de vuelo: la línea de tiempo de una sesión de Claude](docs/img/flight.png)

### nictalope como IDE de Claude
El `claude` que abres desde nictalope se conecta a ella como lo haría con VS Code: `/ide` muestra «nictalope».
- **Diffs:** con `--permission-mode default`, cada edición que propone aparece como un diff con **Aceptar** (⌘⏎) y **Rechazar** (⌘⌫). Si viene de otro panel, la ves en la tarjeta «Ediciones por revisar» del sidebar.
- **Contexto:** selecciona texto en cualquier terminal y pulsa **⌘⌥K** para que Claude lo vea. Sobre una línea del modo revisión, la pone como `@archivo#L` en su prompt.

Funciona con un servidor local (127.0.0.1, con token) y un archivo en `~/.claude/ide/` que se borra al cerrar. Se desactiva con `ide = false` en `[integrations.claude]`.

![Diff de Claude en nictalope con Aceptar y Rechazar](docs/img/claude-ide.png)

### El mismo puente para Codex, agy y opencode
Lo que nictalope sabe de Claude Code ahora también lo sabe de los otros agentes que abres desde un panel:
- si está trabajando o ya terminó;
- qué archivos editó, para el aviso de choques y la revisión de cambios;
- su último mensaje.

Los pedidos de permiso de Codex, agy y opencode llegan a la bandeja «Te necesitan». Su configuración no se toca:
- a Codex se le pasan los hooks con `-c`;
- agy recibe una carpeta propia con su `hooks.json`, y sus pedidos de permiso llegan por OSC 7501 (`AGY_CLI_OSC7501=on` en el entorno del panel). nictalope contesta eligiendo la opción en el propio prompt de agy, así que también puedes responder en la terminal;
- opencode carga un plugin de nictalope por variable de entorno.

Se apaga por agente en `[integrations.agents]`.

![Un pedido de permiso de agy en la bandeja Te necesitan](docs/img/agy-approvals.png)

### Los agentes manejan la terminal
Desde cualquier panel, un agente o un script puede abrir paneles, escribir en ellos y leer lo que muestran, como con `kitty @`:

```bash
nictalope split -- npm run dev                # abre un panel al lado e imprime su id
nictalope send --pane 5 --enter "npm test"    # le manda la orden
nictalope read-screen --pane 5 --lines 100    # su salida en texto plano
nictalope notify "Listo" "los tests pasan"    # te avisa
nictalope list --json                         # qué hay abierto
```

Va por el canal local de los hooks (solo 127.0.0.1) y cada panel tiene su propio token, así que un panel no puede hacerse pasar por otro. Leer o escribir en otros paneles viene apagado (salvo en los que abriste con `nictalope split`); se enciende en **Ajustes › Privacidad** o en `[api]`. El protocolo está en [docs/API.md](docs/API.md).

![Un agente abre un panel, le manda los tests y lee su salida](docs/img/api.png)

### Varios agentes a la vez
- **Difusión:** ⌘ + clic (Ctrl + clic en Linux y Windows) en las tarjetas del sidebar elige paneles. «Enviar a los elegidos» escribe lo mismo en todos, por ejemplo `/compact` o `git pull`, y antes te muestra a cuáles va.
- **Cola:** mientras un agente trabaja, el compositor (⌘⇧E) ofrece **Encolar**. El prompt sale cuando el agente termina, de a uno, y la tarjeta muestra cuántos esperan.
- **Relevo:** con clic derecho, **Pasar la última respuesta a…** le manda a otro agente lo que respondió este.
- **Layouts por proyecto:** si el repo tiene un `.nictalope.toml`, el sidebar ofrece abrir su layout, con pestañas, splits, comandos y perfil. Por ejemplo, Claude a la izquierda, el dev server arriba y los tests abajo. La primera vez te muestra los comandos y te pide confiar en el archivo; si cambia, vuelve a preguntar. El formato está en [docs/LAYOUTS.md](docs/LAYOUTS.md).

![Layout del proyecto con Claude, el dev server y los tests](docs/img/layout-proyecto.png)

### Mismo prompt a varios agentes
⌘⇧N (o ⌘P › «Mismo prompt a varios agentes») le da la misma tarea a 2, 3 o 4 agentes a la vez: Claude, Codex, agy u opencode, cada uno con su perfil.
- **Cada intento trabaja aparte**, en su propio worktree de git: carpeta `<repo>-intentos/<slug>-<n>` y rama `intento/<slug>-<n>`, creada desde tu HEAD. Todos se abren en una pestaña con un panel por agente, y el prompt sale cuando el agente está listo.
- **Comparar:** cuando terminan, muestra el diff de cada intento contra la base, con sus totales.
- **Quedarte con uno:** «Quedarme con este» trae sus cambios a tu rama (commit en la rama del intento y `git merge --no-ff`).
- **Descartar:** «Descartar los demás» quita los otros worktrees y sus ramas.
- **Sobreviven al reinicio:** los grupos de intentos vuelven al abrir la app, con sus paneles. Si borraste un worktree, se marca para descartarlo.

Antes de tocar nada te muestra los comandos git exactos, y `--force` solo va si lo marcas.

![Comparar los intentos de varios agentes](docs/img/intentos.png)

### Grabar y compartir
- **Grabar:** ⌘⇧O graba el panel en [asciicast v2](https://docs.asciinema.org/manual/asciicast/v2/). Guarda la salida con sus tiempos en `~/Movies/nictalope`, y se reproduce con `asciinema play archivo.cast`. Lo que tecleas no se graba, salvo que pongas `[recording] input = true`. Mientras graba, un punto rojo marca la pestaña y la tarjeta.
- **Compartir:** «Compartir esta sesión» (⌘P o clic derecho en la tarjeta) genera una imagen con el agente, el modelo, la duración, los tokens, el costo, los archivos tocados y tu mascota. La guarda en `~/Pictures/nictalope` y la copia al portapapeles.

![Tarjeta para compartir una sesión](docs/img/share-card.png)

### Flujos y métricas
- **Flujos guardados:** guarda los comandos que repites en un TOML con `{{rama}}`, `{{mensaje}}` y una descripción. Van en `~/.config/nictalope/workflows/`, o en `.nictalope/workflows/` del repo para compartirlos. En ⌘P aparecen como «Flujo»: eliges uno, completas los valores y queda escrito en el panel, listo para Enter; con `confirm = false` se ejecuta solo. El formato está en [docs/WORKFLOWS.md](docs/WORKFLOWS.md).
- **Métricas:** ⌘⇧U lee los transcripts de Claude Code de `~/.claude` y de cada perfil, los indexa en segundo plano y muestra tokens y costo estimado por día, proyecto, modelo, agente y perfil, con la ventana de 5 h y los últimos 7 días. Los precios son los públicos de la API y los cambias en `[metrics.prices]`.

![Métricas de uso de Claude Code](docs/img/metrics.png)

### Plugins: suma lo que quieras sin que pese
Lo opcional no vive en el binario. Un plugin es una carpeta con un `plugin.toml` en `~/.config/nictalope/plugins/` que puede sumar:
- acciones a ⌘P;
- servidores MCP para tus agentes;
- prompts para el compositor;
- comandos que corren cuando un agente termina, edita un archivo o pide permiso;
- textos en la barra de estado.

No hay motor de scripts: todo son comandos externos. Ninguno corre hasta que apruebas el plugin viendo exactamente qué puede ejecutar, y si el plugin cambia, te pregunta otra vez.

```bash
nictalope plugin add plugins/playwright
```

```bash
nictalope plugin list
```

El de Playwright trae los tests con UI, `codegen`, el último reporte y el MCP de Playwright para que Claude maneje el navegador. El formato está en [docs/PLUGINS.md](docs/PLUGINS.md).

El de [Archify](https://github.com/tt-a1i/archify) (`nictalope plugin add archify`) instala el skill solo en tu proyecto y le pide al agente del panel un diagrama interactivo del repo, de la rama o de una pregunta; cuando el HTML está listo, un aviso lo abre en el navegador.

![Acciones de Playwright en la barra de búsqueda](docs/img/plugins.png)

### Terminal rápida con un atajo global
Un atajo de todo el sistema (⌃\` por defecto; funciona aunque nictalope no tenga el foco) baja una terminal desde el borde superior de la pantalla, encima de todo, con su propio panel que sigue vivo mientras la app corre. El mismo atajo la esconde y el foco vuelve a la app que estabas usando; Esc también, si el shell está en su prompt.

Viene apagada porque el atajo le gana a las demás apps (⌃\` es también el de la terminal de VS Code): actívala en **Ajustes › Privacidad**, donde puedes grabar otro atajo (por ejemplo ⌥Espacio), o con `enabled = true` en `[quick_terminal]`, donde también va el alto. Sin activarla, se abre desde la barra de búsqueda («Terminal rápida»). En macOS no pide permisos de accesibilidad; en Linux funciona con X11 (Wayland no permite atajos globales).

![Terminal rápida bajando desde el borde superior de la pantalla](docs/img/quick-terminal.png)

### Ajustes con vista previa
El botón **⚙ Ajustes** del pie del sidebar (o ⌘,) abre un panel con nueve secciones. En **Diseño** eliges entre 8 diseños (Nictálope, Papel, Neón, Mínimo, Vidrio, Retro, Nórdico, Pastel): cada tarjeta es una mini terminal con sus colores, su letra y su mascota, y al pasar el ratón la ventana entera se pone así. **Colores** y **Mascota** son el tema y las mascotas de siempre. En **Ventana** está la transparencia en % (de 0 a 70), el desenfoque de macOS, la letra y las esquinas. **Privacidad** reúne la terminal rápida (con su atajo), lo que la API les permite a los agentes y la guardia de secretos, cada opción con una línea que explica qué hace. **Claves** es la bóveda de secretos: la lista de tus claves (solo el nombre, nunca el valor), dónde la usa cada una y las referencias `secret:x` que apuntan a una que no existe; ahí agregas una (el valor se escribe oculto y va directo al llavero), reemplazas su valor, la borras o copias su referencia `secret:nombre`, y eso se aplica al momento. **Horario** fija el modo despierto (apagado, siempre o auto, y si también la pantalla) y tu jornada, muestra los activadores con su próxima ejecución y abre la vista Horario completa. «Guardar» escribe solo lo que cambió en `config.toml`, sin borrar tus comentarios; Esc deja todo como estaba.

**Plugins** lista los instalados y los que vienen con la app (Playwright, Archify) con su estado, y los instala, aprueba (viendo qué van a poder hacer), activa, desactiva o quita al momento, con sus acciones a un clic.

![Panel de ajustes con la galería de diseños](docs/img/settings.png)

![Sección Claves del panel de ajustes con claves de prueba, dónde se usan y una que falta](docs/img/settings-vault.png)

En **Distribución** eliges cómo se acomoda la ventana: Clásico, Enfoque (sin sidebar), Compacto (sidebar angosto), Sidebar a la derecha, Destacado (uno grande y los demás apilados), Columnas, Mosaico (2×2) y Pila. El sidebar se previsualiza al pasar el ratón; el clic acomoda los paneles de la pestaña actual (abre shells en la misma carpeta si faltan, no cierra ninguno) y Cancelar lo deshace. Con «Usar en pestañas nuevas», ⌘T las abre así (`[layout] default`); también están en ⌘P («Distribución: Mosaico»).

![Distribución Destacado con tres paneles y la galería de distribuciones](docs/img/layouts.png)

### Horario y modo despierto
Las ventanas de uso de 5 h del modelo empiezan con tu primer mensaje. Con `[[schedule]]`, nictalope manda uno corto a la hora que digas: un «hola» a las 4:00 abre la ventana 4–9 y otro a las 9:00 la de 9–14, así llegas a la jornada con una ventana nueva. En `mode = "oneshot"` corre aparte y barato (`claude -p` con haiku, sin herramientas ni MCP, con el perfil de cuenta que elijas); en `mode = "pane"` abre siempre un panel nuevo en esa carpeta (nunca escribe en uno tuyo que espera un permiso o tiene un borrador). Si la app estaba cerrada o el equipo dormido y la hora ya pasó, no se dispara tarde: queda «saltado» en el registro, y con varias ventanas abiertas solo una dispara. La vista **Horario** (⌘P o Ajustes › Horario) muestra la próxima ejecución, el último resultado, «Probar ahora» y tu día en una franja de 24 h con la jornada y las ventanas que quedan abiertas. Desde la terminal: `nictalope schedule list | run <nombre>`.

El **modo despierto** (el ☕ de la barra de estado, Ajustes › Horario o `[awake] mode = "on" | "auto"`) evita el reposo por inactividad mientras un agente trabaja o hay un activador cerca, y lo suelta al apagarlo o al cerrar la app. Con la tapa cerrada, un portátil macOS duerme igual salvo con corriente y monitor externo; despertarlo a una hora (`sudo pmset repeat wakeorpoweron MTWRF 03:55:00`) pide sudo, y nictalope no lo hace.

![Horario con la jornada y las ventanas de 5 h](docs/img/schedule.png)

### Fondo translúcido
Con la transparencia de **Ajustes › Ventana** (o `opacity` en `[window]`, de 0.3 a 1.0) el fondo del terminal deja ver lo que hay detrás; el texto sigue opaco y el sidebar queda un poco más opaco para que se lea. En macOS, `blur = true` desenfoca el fondo y el cambio se ve en vivo; en Linux y Windows, la primera vez que la bajas de 1.0 pide reiniciar la app.

![Ventana translúcida que deja ver lo que hay detrás](docs/img/translucent.png)

### Temas con vista previa en vivo
Ocho temas incluidos, con el negro minimalista por defecto. Pasas el mouse por uno y lo ves al instante. Aquí, tokyo-night, catppuccin-mocha, dracula y github-light:

![Cuatro temas lado a lado](docs/img/themes.png)

### Mascotas que reaccionan a tus agentes
Duermen si no pasa nada, caminan mientras un agente trabaja, preguntan cuando uno te espera y celebran cuando termina. También puedes dibujar la tuya.

<p align="center"><img src="docs/img/pets.png" width="520" alt="Las trece mascotas en pixel art, dormidas en el pie del sidebar"></p>

### Bienvenida en tu idioma
Español, inglés o portugués, con tema y mascota a elección desde el primer minuto.

![Pantalla de bienvenida](docs/img/welcome.png)

### Con lector de pantalla
nictalope se puede usar con VoiceOver, Narrador u Orca. Cada panel se publica como un área de texto de solo lectura, con el título del panel como nombre, las líneas visibles como contenido y la posición del cursor. Las pestañas, el sidebar y los botones de solo ícono tienen nombre propio. Se elige con `[ui] accessibility = "auto" | "on" | "off"`; sin un lector activo no cuesta nada.

## Qué hace hoy

- **Terminal completa**: emulador de `alacritty_terminal`, colores ANSI/256/truecolor, scrollback, selección con doble y triple clic, pegado con bracketed paste, IME para teclas muertas (´ ¨ ñ).
- **Pestañas y splits** con divisores arrastrables, y **vista dividida como en el navegador**: arrastra una pestaña (o una sesión del sidebar) sobre el terminal y suéltala a un lado; con clic derecho también puedes traerla junto a la actual o devolver un panel a su propia pestaña.
- **Sidebar de agentes**: cada panel agrupado por proyecto, con estado *Working / Waiting / Done*, búsqueda y filtros. El punto de estado late mientras el agente trabaja.
- **Detección de agentes**: reconoce `claude`, `codex`, `agy`, `gemini`, `opencode`, `aider`, `cursor-agent` y `copilot` aunque corran bajo node/bun/python.
- **Tokens por sesión** (Claude Code): contexto actual, total de la conversación y modelo, leídos de forma incremental y sin duplicados desde `~/.claude/projects`.
- **Las conversaciones no se pierden**: al lanzar `claude`, nictalope le asigna un `--session-id`. Al cerrar guarda pestañas, splits y carpetas, y al reabrir retoma cada conversación con `claude --resume <id>`.
- **Notificación de macOS** cuando un agente termina y la ventana no está al frente.
- **Ajustes con vista previa** (⚙ en el sidebar o ⌘,): 8 diseños listos (tema + letra + esquinas + transparencia + mascota) que se ven en la ventana al pasar el ratón, 8 distribuciones (sidebar oculto, angosto o a la derecha; paneles en destacado, columnas, mosaico o pila), % de transparencia, los interruptores de privacidad, el modo despierto y tu jornada, guardados en tu `config.toml` sin tocar tus comentarios; y tus claves de la bóveda (solo los nombres y dónde se usan) para agregarlas, reemplazarlas o borrarlas.
- **Temas incluidos** con selector en vivo (Ajustes o ⌘⌥T): nictalope (negro minimalista con acento verde, por defecto), grafito, tokyo-night, catppuccin-mocha, gruvbox-dark, dracula, nord y github-light.
- **Varias sesiones y varias cuentas**: abre tantas sesiones de Claude (o Codex, agy…) como quieras, cada una en su pestaña o split. Con **perfiles**, cada panel usa su propia cuenta de Claude (`CLAUDE_CONFIG_DIR`), su cuenta de GitHub (token de `gh` solo en ese panel) y su identidad de git, elegidos al abrir la sesión o según la carpeta. La cuenta global del sistema no se toca.
- **Mascotas en pixel art** que reaccionan a tus agentes: duermen si no pasa nada, caminan mientras uno trabaja, preguntan cuando uno te espera y celebran cuando termina. Al hacer clic te cuentan cómo van tus sesiones. Trae búho, gato, zorro, fantasma, robot, perro, pingüino, rana, pulpo, capibara, ajolote, mapache y dragón, cada una con su voz, y puedes dibujar las tuyas en `[[pet.custom]]`.
- **Amigable desde el primer minuto**: bienvenida para elegir tema y mascota, tarjetas de «prueba esto» con un botón para aplicarlo, y vista previa en vivo de los temas al pasar el mouse.
- **Aviso de nuevas versiones** con los pasos para actualizar (se apaga con `[updates] check = false`).
- **Seguridad local**: confirmación al pegar varias líneas, control del portapapeles (OSC 52) y archivos de estado privados. Ver [SECURITY.md](SECURITY.md).
- **Búsqueda en el historial** (⌘F) con las coincidencias resaltadas y el contador `3/17`.
- **Links y rutas clicables** con ⌘ + clic: URLs, enlaces OSC 8 y `archivo:línea:columna`, que abren el navegador o el editor en esa línea.
- **Selección rápida** (⌘E): etiquetas sobre links, rutas, hashes e IPs para copiarlos o pegarlos sin el ratón.
- **Arrastrar archivos e imágenes** sobre un panel pega su ruta escapada en el prompt.
- **Teclado y ratón modernos para las TUIs:** protocolo de teclado kitty (⇧⏎ hace salto de línea en Claude Code; Esc, Tab y Ctrl+letra sin ambigüedad) y ratón SGR con clics, arrastre y rueda para los programas que lo piden. Con ⇧ + arrastrar seleccionas texto igual.
- **Revisión de cambios** (⌘⇧R): el diff de la sesión del agente, con comentarios por línea que vuelven a él como un prompt.
- **Compositor de prompts** (⌘⇧E): varias líneas, `@archivos`, biblioteca de prompts y `/comandos`, e historial.
- **Lector en markdown** (⌘⇧M): las respuestas de Claude con formato y un botón para copiar cada bloque de código.
- **Claude Code usa nictalope como su IDE:** cada edición llega como un diff nativo para aceptar o rechazar, y ⌘⌥K le pasa a Claude la selección del terminal o una línea de la revisión.
- **Estado exacto también para Codex, agy y opencode:** trabajando o listo, archivos tocados, último mensaje y aprobaciones desde el sidebar (Codex, agy y opencode; agy vía OSC 7501).
- **Orquestar agentes:** difusión a los paneles elegidos, cola de prompts para cuando el agente termine, relevo de la última respuesta a otro agente y layouts por proyecto con `.nictalope.toml`.
- **Varios agentes, un prompt** (⌘⇧N): el mismo prompt a 2-4 agentes en worktrees separados, comparar sus diffs y quedarte con el mejor. Los intentos sobreviven al reinicio.
- **Grabar y compartir:** graba un panel en asciicast (⌘⇧O) y saca una tarjeta PNG de la sesión del agente.
- **Flujos guardados:** comandos con `{{parámetros}}` en TOML (tuyos o del repo) que eliges en ⌘P.
- **Métricas de uso** (⌘⇧U): tokens y costo de Claude Code por día, proyecto, modelo, agente y perfil, con la ventana de 5 h y los últimos 7 días.
- **Plugins declarativos**: acciones en ⌘P, MCP para los agentes, prompts, comandos ante eventos y segmentos en la barra de estado; nada corre hasta que lo apruebas. Viene uno de Playwright.
- **API para agentes:** `nictalope split | send | read-screen | notify | list` desde cualquier panel, como `kitty @`.
- **Git y red en cada tarjeta:** rama y worktree, PR con su CI, puertos escuchando (clic abre localhost) y costo acumulado de la rama.
- **Semáforo de contexto** con `/compact` en un clic y «Nueva sesión de Claude aquí» en cada carpeta del sidebar.
- **Marcas de prompt (OSC 133):** ⌘↑/⌘↓ entre comandos, ⌘⇧G copia la salida del último y aviso al terminar uno largo; subrayados con estilo y color.
- **Agente atascado:** la tarjeta avisa cuando el agente repite la misma herramienta o el mismo error, o gasta tokens sin editar nada.
- **Grabadora de vuelo** (⌘⇧L): la sesión del agente en una línea de tiempo, con herramientas, mensajes y tokens.
- **Guardia de secretos:** API keys tapadas en pantalla (⌘⌥V las muestra) y aviso antes de copiarlas, pegarlas o mandarlas a un agente.
- **Cerrar tareas de cauce** desde el sidebar, con un formulario de evidencia que corre `ops done`.
- **Terminal rápida** con un atajo global (opt-in en `[quick_terminal]`), **fondo translúcido** con blur en macOS y **lectores de pantalla** (VoiceOver, Narrador, Orca).
- **Barra de búsqueda rápida** (Ctrl+Espacio o ⌘P) para buscar acciones, sesiones, archivos, temas, mascotas e idioma.
  - Prefijos: `>` acciones, `@` sesiones, `/` archivos, `#` temas.
  - Al elegir un archivo con Claude en el panel, inserta `@ruta`; en un shell pega la ruta.
- **En tu idioma:** español, inglés y portugués. Toma el del sistema o el que elijas en la bienvenida o en la barra.
- **Config en TOML con recarga en caliente** (`~/.config/nictalope/config.toml`): fuente, colores, atajos, animaciones y lanzadores. Si guardas un error, se queda la config anterior y el error aparece en la barra de estado.

## Instalar

Funciona en **macOS (Apple Silicon e Intel), Linux y Windows 10/11**.

### Descargar un release (lo más fácil)

En [Releases](https://github.com/Santiago1916/nictalope/releases/latest) baja el paquete de tu sistema. Cada uno trae su `.sha256` para verificar la descarga.

| Sistema | Paquete | Cómo instalarlo |
|---|---|---|
| macOS (Apple Silicon e Intel) | `nictalope-vX.Y.Z-macos-universal.zip` | Descomprime y mueve `nictalope.app` a `~/Applications` (ver nota abajo). |
| Linux x86_64 | `nictalope-vX.Y.Z-linux-x86_64.tar.gz` | `tar xzf` el archivo y corre `./linux/install.sh`: queda en `~/.local/bin` y en el menú de apps. |
| Windows x86_64 | `nictalope-vX.Y.Z-windows-x86_64.zip` | Descomprime en una carpeta y abre `nictalope.exe`. |

**Nota para macOS:** la app no está notarizada por Apple y la primera vez macOS la bloquea. Para permitirla:

```bash
xattr -dr com.apple.quarantine ~/Applications/nictalope.app
```

**Nota para Windows:** SmartScreen puede mostrar «Windows protegió tu PC»; elige «Más información › Ejecutar de todas formas».

### Compilar desde el código

Necesitas [Rust estable](https://rustup.rs). Opcional: los agentes que uses (`claude`, `codex`, `agy`…) y [`gh`](https://cli.github.com) para los perfiles con cuentas de GitHub.

**macOS** (requiere `xcode-select --install`) y **Linux**:

```bash
git clone https://github.com/Santiago1916/nictalope.git && cd nictalope && ./scripts/install.sh
```

- En macOS arma `nictalope.app` con su ícono y la deja en `~/Applications`.
- En Linux deja el binario en `~/.local/bin` y agrega nictalope al menú de aplicaciones.
- En Linux primero instala las librerías de ventana. Por ejemplo, en Debian/Ubuntu:

```bash
sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev libgl1-mesa-dev
```

**Windows** (PowerShell, con [Build Tools de Visual Studio](https://visualstudio.microsoft.com/visual-cpp-build-tools/) para Rust):

```powershell
git clone https://github.com/Santiago1916/nictalope.git; cd nictalope; .\scripts\install.ps1
```

Queda en `%LOCALAPPDATA%\Programs\nictalope` y en el Menú Inicio.

Si clonas, usa la rama `main`: es la versión estable.

### Primer uso

1. Abre **nictalope**: Spotlight o Launchpad en macOS, el menú de aplicaciones en Linux, el Menú Inicio en Windows.
2. La bienvenida te deja elegir tema y mascota.
3. Fíjala en el Dock o en la barra de tareas: clic derecho en el ícono › Mantener en el Dock / Anclar.
4. La config queda en `~/.config/nictalope/config.toml` (Windows: `%APPDATA%\nictalope\config.toml`). Ajustes se abre con ⌘, (Ctrl+Shift+,) y el archivo con ⌘⌥, (Ctrl+Shift+Alt+,).

### Actualizar

La app avisa cuando hay versión nueva. Si instalaste desde un release, baja el paquete nuevo. Si compilaste, «Cómo actualizar» copia el comando:

```bash
cd nictalope && git pull && ./scripts/install.sh
```

En Windows: `git pull; .\scripts\install.ps1`.

### Desinstalar

- **macOS:** `rm -rf ~/Applications/nictalope.app ~/.config/nictalope ~/Library/Application\ Support/nictalope`
- **Linux:** `rm -f ~/.local/bin/nictalope ~/.local/share/applications/nictalope.desktop && rm -rf ~/.config/nictalope ~/.local/share/nictalope`
- **Windows:** borra `%LOCALAPPDATA%\Programs\nictalope`, `%APPDATA%\nictalope` y el acceso directo del Menú Inicio.

Las conversaciones de tus agentes no se tocan: viven en sus propias carpetas (por ejemplo `~/.claude`).

### Problemas comunes

| Síntoma | Solución |
|---|---|
| macOS: «no se puede abrir porque es de un desarrollador no identificado» | Corre el `xattr` de arriba, o clic derecho › Abrir. |
| `claude` o `gh` «command not found» dentro de nictalope | En macOS y Linux se abre un shell de login: revisa que tu `PATH` esté en `~/.zprofile`, `~/.zshrc` o `~/.bashrc`. |
| Linux: no abre la ventana | Faltan las librerías de X11/Wayland de arriba, o los drivers de OpenGL. |
| Windows: quiero otro shell | `[terminal] shell = "pwsh.exe"` (o `cmd.exe`) en la config. |
| No veo tokens en la barra | Solo aparecen en paneles con Claude Code, después de su primera respuesta. |
| La config no carga | El error aparece en la barra de estado; mientras tanto sigue la config anterior. |

## Atajos por defecto

| Acción | Atajo |
|---|---|
| Nueva pestaña | ⌘T |
| Nueva pestaña con Claude Code | ⌘⇧T |
| Ajustes (diseños, colores, mascota, ventana, privacidad) | ⌘, |
| Dividir a la derecha / abajo | ⌘D / ⌘⇧D |
| Ver otra pestaña al lado | arrastrar la pestaña al terminal, o clic derecho › Ver junto a la pestaña actual |
| Cerrar panel | ⌘W |
| Panel siguiente / anterior | ⌘⌥→ / ⌘⌥← (o ⌘] / ⌘[) |
| Pestaña siguiente / anterior | ⌃Tab / ⌃⇧Tab (o ⌘⇧] / ⌘⇧[) |
| Ir a la pestaña 1–9 | ⌘1 … ⌘9 |
| Mostrar u ocultar sidebar | ⌘B |
| Barra de búsqueda | Ctrl+Espacio o ⌘P (Ctrl+Shift+P en Linux/Windows) |
| Buscar en el historial | ⌘F |
| Selección rápida | ⌘E |
| Prompt anterior / siguiente | ⌘↑ / ⌘↓ |
| Copiar la salida del último comando | ⌘⇧G |
| Revisar los cambios del agente | ⌘⇧R |
| Compositor de prompts | ⌘⇧E |
| Lector en markdown | ⌘⇧M |
| Línea de tiempo del agente | ⌘⇧L |
| Mandarle a Claude la selección | ⌘⌥K |
| Mostrar los secretos tapados | ⌘⌥V |
| Mismo prompt a varios agentes | ⌘⇧N |
| Grabar el panel | ⌘⇧O |
| Métricas de uso | ⌘⇧U |
| Terminal rápida (si la activas) | ⌃\` (global, se cambia en `[quick_terminal] hotkey`) |
| Siguiente tema | ⌘⌥T (Ctrl+Shift+Alt+Y en Linux y Windows) |
| Tamaño de fuente | ⌘= / ⌘- / ⌘0 |
| Limpiar pantalla e historial | ⌘K |
| Abrir la config | ⌘⌥, |

En **Linux y Windows** el ⌘ de la tabla es **Ctrl+Shift** (Ctrl+Shift+T nueva pestaña, Ctrl+Shift+D dividir…), porque Ctrl+letra tiene que llegar al shell, y ⌘⇧ o ⌘⌥ suman Alt (⌘⇧R = Ctrl+Shift+Alt+R). Como ⌘⇧T y ⌘⌥T serían las mismas teclas, ahí «Siguiente tema» es Ctrl+Shift+Alt+Y. Ctrl+C copia si hay texto seleccionado y si no interrumpe, Ctrl+Shift+C / Ctrl+Shift+V copian y pegan, y Alt+1…9 cambia de pestaña.

Todos se cambian en `[keys]`. En teclado español ⌥ escribe `@ # | [ ]`, por eso `option_as_alt` viene apagado: ⌥←/⌥→ saltan palabras igual.

## Configuración

El archivo se crea comentado la primera vez. Un ejemplo:

```toml
theme = "tokyo-night"

[font]
path = "~/Library/Fonts/JetBrainsMono-Regular.ttf"
size = 14.0

[ui]
animations = true

[colors]            # solo lo que quieras cambiar sobre el tema
accent = "#ff9e64"

[[launchers]]
name = "Claude en modo plan"
command = "claude --permission-mode plan"
```

## Perfiles de cuenta

```toml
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

«Nueva sesión» pregunta con qué perfil abrir, y los paneles en esas carpetas lo eligen solos. El sidebar y la barra de estado muestran el perfil y la cuenta de GitHub de cada panel.

## Puente con Claude Code: estado exacto, aprobaciones y cuotas

Al abrir Claude desde nictalope (Nueva sesión, ⌘⇧T, la barra de búsqueda o al retomar), nictalope le pasa sus hooks y su statusLine con `--settings`. Tu `settings.json` no se toca, y tus hooks y plugins siguen funcionando porque los hooks se suman.

- **Estado exacto:** trabajando, esperando, pide permiso o listo, avisado por Claude y no deducido de la salida.
- **Bandeja «Te necesitan»:** cuando Claude pide permiso, aparece en el sidebar con **Permitir**, **En la sesión** y **Denegar**, sin buscar la pestaña. Si no contestas, Claude muestra su prompt de siempre.
- **Cuotas reales:** 5 h y 7 días, más el costo de la sesión en la barra de estado, con aviso al pasar el 80 %.
- **Tareas y subagentes:** «tareas 3/7 · subagentes 2» debajo de cada sesión, y aviso cuando compacta.
- **Choques:** si dos agentes editan el mismo archivo, te avisa.
- **Sesiones en segundo plano** (`claude --bg`): aparecen en el sidebar con un botón para abrirlas (`claude attach`).
- **Avisos al celular (opcional):** con [ntfy](https://ntfy.sh), en `[integrations.push]`, cuando un agente termina o pide permiso y la ventana no está al frente.

El canal es local (`127.0.0.1` con un token secreto por ejecución). Se apaga con `[integrations.claude] hooks = false`. Si escribes `claude` a mano en un shell, esa sesión no tiene hooks; ábrela desde nictalope para tener todo esto.

## MCP compartido entre agentes

Declara tus servidores MCP una sola vez en `~/.config/nictalope/mcp.toml` (en Windows, `%APPDATA%\nictalope\mcp.toml`). nictalope se los pasa a cada agente al abrirlo, sin tocar la configuración de cada uno:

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
| Claude Code | `--mcp-config` por sesión. El archivo generado lleva `${NICTALOPE_SECRET_…}` y el valor real va solo en el entorno del panel. |
| Codex | `-c mcp_servers.…` por sesión (servidores sin secretos). |
| agy | No tiene MCP por sesión: barra de búsqueda › «Sincronizar MCP con agy». Corre `agy mcp add` después de pedirte confirmación. |

La barra de estado muestra **⚡ MCP n** en los paneles que recibieron servidores.

## Bóveda de secretos

Guarda tokens y claves en el **llavero del sistema** (Keychain en macOS, Credential Manager en Windows, Secret Service en Linux), cifrados por el sistema operativo:
- **Desde la app:** ⚙ Ajustes › Claves (lista, dónde se usa cada una, agregar, reemplazar, borrar y copiar la referencia) o la barra de búsqueda › «Guardar un secreto». El valor se escribe oculto.
- **Desde la terminal:** `nictalope secret set bitbucket < token.txt`, `nictalope secret list` y `nictalope secret rm bitbucket`.

Úsalos como `secret:nombre` en `mcp.toml` o en el `env` de un perfil: el valor llega solo al panel que lo necesita y nunca queda en un archivo. nictalope guarda solo la lista de nombres.

**Importante:**
- Un agente puede leer las variables de su entorno, y lo que lee viaja al servidor de su modelo. Usa **tokens con permisos acotados y revocables**, no las contraseñas de tus cuentas personales.
- La primera vez (y después de cada actualización), macOS te pide permiso para que nictalope lea el llavero. Elige «Permitir siempre».

## Integración con cauce

Si un repo tiene una instancia de [cauce](https://github.com/ingeniomaps/cauce) (planificación verificable para agentes), nictalope la detecta sola. La busca dentro del repo (`ops/`), en la raíz (modo embebido) o **al lado del repo como `<repo>-ops`**: así un repo público lleva su planificación en un repo privado aparte.
- **Sidebar:** agrupa por repo y muestra **◆ cauce** con lo que espera decisión humana, las ideas del inbox y el trabajo recurrente vencido.
- **Cada sesión de agente:** muestra la tarea que tiene tomada su runner (por ejemplo `claude · Working · 012-login-con-google`). La barra de estado también la muestra.
- **Menú «◆ cauce»:** abre `/onboard`, `/flow` o `/autobuild` con Claude en la raíz del repo.
- **Clic en «◆ cauce» junto al grupo:** las tareas tomadas y las que están en cola. Puedes **tomar** una para el agente del grupo, **soltarla** o **abrir su worktree** en una pestaña nueva. Cada acción pide confirmación antes.
- **Cerrar una tarea:** las tareas tomadas tienen «Cerrar…», un formulario con la evidencia que pide `ops done`. `tests` trae una línea `CN → ` por criterio de la tarea y `commit` el último commit de su rama `task/<tarea>`. nictalope revisa los campos antes de mandarlos; si cauce rechaza, su mensaje queda en el formulario, y si acepta, la tarea pasa a `planning/done/` y su reclamo se suelta.

![Formulario para cerrar una tarea de cauce con su evidencia](docs/img/cauce-done.png)

La lectura usa los comandos `--json` de su CLI cada 30 s, en un hilo aparte y con timeout. Solo escribe en la instancia cuando confirmas una de esas acciones. Necesita Node.js. Se apaga con `[integrations.cauce] enabled = false`.

## Privacidad

Sin telemetría. La única llamada de red es el aviso de versiones (opcional). Toda la información de procesos y tokens se lee en local (`ps`, `lsof` y los transcripts de los agentes en tu disco).

## Estado y hoja de ruta

Es un proyecto joven. [ROADMAP.md](ROADMAP.md) tiene lo que viene: un daemon para que los agentes sobrevivan al cierre de la ventana, imágenes del protocolo kitty, ligaduras y emoji a color, y el costo por PR. La arquitectura está en [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## ¿En qué se diferencia?

[docs/COMPARISON.md](docs/COMPARISON.md) la compara función por función con Warp, Ghostty, iTerm2, WezTerm, Kitty, Alacritty, Wave, Tabby, cmux y herdr.

## Contribuir

- [CONTRIBUTING.md](CONTRIBUTING.md): ramas (`main` = producción, `develop` = desarrollo), flujo y reglas de commits (Conventional Commits).
- [Guía de code review](docs/REVIEW.md).
- [Principios del proyecto](docs/PRINCIPLES.md).
- [Código de conducta](CODE_OF_CONDUCT.md).
- [Seguridad](SECURITY.md).
- [CHANGELOG](CHANGELOG.md).

Licencia [MIT](LICENSE).
