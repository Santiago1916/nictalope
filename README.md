# nictalope

> *nictálope: que ve en la oscuridad.*

Terminal para macOS hecha en Rust, pensada para trabajar con agentes de IA (Claude Code, Codex, Antigravity `agy`, Gemini, opencode, aider…). Liviana, sin telemetría y configurable de punta a punta.

![nictalope con el tema verde fósforo](docs/img/nictalope-theme.png)

**English:** a lightweight, telemetry-free macOS terminal written in Rust (egui + alacritty_terminal), built around AI coding agents: a sidebar of agent sessions with live status, per-session token usage, and conversations that come back when you reopen the app. Issues and PRs in English or Spanish are welcome.

## Qué hace hoy (v0.1)

- **Terminal completa**: emulador de `alacritty_terminal`, colores ANSI/256/truecolor, scrollback, selección con doble y triple clic, pegado con bracketed paste, IME para teclas muertas (´ ¨ ñ).
- **Pestañas y splits** con divisores arrastrables.
- **Sidebar de agentes**: cada panel agrupado por proyecto, con estado *Working / Waiting / Done*, búsqueda y filtros. El punto de estado late mientras el agente trabaja.
- **Detección de agentes**: reconoce `claude`, `codex`, `agy`, `gemini`, `opencode`, `aider`, `cursor-agent` y `copilot` aunque corran bajo node/bun/python.
- **Tokens por sesión** (Claude Code): contexto actual, total de la conversación y modelo, leídos de forma incremental y sin duplicados desde `~/.claude/projects`.
- **Las conversaciones no se pierden**: al lanzar `claude`, nictalope le asigna un `--session-id`. Al cerrar guarda pestañas, splits y carpetas, y al reabrir retoma cada conversación con `claude --resume <id>`.
- **Notificación de macOS** cuando un agente termina y la ventana no está al frente.
- **Temas incluidos** con selector en vivo (sidebar o ⌘⌥T): nictalope (verde fósforo, por defecto), grafito, tokyo-night, catppuccin-mocha, gruvbox-dark, dracula, nord y github-light.
- **Config en TOML con recarga en caliente** (`~/.config/nictalope/config.toml`): fuente, colores, atajos, animaciones y lanzadores. Si guardas un error, se queda la config anterior y el error aparece en la barra de estado.

## Instalar

Requiere macOS en Apple Silicon y Rust estable.

```bash
git clone https://github.com/Santiago1916/nictalope.git
```

```bash
cd nictalope && cargo build --release
```

```bash
./target/release/nictalope
```

## Atajos por defecto

| Acción | Atajo |
|---|---|
| Nueva pestaña | ⌘T |
| Nueva pestaña con Claude Code | ⌘⇧T |
| Dividir a la derecha / abajo | ⌘D / ⌘⇧D |
| Cerrar panel | ⌘W |
| Panel siguiente / anterior | ⌘⌥→ / ⌘⌥← (o ⌘] / ⌘[) |
| Pestaña siguiente / anterior | ⌃Tab / ⌃⇧Tab |
| Ir a la pestaña 1–9 | ⌘1 … ⌘9 |
| Mostrar u ocultar sidebar | ⌘B |
| Siguiente tema | ⌘⌥T |
| Tamaño de fuente | ⌘= / ⌘- / ⌘0 |
| Limpiar pantalla e historial | ⌘K |
| Abrir la config | ⌘, |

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

## Privacidad

nictalope no hace ninguna llamada de red. Toda la información de procesos y tokens se lee en local (`ps`, `lsof` y los transcripts de los agentes en tu disco).

## Estado y hoja de ruta

Es un proyecto joven. [ROADMAP.md](ROADMAP.md) tiene lo que viene: cambio rápido de cuenta de GitHub, panel de métricas, paleta de comandos y workflows como Warp, validación en navegador con Playwright, hooks de Claude Code para un estado exacto y un daemon para que los agentes sobrevivan al cierre de la ventana. La arquitectura está en [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Contribuir

Lee [CONTRIBUTING.md](CONTRIBUTING.md). Licencia [MIT](LICENSE).
