# Plugins

Lo opcional no vive en el binario: vive en plugins. Un plugin es una carpeta con un `plugin.toml` dentro de
`~/.config/nictalope/plugins/<nombre>/` (`%APPDATA%\nictalope\plugins\<nombre>\` en Windows; con `NICTALOPE_CONFIG`
la carpeta `plugins/` queda junto a ese archivo).

**No hay motor de scripts.** Un plugin no trae código que nictalope ejecute por dentro: todo lo que hace, lo hace
corriendo comandos externos (los mismos que escribirías en la terminal). Eso lo mantiene liviano y fácil de revisar.

Un plugin puede aportar ocho cosas:

| Qué | Dónde aparece |
|---|---|
| **Acciones** | En la barra de búsqueda (⌘P / Ctrl+Espacio): abren un comando en una pestaña nueva o un split |
| **Pedidos al agente** | También en ⌘P: un texto que se le manda al agente del panel enfocado, como si lo escribieras |
| **Servidores MCP** | Se suman a los de `mcp.toml` y llegan a Claude Code y Codex al abrirlos desde nictalope (para agy: ⌘P › «Sincronizar MCP con agy») |
| **Prompts** | En la biblioteca del compositor (⌘⇧E), bajo «Prompts de plugins» |
| **Eventos** | Un comando que corre cuando un agente termina, edita un archivo o pide permiso |
| **Segmentos de estado** | Un texto corto en la barra de abajo, que sale de un comando que se corre cada N segundos |
| **Entorno** | Variables para los paneles que abras mientras el plugin está activo |
| **Archivos nuevos** | Un aviso con un botón para abrir lo que el agente dejó en la carpeta del panel |

## Confianza: nada corre sin tu aprobación

Un plugin nuevo **no hace nada** hasta que lo apruebas. Al aprobarlo ves todos los comandos que puede correr.
Si después cambia cualquier archivo de su carpeta (el manifiesto o un script que llama; `.git` no cuenta), queda
apagado otra vez hasta que lo vuelvas a aprobar.

- En la app: **⚙ Ajustes › Plugins** (o ⌘P › «Plugin <nombre>») muestra lo que puede hacer y el botón **Aprobar**.
  Al arrancar, un aviso te dice si hay plugins esperando.
- En la terminal: `nictalope plugin approve <nombre>` (te muestra los comandos y pide confirmar).

Las aprobaciones (nombre → sha256 de la carpeta) se guardan en `plugins-approved.json`, en la carpeta de estado de
nictalope (`~/Library/Application Support/nictalope/` en macOS, `~/.local/share/nictalope/` en Linux,
`%APPDATA%\nictalope\` en Windows, o `NICTALOPE_DATA_DIR`), solo legible por tu usuario.

**Desactivar** un plugin lo apaga sin borrar su aprobación (no aporta nada hasta que lo actives); **revocar** borra
la aprobación.

## La pestaña Plugins de Ajustes

**⚙ Ajustes › Plugins** lista los plugins instalados y los que vienen con nictalope (Playwright y Archify), cada
uno con una línea de descripción y su estado: *disponible*, *pendiente de aprobar*, *con cambios sin aprobar*,
*desactivado*, *aprobado y activo* o *con errores*. Los botones:

- **Instalar…** (los que vienen con la app): te muestra lo que va a poder hacer y, al confirmar, lo copia a
  `plugins/<nombre>` y lo deja aprobado. **Actualizar…** aparece si la copia que trae esta versión de la app es
  distinta a la instalada.
- **Aprobar…**: lo mismo que la ficha de ⌘P, con la lista de lo que va a poder hacer.
- **Activar / Desactivar** y **Quitar…** (borra su carpeta y su aprobación; lo que haya instalado en tus proyectos
  se queda).
- **Sus acciones**, a un clic (las mismas de ⌘P): si hay cambios sin guardar en otras pestañas pregunta si guardarlos o descartarlos, cierra Ajustes y la acción corre en el panel enfocado.

Todo se aplica al momento: no hace falta «Guardar».

![La pestaña Plugins de Ajustes, con Archify activo y Playwright disponible](img/settings-plugins.webp)

## Instalar, listar y quitar

```sh
nictalope plugin list                        # instalados y su estado
nictalope plugin add archify                 # uno de los que vienen con la app (archify, playwright)
nictalope plugin add plugins/playwright      # desde una carpeta (o ruta a su plugin.toml)
nictalope plugin add https://github.com/tu/plugin-x   # desde git (git clone --depth 1)
nictalope plugin add <ruta|url> --yes        # sin preguntar (-y también vale)
nictalope plugin approve <nombre> [--yes]    # aprobar uno que copiaste a mano o que cambió
nictalope plugin enable|disable <nombre>     # prenderlo o apagarlo sin perder la aprobación
nictalope plugin revoke <nombre>             # apagarlo y olvidar la aprobación
nictalope plugin remove <nombre>             # borrar su carpeta y su aprobación
```

`add` muestra el manifiesto y los comandos, pide confirmar por la entrada estándar, copia la carpeta (sin `.git` ni
enlaces simbólicos) a `plugins/<nombre>` y la deja aprobada. Si ya había uno con ese nombre, lo reemplaza.

## El manifiesto (`plugin.toml`)

```toml
name = "mi-plugin"          # obligatorio: minúsculas, números, - y _; igual al nombre de la carpeta
version = "0.1.0"           # opcional
description = "Qué hace"    # opcional, se muestra al aprobarlo
prompts = "prompts"         # opcional: carpeta de prompts (por defecto `prompts/`, si existe)
env = { MI_HERRAMIENTA_SIN_TELEMETRIA = "1" }   # opcional: entorno de los paneles que abras

[[actions]]
title = "Mi plugin: correr algo"   # lo que ves en ⌘P (busca por aquí)
command = "npm run algo {branch}"  # corre en la carpeta del panel enfocado
open = "tab"                       # "tab" (por defecto), "right" o "down" (split)
confirm = false                    # true: pide confirmación mostrando el comando
browser = false                    # true: abre en el visor integrado el primer puerto HTTP local que levante

[[actions]]
title = "Mi plugin: pedirle algo al agente"
prompt = "Revisa los cambios de {branch} contra {base}: {input}"   # en vez de `command`
ask = "¿Qué quieres que revise?"   # opcional: se pregunta antes; la respuesta va en {input}

[[mcp]]                            # como en mcp.toml, salvo `profiles` y `disabled` (no van aquí)
name = "mi-servidor"
command = "npx"                    # o `url = "https://…"` (con `headers = { … }` opcional); uno de los dos
args = ["-y", "mi-servidor-mcp"]
env = { TOKEN = "secret:mi-token" }   # los secretos salen de la bóveda (también en `headers`), como en mcp.toml
agents = ["claude", "codex"]       # vacío = todos

[[events]]
on = "stop"                        # "stop", "file_edit" o "permission"
command = "{plugin}/avisar.sh"     # recibe el JSON del evento por la entrada estándar
timeout_secs = 10                  # 1 a 300 (por defecto 10)
extensions = ["ts", "tsx"]         # solo para file_edit: qué archivos cuentan (vacío = todos)

[[status]]
command = "git rev-parse --abbrev-ref HEAD"   # se muestra la primera línea (recortada)
interval_secs = 30                 # 2 o más (por defecto 30)
timeout_secs = 5                   # 1 a 60 (por defecto 5)

[[outputs]]
glob = "reportes/**/*.html"        # relativo a la carpeta del panel, sin ..
label = "Abrir reporte"            # el botón del aviso (por defecto «Abrir»)
```

Un campo mal escrito o un valor que no existe da un error claro (con la línea), que ves en `nictalope plugin list`
y en la ficha del plugin en ⌘P. Un plugin con errores no aporta nada.

### Detalles

- **`{plugin}`** en un comando se reemplaza por la carpeta del plugin (entre comillas): así llamas a los scripts
  que trae (`command = "{plugin}/scripts/x.sh"`). En los servidores MCP también vale en `command` y `args`.
- **Variables de las acciones** (en `command` van entre comillas para el shell; en `prompt`, tal cual):
  `{agent}` (el agente del panel enfocado: `claude`, `codex`, `opencode`, `cursor`, `copilot`…, o vacío),
  `{cwd}` (su carpeta), `{branch}` (la rama actual), `{base}` (su base probable: de `origin/HEAD`, `develop`,
  `main` y `master`, la que está a menos commits) e `{input}` (lo que respondiste a `ask`).
- **Pedidos al agente** (`prompt`): se pegan en el panel enfocado y el Enter va aparte, como el compositor. Pasan
  por la guardia de secretos: si el texto trae una clave, te pregunta antes. Si el panel no tiene un agente, no se
  manda nada. `ask` (vale en `prompt` y en `command`, y exige `{input}`) abre un cuadro para escribir; Enter manda,
  Mayús+Enter es otra línea, y esa respuesta ya cuenta como confirmación.
- **Entorno** (`env` arriba del manifiesto): se agrega tal cual (valores literales; aquí no se expande `secret:nombre`,
  y si dos plugins activos declaran la misma variable gana el primero) a los paneles que se abren mientras el plugin
  está activo; los que ya estaban abiertos no cambian. Los nombres van en mayúsculas, números y `_` (sin empezar por
  número), y no se pueden poner `PATH`, `HOME`, `SHELL`, `USER`, `TERM`, `PWD`, `LD_*`, `DYLD_*` ni `NICTALOPE_*`.
- **Archivos nuevos** (`[[outputs]]`): un hilo mira cada 2 segundos, hasta en 16 carpetas de paneles abiertos, los
  archivos que encajan con `glob` (`*` y `?` dentro de un nombre, `**` hasta 8 niveles de carpetas). Lo que
  ya estaba al abrir la app no cuenta; un archivo nuevo (o reescrito) se avisa cuando deja de cambiar, con un
  botón que lo abre con el programa del sistema (el navegador, para un `.html`). Es barato: empieza por la parte
  fija del patrón (si `.archify/` no existe, no recorre nada), no entra en carpetas ocultas que el patrón no nombra
  (`.git`, temporales) ni en `node_modules` o `target`, y como mucho mira 4000 entradas por carpeta.
- **Variables** para eventos y segmentos: `NICTALOPE_PLUGIN` (nombre), `NICTALOPE_PLUGIN_DIR` (carpeta),
  `NICTALOPE_EVENT` (`stop`, `file_edit`, `permission` o `status`) y, en `file_edit`, `NICTALOPE_FILE`.
- **Eventos**: vienen del puente de estado de los agentes abiertos desde nictalope — Claude Code, Codex, agy y
  opencode (`Stop`, `PostToolUse` con `file_path` o `notebook_path`, y `PermissionRequest`). Corren en la carpeta del
  agente, cada uno en su hilo, sin bloquear la app ni la respuesta al agente; al pasarse del tiempo se corta el
  proceso entero. Como mucho corren 8 a la vez. Un evento `permission` solo avisa: no aprueba ni niega nada.
- **Segmentos**: corren en la carpeta del panel enfocado (primera línea con texto, hasta 48 caracteres). Si el comando
  falla o no imprime nada, el segmento no se muestra.
- **MCP y bóveda de claves**: si en `mcp.toml` ya tienes un servidor con el mismo nombre, gana el tuyo. Los agentes
  que ya estaban abiertos no cambian; los que abras después reciben los servidores nuevos. En `env` y `headers` de
  `[[mcp]]`, `"secret:nombre"` lee el valor del llavero del sistema (**⚙ Ajustes › Claves** o
  `nictalope secret set <nombre>`) y lo pasa solo al panel del agente (en Claude Code y al sincronizar con agy; Codex
  salta los servidores con secretos porque `-c` no expande variables; la pestaña Claves rastrea dónde se usan en
  `mcp.toml` y en los perfiles de `config.toml`, y si falta un secreto al abrir el agente nictalope avisa igual).
- **Prompts**: archivos `.md` (o `.txt`) con frontmatter opcional (`description:`), como los de tu biblioteca.
- La app relee los plugins sola cuando cambia algo en la carpeta `plugins/` o en las aprobaciones.

## Ejemplo: Playwright

En el repo está [`plugins/playwright`](../plugins/playwright): tres acciones, el MCP de Playwright para los agentes
y un prompt «Valida en el navegador».

```toml
name = "playwright"
version = "0.1.0"
description = "Tests de Playwright desde ⌘P, su servidor MCP para los agentes y un prompt para validar en el navegador"

[[actions]]
title = "Playwright: tests con UI"
command = "npx playwright test --ui"

[[actions]]
title = "Playwright: grabar un test"
command = "npx playwright codegen"
open = "right"

[[actions]]
title = "Playwright: ver el último reporte"
command = "npx playwright show-report"

[[mcp]]
name = "playwright"
command = "npx"
args = ["@playwright/mcp@latest"]
```

Y `prompts/Valida en el navegador.md`, que aparece en la biblioteca del compositor.

Para instalarlo: **⚙ Ajustes › Plugins › Instalar…**, `nictalope plugin add playwright`, o `nictalope plugin add plugins/playwright` desde el repo.

## Ejemplo: Archify

[`plugins/archify`](../plugins/archify) trae [Archify](https://github.com/tt-a1i/archify) (Apache-2.0), un skill
que convierte un repo, una rama o una pregunta en un HTML interactivo que funciona sin conexión:

- **«Archify: instalar en este proyecto»** corre `sh {plugin}/scripts/install.sh {agent}`: el script traduce el
  agente del panel al nombre de Archify (`claude` → `claude-code`), avisa si falta `npx`, muestra el comando exacto
  (`npx -y skills@latest add https://archify.si --skill archify --agent claude-code --copy --yes`, **sin
  `--global`**, en la raíz del repo) y pregunta antes de correrlo. `archify-pr` tiene su propia acción. En Windows
  (sin `sh`), corre ese comando a mano.
- **Cuatro pedidos al agente**: diagramar el repo, explicar la rama contra su base (`{branch}`, `{base}`), el
  diagnóstico de arquitectura y responder una pregunta (`ask` + `{input}`) como página.
- `env = { ARCHIFY_UPDATE_CHECK_DISABLED = "1", ARCHIFY_UPDATE_NOTICE_DISABLED = "1" }`: sin chequeo diario de
  versiones ni aviso en las páginas.
- `[[outputs]] glob = ".archify/**/*.html"`, `label = "Abrir diagrama"`: Archify deja cada resultado en
  `.archify/<tipo>-<tema>-<fecha>/<tema>.html` (sus temporales van en carpetas ocultas `.archify-…`, que no cuentan).

Para instalarlo: **⚙ Ajustes › Plugins › Instalar…**, o `nictalope plugin add archify`.

## Ejemplo: un aviso cuando el agente termina


```toml
name = "aviso"
description = "Deja una línea en un archivo cada vez que un agente termina"

[[events]]
on = "stop"
command = "printf '%s terminó en %s\\n' \"$(date +%H:%M)\" \"$PWD\" >> ~/agentes.log"

[[status]]
command = "tail -n 1 ~/agentes.log"
interval_secs = 10
```
