# API para los agentes

Un proceso que corre **dentro de un panel de nictalope** (Claude Code, Codex, un script tuyo) puede manejar la
terminal: abrir paneles, escribir en ellos, leer lo que muestran, avisarte y ver qué hay abierto. La idea es la
misma de `kitty @`, `cmux` o `herdr`: un agente que lanza un servidor en otro panel y lee su salida, o que reparte
trabajo entre varios agentes.

![Un script abre un panel, le manda un comando y lee su pantalla](img/api.png)

```sh
nictalope split [--right|--down] [--pane ID] [--cwd DIR] [--focus] [--json] [-- comando...]
nictalope send [--pane ID] [--enter] [--] TEXTO...
nictalope read-screen [--pane ID] [--lines N]
nictalope notify TÍTULO [CUERPO...]
nictalope list [--json]
```

Sin `--pane`, el panel es **el que corre el comando** (cada panel tiene su id en `NICTALOPE_PANE_ID`). Los ids
salen de `nictalope split` y de `nictalope list`.

Si `nictalope` no está en tu `PATH`, cada panel tiene la ruta del ejecutable en `NICTALOPE_BIN`:
`"$NICTALOPE_BIN" list`.

## Comandos

### `split`: abrir un panel

```sh
nictalope split                          # a la derecha, en la carpeta donde estás; imprime el id nuevo
nictalope split --down -- npm run dev    # debajo, corriendo el servidor
nictalope split --cwd ../api -- claude   # Claude Code en otra carpeta (con sus hooks, como desde el sidebar)
nictalope split --pane 3 --focus         # junto al panel 3, y el foco se va al nuevo
nictalope split --json                   # {"id":5}
```

- `--right` (por defecto) o `--down`.
- `--cwd DIR`: carpeta del panel nuevo (relativa a donde estás). Sin ella abre donde corres el comando, o en la
  carpeta del panel de `--pane`.
- Lo que va después de `--` es el comando. Un solo argumento va tal cual al shell (`-- "make test | tee log"`);
  varios se juntan con comillas donde hagan falta. Al terminar el comando queda un shell normal.
- El panel nuevo hereda el perfil de cuenta del panel que se divide. El foco no se mueve, salvo con `--focus`.

### `send`: escribir en un panel

```sh
nictalope send --pane 5 --enter "npm test"          # lo pega y manda el Enter aparte
nictalope send --pane 5 "borrador sin enviar"       # solo lo pega
git diff | nictalope send --pane 5 --enter          # sin TEXTO, lo lee de la entrada estándar
nictalope send --pane 5 -- --help                   # `--` para texto que empieza con guion
```

El texto se pega como un pegado (con *bracketed paste* si el programa lo pide), así un agente lo recibe entero y
no línea por línea. Con `--enter`, el Enter sale un momento después y por separado, por la misma cola que usa la
difusión del sidebar: si fuera pegado, Claude Code lo tomaría como un salto de línea. El salto final de la entrada
estándar no cuenta; el Enter lo decide `--enter`.

### `read-screen`: leer un panel

```sh
nictalope read-screen --pane 5             # la pantalla del panel
nictalope read-screen --pane 5 --lines 200 # las últimas 200 líneas, contando el historial
```

Devuelve texto plano, sin colores, sin los espacios del final de cada línea ni las líneas vacías del final.

### `notify`: avisarte

```sh
nictalope notify "Tests" "los 128 pasan"
nictalope notify "Listo"
```

Una notificación del sistema y el mismo texto en la barra de la app.

### `list`: qué hay abierto

```sh
$ nictalope list
ID  TAB  AGENTE  ESTADO   CARPETA        TÍTULO
*1  1    claude  working  ~/proyecto     Refactor del login
2   1    -       idle     ~/proyecto/web
```

`*` marca el panel que corre el comando. Con `--json` sale una lista:

```json
[
  {"id": 1, "tab": 1, "title": "Refactor del login", "cwd": "/Users/tu/proyecto", "agent": "claude",
   "status": "working", "focused": true, "caller": true}
]
```

`status` es `idle`, `working`, `done`, `waiting` o `permission` (el agente espera que apruebes algo). `agent` es
el agente detectado en el panel (`claude`, `codex`, `agy`, `opencode`…) o `null`.

## Ejemplo: un agente que prueba lo que hizo

```sh
#!/bin/sh
# Levanta el servidor en un panel nuevo, espera a que arranque y revisa su salida.
srv=$(nictalope split --down -- npm run dev)
for i in $(seq 1 30); do
  nictalope read-screen --pane "$srv" | grep -q "ready" && break
  sleep 1
done
nictalope read-screen --pane "$srv" --lines 40
nictalope notify "Servidor" "arrancó en el panel $srv"
```

Otro: abrir un segundo agente y darle una tarea.

```sh
rev=$(nictalope split -- claude)
sleep 8   # que Claude termine de arrancar
nictalope send --pane "$rev" --enter "Revisa el diff de esta rama y dime qué romperías"
```

## Salida y errores

- Código de salida `0` si salió bien, `1` si nictalope dijo que no (o la app no está), `2` si los argumentos no
  sirven. El motivo va a la salida de errores, en una línea: ``nictalope send: no hay un panel 9 (ver `nictalope list`)``.
- Fuera de un panel de nictalope: `esto se corre dentro de un panel de nictalope (falta NICTALOPE_HOOK_TOKEN en el entorno)`.

## Seguridad

- Va por el canal local de los hooks: TCP en `127.0.0.1` (nada escucha fuera de tu máquina), con un token nuevo en
  cada ejecución de nictalope.
- Solo los procesos de los paneles tienen el token (`NICTALOPE_HOOK_TOKEN`, en su entorno). Un pedido sin el token
  correcto se corta sin respuesta. Un programa que corre en un panel y hereda su entorno sí puede usar la API: es
  la misma confianza que ya le das al dejarlo correr en tu terminal.
- Leer la pantalla de otro panel y escribir en otro panel se pueden apagar en el config (siempre puedes hacerlo
  con el tuyo):

```toml
[api]
enabled = true                  # false = nictalope no atiende ningún pedido de la API
read_other_panes = true         # false = `read-screen --pane ID` solo del panel propio
send_other_panes = true         # false = `send --pane ID` solo al panel propio
```

## El protocolo

Por si quieres hablarle sin el CLI (desde Python, Node…): una conexión TCP a `NICTALOPE_HOOK_ADDR`, una línea JSON
de pedido y una línea JSON de respuesta.

```json
{"token": "<NICTALOPE_HOOK_TOKEN>", "pane": "<NICTALOPE_PANE_ID>", "cmd": "send", "target": 5, "text": "ls", "enter": true}
```

| `cmd`         | Campos (todos opcionales salvo `title`)                        | `result`                 |
|---------------|----------------------------------------------------------------|--------------------------|
| `split`       | `target`, `down`, `cwd` (absoluta), `command`, `focus`         | `{"id": 5}`              |
| `send`        | `target`, `text`, `enter`                                      | `null`                   |
| `read-screen` | `target`, `lines`                                              | `{"text": "..."}`        |
| `notify`      | `title`, `body`                                                | `null`                   |
| `list`        | —                                                              | `{"panes": [...]}`       |

Respuesta: `{"ok": true, "result": ...}` o `{"ok": false, "error": "..."}`. `pane` es el panel que pregunta;
`target`, el panel sobre el que se actúa (sin él, `pane`).
