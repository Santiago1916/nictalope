# API para los agentes

Un proceso que corre **dentro de un panel de nictalope** (Claude Code, Codex, un script tuyo) puede manejar la
terminal: abrir paneles, escribir en ellos, leer lo que muestran, avisarte y ver qué hay abierto. La idea es la
misma de `kitty @`, `cmux` o `herdr`: un agente que lanza un servidor en otro panel y lee su salida, o que reparte
trabajo entre varios agentes.

![Un script abre un panel, le manda un comando y lee su pantalla](img/api.webp)

```sh
nictalope split [--right|--down] [--pane ID] [--cwd DIR] [--focus] [--json] [-- comando...]
nictalope send [--pane ID] [--enter] [--] TEXTO...
nictalope read-screen [--pane ID] [--lines N]
nictalope notify TÍTULO [CUERPO...]
nictalope list [--json]
nictalope task new TÍTULO... [--base RAMA] [--agent claude|codex|agy|opencode] [--prompt TEXTO]
nictalope task list [--all] [--json]
nictalope wait --pane ID [--timeout SEGUNDOS]
nictalope mcp
```

Sin `--pane`, el panel es **el que corre el comando** (cada panel tiene su id en `NICTALOPE_PANE_ID`, solo para
que lo leas: nictalope sabe qué panel pregunta por su token). Los ids salen de `nictalope split` y de
`nictalope list`.

