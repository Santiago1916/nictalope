# Configuración

**Español** · [English](CONFIG.en.md) · [← README](../README.md)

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
codex_home = "~/.codex-trabajo"           # opcional: otra cuenta de Codex (CODEX_HOME)
paths = ["~/Documents/Working"]
```

«Nueva sesión» pregunta con qué perfil abrir y las carpetas de `paths` lo eligen solas, aislando `CLAUDE_CONFIG_DIR`, el token de `gh` y la identidad de git por panel sin tocar la cuenta global del sistema.

Cada perfil recuerda la última cuota de 5 h y 7 días que vio en sus paneles (`profile_quotas.json` en la carpeta de datos), y «Nueva sesión» la muestra junto a su nombre, en naranja desde el 80 %. Clic derecho en una tarjeta › **Abrir con otro perfil** abre la misma carpeta y el mismo agente con otra cuenta, en una sesión nueva: la conversación no se pasa, porque su transcript vive con la cuenta.

## Commit, push y PR desde la revisión

```toml
[review]
ship = true         # botón «Commit…» en la revisión (⌘⇧R) y ⌘P › «Commit, push y PR…»
pr_draft = false    # los PR nuevos nacen en borrador
```

Los comandos (`git add`, `git commit -- <archivos>`, `git push` y `gh pr create`) se muestran antes de correr y usan la identidad de git y el token de `gh` del perfil del panel. El commit lleva solo los archivos marcados; lo que ya tuvieras en el *stage* de otros archivos queda como estaba. Sin `gh` no aparece la opción del PR, y sin remoto solo se hace commit.

## Tareas

```toml
[tasks]
enabled = true
branch_prefix = "feat/"         # rama: feat/<nombre>, o feat/<n.º>-<título> desde un issue
dir = ""                        # vacío: <repo>-tareas al lado del repo; si no, <dir>/<repo>
agent = "claude"                # el agente con que nace cada tarea (si está instalado)
copy = [".env", ".env.local"]   # archivos ignorados que se copian del repo al worktree nuevo
watch_merged = true             # preguntarle a GitHub (`gh pr view`) si el PR de cada tarea se fusionó
```

Las tareas se guardan en `tasks.json` (carpeta de datos, permisos `0600`). Un panel que trabaja dentro de la carpeta de una tarea es su panel, así que al restaurar la sesión vuelve a quedar enlazado. `copy` solo acepta rutas relativas dentro del repo y nunca pisa un archivo que ya esté en el worktree. Para los issues y el PR fusionado se usa `gh` con la cuenta del perfil de la carpeta de la tarea; sin `gh`, las tareas se crean desde un nombre y se archivan a mano.

## Disparadores

Trabajo que llega solo y queda como **propuesta** en el sidebar («Llegó trabajo»): con «Crear tarea…» se abre «Nueva tarea» ya rellena y la confirmas tú. Nunca arranca un agente por su cuenta.

```toml
[triggers]
enabled = false
poll_mins = 10                  # cada cuánto se miran los issues
ci_failed = true                # proponer mandarle al agente los checks en rojo del PR de su tarea
webhook_port = 0                # 0 = sin webhook; si no, POST http://127.0.0.1:<puerto>/task
webhook_token = "secret:webhook-nictalope"   # Authorization: Bearer <token>, 16 caracteres o más

[[triggers.issues]]
repo = "~/src/tienda"
label = "agente"
```

- **Issues:** cada `poll_mins`, `gh issue list --label` en cada repo de `[[triggers.issues]]` (con la cuenta del perfil de esa carpeta). La primera vuelta solo anota los que ya están: se proponen los que lleguen después.
- **CI en rojo:** si el PR de una tarea se pone en rojo, la propuesta abre «Del PR…» para mandarle los checks a su agente.
- **Webhook local:** escucha solo en `127.0.0.1`. Un `POST /task` con `{"title": "…", "body": "…", "repo": "tienda"}` y el token propone una tarea (`body` va como primer prompt; `repo` es el nombre o la ruta de un repo vigilado o con tareas). Para Slack o Sentry, un reenvío que corra en tu máquina. Cuerpo de 64 KiB como mucho y 20 propuestas esperando a la vez.

```sh
curl -X POST http://127.0.0.1:7690/task -H "Authorization: Bearer $TOKEN" \
  -d '{"title":"Sentry: TypeError en checkout","body":"at checkout.js:42","repo":"tienda"}'
```

## Avisos al celular

```toml
[integrations.push]
enabled = false
url = ""            # p. ej. "https://ntfy.sh/mi-tema-secreto-123"
click = false       # true = tocar el aviso abre el remoto ([remote])
```

Con `click = true` y el remoto encendido por LAN o Tailscale, el aviso lleva un enlace a su página: eso le manda al servicio de avisos la IP y el puerto del remoto (nunca el token). Por eso viene apagado.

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

![Sección Claves del panel de ajustes con claves de prueba, dónde se usan y una que falta](img/settings-vault.webp)

> **Importante:** un agente puede leer las variables de su entorno y enviarlas a su proveedor; usa tokens acotados y revocables. En macOS, elige «Permitir siempre» cuando el llavero pida permiso tras instalar o actualizar.

## Integración con cauce

Si un repo usa [cauce](https://github.com/ingeniomaps/cauce) (planificación verificable para agentes), nictalope lo detecta en `ops/`, en la raíz o en un repo hermano `<repo>-ops`:
- **Sidebar y barra de estado:** muestra **◆ cauce** con decisiones humanas pendientes, ideas del inbox, recurrentes vencidos y la tarea tomada por cada agente.
- **Acciones (siempre con confirmación):** lanzar `/onboard`, `/flow` o `/autobuild`; **tomar** o **soltar** una tarea; **abrir su worktree**; o **Cerrar…**, que valida y ejecuta `ops done` con su formulario de evidencia (`tests` precargado por criterio `CN → ` y último `commit` de `task/<tarea>`).

![Formulario para cerrar una tarea de cauce con su evidencia](img/cauce-done.webp)

Refresca con los comandos `--json` de su CLI cada 30 s en segundo plano (requiere Node.js; `[integrations.cauce] enabled = false` lo apaga).
