# Plugins

Lo opcional no vive en el binario: vive en plugins. Un plugin es una carpeta con un `plugin.toml` dentro de
`~/.config/nictalope/plugins/<nombre>/` (al lado de `config.toml`; con `NICTALOPE_CONFIG` la carpeta `plugins/`
queda junto a ese archivo).

**No hay motor de scripts.** Un plugin no trae código que nictalope ejecute por dentro: todo lo que hace, lo hace
corriendo comandos externos (los mismos que escribirías en la terminal). Eso lo mantiene liviano y fácil de revisar.

Un plugin puede aportar cinco cosas:

| Qué | Dónde aparece |
|---|---|
| **Acciones** | En la barra de búsqueda (⌘P / Ctrl+Espacio): abren un comando en una pestaña nueva o un split |
| **Servidores MCP** | Se suman a los de `mcp.toml` y llegan a Claude Code y Codex al abrirlos desde nictalope |
| **Prompts** | En la biblioteca del compositor (⌘⇧E), bajo «Prompts de plugins» |
| **Eventos** | Un comando que corre cuando un agente termina, edita un archivo o pide permiso |
| **Segmentos de estado** | Un texto corto en la barra de abajo, que sale de un comando que se corre cada N segundos |

## Confianza: nada corre sin tu aprobación

Un plugin nuevo **no hace nada** hasta que lo apruebas. Al aprobarlo ves todos los comandos que puede correr.
Si después cambia cualquier archivo de su carpeta (el manifiesto o un script que llama; `.git` no cuenta), queda
apagado otra vez hasta que lo vuelvas a aprobar.

- En la app: ⌘P › «Plugin <nombre>» abre su ficha, con los comandos y los botones **Aprobar** / **Revocar**. Al
  arrancar, un aviso te dice si hay plugins esperando.
- En la terminal: `nictalope plugin approve <nombre>` (te muestra los comandos y pide confirmar).

Las aprobaciones (nombre → sha256 de la carpeta) se guardan en la carpeta de estado de nictalope
(`~/Library/Application Support/nictalope/plugins-approved.json` en macOS), solo legibles por tu usuario.

## Instalar, listar y quitar

```sh
nictalope plugin list                        # instalados y su estado
nictalope plugin add plugins/playwright      # desde una carpeta
nictalope plugin add https://github.com/tu/plugin-x   # desde git (git clone --depth 1)
nictalope plugin add <ruta|url> --yes        # sin preguntar (para scripts)
nictalope plugin approve <nombre>            # aprobar uno que copiaste a mano o que cambió
nictalope plugin revoke <nombre>             # apagarlo sin borrarlo
nictalope plugin remove <nombre>             # borrar su carpeta y su aprobación
```

`add` muestra el manifiesto y los comandos, pide confirmar por la entrada estándar, copia la carpeta (sin `.git` ni
enlaces simbólicos) a `plugins/<name>` y la deja aprobada. Si ya había uno con ese nombre, lo reemplaza.

## El manifiesto (`plugin.toml`)

```toml
name = "mi-plugin"          # obligatorio: minúsculas, números, - y _; igual al nombre de la carpeta
version = "0.1.0"           # opcional
description = "Qué hace"    # opcional, se muestra al aprobarlo
prompts = "prompts"         # opcional: carpeta de prompts (por defecto `prompts/`, si existe)

[[actions]]
title = "Mi plugin: correr algo"   # lo que ves en ⌘P (busca por aquí)
command = "npm run algo"           # corre en la carpeta del panel enfocado
open = "tab"                       # "tab" (por defecto), "right" o "down" (split)
confirm = false                    # true: pide confirmación mostrando el comando

[[mcp]]                            # mismos campos que en mcp.toml
name = "mi-servidor"
command = "npx"                    # o `url = "https://…"` para uno remoto (uno de los dos)
args = ["-y", "mi-servidor-mcp"]
env = { TOKEN = "secret:mi-token" }   # los secretos salen de la bóveda, como en mcp.toml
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
```

Un campo mal escrito o un valor que no existe da un error claro (con la línea), que ves en `nictalope plugin list`
y en la ficha del plugin en ⌘P. Un plugin con errores no aporta nada.

### Detalles

- **`{plugin}`** en un comando se reemplaza por la carpeta del plugin (entre comillas): así llamas a los scripts
  que trae (`command = "{plugin}/scripts/x.sh"`). En los servidores MCP también vale en `command` y `args`.
- **Variables** para eventos y segmentos: `NICTALOPE_PLUGIN` (nombre), `NICTALOPE_PLUGIN_DIR` (carpeta),
  `NICTALOPE_EVENT` (`stop`, `file_edit`, `permission` o `status`) y, en `file_edit`, `NICTALOPE_FILE`.
- **Eventos**: vienen de los hooks de Claude Code que nictalope agrega al abrirlo (`Stop`, `PostToolUse` con
  `file_path` y `PermissionRequest`). Corren en la carpeta del agente, cada uno en su hilo, sin bloquear la app ni
  la respuesta al agente; al pasarse del tiempo se corta el proceso entero. Como mucho corren 8 a la vez. Un evento
  `permission` solo avisa: no aprueba ni niega nada.
- **Segmentos**: corren en la carpeta del panel enfocado. Si el comando falla o no imprime nada, el segmento no se
  muestra.
- **MCP**: si en `mcp.toml` ya tienes un servidor con el mismo nombre, gana el tuyo. Los agentes que ya estaban
  abiertos no cambian; los que abras después reciben los servidores nuevos.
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

Para instalarlo: `nictalope plugin add plugins/playwright` desde la carpeta del repo.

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