Leer o escribir en un panel que no es el tuyo **viene apagado** (ver [Seguridad](#seguridad)), salvo en los paneles
que abriste tú con `nictalope split` (y los que abrieron ellos mientras sigan abiertos): esos cuentan como tuyos. No hay comando para cerrar paneles.

Todos aceptan `-h` o `--help`. Si `nictalope` no está en tu `PATH`, cada panel tiene la ruta del ejecutable en `NICTALOPE_BIN`:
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
- `--pane ID`: divide ese panel (vale aunque `read_other_panes` y `send_other_panes` estén apagados: abrir al lado no lee ni escribe en él).
- `--cwd DIR`: carpeta del panel nuevo (relativa a donde estás). Sin ella abre donde corres el comando, o en la
  carpeta del panel de `--pane`.
- Lo que va después de `--` (o desde el primer argumento que no sea opción) es el comando. Un solo argumento va tal cual al shell (`-- "make test | tee log"`);
  varios se juntan con comillas donde hagan falta. Los agentes (`claude`, `codex`, `agy`, `opencode`) reciben su puente de hooks y sus servidores MCP igual que desde el sidebar. Al terminar el comando queda un shell normal.
- Un panel retenido por el freno de gasto (`[budget]`) no puede abrir otro con un comando (sería abrir otro agente
  que sigue gastando): vuelve un error. Sin comando, un shell, sí.
- El panel nuevo hereda el perfil de cuenta del panel que se divide. El foco no se mueve, salvo con `--focus`.

### `send`: escribir en un panel

```sh
nictalope send --pane 5 --enter "npm test"          # lo pega y manda el Enter aparte (5: uno que abriste tú,
                                                    # o cualquiera con `send_other_panes = true`)
nictalope send --pane 5 "borrador sin enviar"       # solo lo pega
git diff | nictalope send --pane 5 --enter          # sin TEXTO, lo lee de la entrada estándar
nictalope send --pane 5 -- --help                   # `--` para texto que empieza con guion
```

El texto se pega como un pegado (con *bracketed paste* si el programa lo pide), así un agente lo recibe entero y
no línea por línea. Con `--enter`, el Enter sale un momento después y por separado, por la misma cola que usa la
difusión del sidebar: si fuera pegado, Claude Code lo tomaría como un salto de línea. El salto final de la entrada
estándar no cuenta; el Enter lo decide `--enter`. Si el texto parece traer un secreto y `[secrets] warn = true`,
nictalope lo retiene y pide confirmación en la ventana (con opción de mandarlo tapado).

Si el panel está retenido por el freno de gasto (`[budget]`, o esperando el costo del turno que acaba de terminar),
no se escribe nada en él: con `--enter` el texto va a su cola de nictalope (sale cuando subas el presupuesto o elijas
«Seguir») y el resultado es `{"queued": "..."}`; un pegado sin `--enter` o un Enter solo no se hacen y vuelven
como error (`nictalope send: el panel está sin presupuesto…`, código 1).

### `read-screen`: leer un panel

```sh
nictalope read-screen --pane 5             # la pantalla del panel
nictalope read-screen --pane 5 --lines 200 # las últimas 200 líneas, contando el historial
```

Devuelve texto plano, sin colores, sin los espacios del final de cada línea ni las líneas vacías del final (hasta
`100000` líneas o el `scrollback` del panel). Con `[secrets] mask = true` (de fábrica), las claves y tokens salen
tapados (`ghp_••••a1b2`), igual que en pantalla, para no mandarlos sin querer al modelo.

### `notify`: avisarte

```sh
nictalope notify "Tests" "los 128 pasan"
nictalope notify "Listo"
```

Una notificación del sistema y el mismo texto en un aviso flotante de la ventana (los dos sin caracteres de control y
con los secretos tapados). Con un solo argumento, la notificación lleva «nictalope» de título y tu texto de cuerpo.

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

### `task`: repartir trabajo en tareas

Un agente coordinador puede crear [tareas](FEATURES.md): cada una es un worktree con su rama y un agente que
arranca ahí, con `--prompt` como primer mensaje. Viene **apagado** (`[api] create_tasks = false`). Encendido, la
primera tarea que pide cada panel la confirma la persona en la app («Crear», «Crear y no volver a preguntar a este
panel» o «Rechazar»). Un panel de confianza puede crear hasta 5 tareas cada 10 minutos; después vuelve a preguntar.

`task new` responde enseguida `{"pending": "...", "request": N}`: el worktree se crea aparte (un checkout grande
tarda y no debe congelar la ventana). `task list` la muestra como `pending` hasta que existe, y entonces con su `id`,
su `pane` y su rama. `--base` tiene que ser un commit o una rama que exista y no puede empezar con `-`.

```sh
$ nictalope task new Arreglar el carrito vacío --agent codex --prompt "Corrige el total con la lista vacía y agrega el test"
{"pending": "creando la tarea: mira `nictalope task list` en un rato", "request": 1765300000}
$ nictalope task list
1765300000  Arreglar el carrito vacío  [working]  feat/arreglar-el-carrito-vacio  ·  panel 7  ·  +12 −3
```

El panel de la tarea cuenta como abierto por quien la pidió: puede leerlo (`read-screen --pane 7`) y escribirle
(`send --pane 7`) sin encender los permisos de otros paneles. `task list` muestra las tareas del repo del panel
(`--all`, todas), con su estado, su diff y su PR fusionado.

### `wait`: esperar a que un agente termine su turno

```sh
nictalope wait --pane 7 --timeout 1800   # imprime el estado final: waiting, done, idle, permission o not_started
nictalope read-screen --pane 7 --lines 60
```

Consulta `list` cada 1,5 s hasta que el agente pasa de `working` a otro estado (o pide permiso). Si en 20 s nunca
empezó a trabajar (el prompt no le llegó), imprime `not_started` y sale con `1`. También sale con `1` si se acaba
el tiempo.

### `mcp`: lo mismo como herramientas MCP

`nictalope mcp` es un servidor MCP por stdio con estas acciones como herramientas (`list_panes`, `read_screen`,
`send`, `split`, `notify`, `task_new`, `task_list` y `wait`). Corre dentro del panel, así que tiene su token y sus
mismos límites. Con `[api] mcp = true`, nictalope se lo pasa solo a cada Claude Code y Codex que abre; si no, se
agrega a mano en `mcp.toml`:

```toml
[[servers]]
name = "nictalope"
command = "nictalope"     # o la ruta de NICTALOPE_BIN
args = ["mcp"]
env_vars = ["NICTALOPE_HOOK_ADDR", "NICTALOPE_HOOK_TOKEN", "NICTALOPE_PANE_ID"]  # Codex
```

Codex arranca los servidores MCP con un entorno mínimo: `env_vars` le dice qué variables del panel pasar tal
cual (en la línea de comandos va solo el nombre, nunca el token).

La herramienta `wait` espera como mucho 45 s por llamada (Codex corta una herramienta a los 60 s): si el agente
sigue trabajando devuelve `{"status": "working", "again": true}` y hay que volver a llamarla con el mismo panel.
Si nunca empezó devuelve `{"status": "not_started"}`.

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
- Con un token que ya no vale (un panel de otra ejecución de nictalope, o ya cerrado): `nictalope no aceptó el pedido (¿el panel es de otra ejecución de nictalope, o de antes de actualizarla?)`.
- A otro panel con los permisos apagados: ``escribir en otro panel está apagado en el config ([api] send_other_panes = false)``.
- Si la app tarda más de 8 s en atender un pedido (la ventana dormida, la app ocupada), el pedido se descarta en vez
  de ejecutarse tarde, y el CLI dice que no respondió: reintentarlo no lo hace dos veces.
- Un pedido de más de 64 KiB (por ejemplo, `send` con un archivo enorme por la entrada estándar) se rechaza.

## Seguridad

- Va por el canal local de los hooks: TCP en `127.0.0.1` (nada escucha fuera de tu máquina).
- **Cada panel tiene su propio token** (`NICTALOPE_HOOK_TOKEN`, en su entorno), nuevo cada vez que se abre y que deja
  de valer al cerrarlo. nictalope sabe qué panel pregunta **por el token**: lo que diga el pedido no cuenta, así que
  `NICTALOPE_PANE_ID=5 nictalope send …` desde el panel 3 sigue siendo el panel 3. Los hooks de los agentes
  (`nictalope hook <Evento>`) también quedan atados a su panel por el token. Un pedido sin un token válido se corta
  sin respuesta.
- **Riesgo:** todo lo que corre en un panel hereda su token: también las herramientas que ejecuta un agente (un
  `npm install`, un script que bajó, un servidor MCP). Cualquiera de ellos puede usar la API como si fuera el panel.
  Por eso leer y escribir en **otros** paneles viene apagado: con eso apagado, un proceso del panel solo puede tocar
  su propio panel y los que abrió él con `nictalope split`. Enciéndelo solo si confías en lo que corre en tus
  paneles. (Un programa tuyo que ya corre fuera de nictalope con tu usuario puede leer el entorno de otros procesos
  tuyos; esto no te protege de él.)
- Desde *Ajustes › Privacidad* o en el config:

```toml
[api]
enabled = true                  # false = nictalope no atiende ningún pedido de la API
read_other_panes = false        # true = `read-screen --pane ID` de cualquier panel
send_other_panes = false        # true = `send --pane ID` a cualquier panel
create_tasks = false            # true = `nictalope task new` (la primera de cada panel se confirma en la app)
mcp = false                     # true = Claude y Codex reciben el servidor `nictalope mcp`
```

- Crear una tarea escribe en tu repo (un worktree y una rama) y abre un agente: por eso viene apagado y, aun
  encendido, cada panel pide permiso la primera vez.

- El canal no se deja tumbar: una línea de pedido tiene como mucho 64 KiB y 5 s para llegar entera, y se atienden
  hasta 64 conexiones a la vez (las demás se cierran enseguida). Un hook con un payload más grande (el contenido de
  un `Write` largo) llega con los textos largos recortados.
- **Al actualizar desde una versión con un token para toda la app:** los procesos que ya corrían con el token viejo
  dejan de poder hablar con nictalope (reciben «nictalope no aceptó el pedido»). Abre el panel de nuevo; los paneles
  restaurados al arrancar ya reciben su token nuevo.

## El protocolo

Por si quieres hablarle sin el CLI (desde Python, Node…): una conexión TCP a `NICTALOPE_HOOK_ADDR`, una línea JSON
de pedido y una línea JSON de respuesta.

```json
{"token": "<NICTALOPE_HOOK_TOKEN>", "cmd": "send", "target": 5, "text": "ls", "enter": true}
```

| `cmd`         | Campos (todos opcionales salvo `title`)                        | `result`                                         |
|---------------|----------------------------------------------------------------|--------------------------------------------------|
| `split`       | `target`, `down`, `cwd` (absoluta), `command`, `focus`         | `{"id": 5}`                                      |
| `send`        | `target`, `text`, `enter`                                      | `null` (o `{"pending": "..."}` si pide confirmar un secreto, o `{"queued": "..."}` si el panel está sin presupuesto) |
| `read-screen` | `target`, `lines`                                              | `{"text": "..."}`                                |
| `notify`      | `title`, `body`                                                | `null`                                           |
| `list`        | —                                                              | `{"panes": [...]}`                               |
| `task-new`    | `title`, `base`, `agent`, `prompt`                              | `{"pending": "...", "request": N}` (sigue en `task-list`) |
| `task-list`   | `all`                                                          | `{"tasks": [...]}`                               |

Respuesta: `{"ok": true, "result": ...}` o `{"ok": false, "error": "..."}`. El panel que pregunta es el dueño del
token (un campo `pane`, si lo mandas, se ignora); `target`, el panel sobre el que se actúa (sin él, el que pregunta).
La línea de pedido tiene como mucho 64 KiB.
