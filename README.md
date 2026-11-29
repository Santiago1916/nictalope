# nictalope

[![CI](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml/badge.svg)](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml) [![Licencia MIT](https://img.shields.io/badge/licencia-MIT-4ade80)](LICENSE) ![macOS](https://img.shields.io/badge/macOS-Apple%20Silicon-131313)

> *nictálope: que ve en la oscuridad.*

Terminal para macOS hecha en Rust, pensada para trabajar con agentes de IA (Claude Code, Codex, Antigravity `agy`, Gemini, opencode, aider…). Liviana, sin telemetría y configurable de punta a punta.

![nictalope con su tema por defecto](docs/img/nictalope-theme.png)

![Bienvenida: elige tema y mascota](docs/img/welcome.png)

**English:** a lightweight, telemetry-free macOS terminal written in Rust (egui + alacritty_terminal), built around AI coding agents: a sidebar of agent sessions with live status, per-session token usage, and conversations that come back when you reopen the app. Issues and PRs in English or Spanish are welcome.

## Qué hace hoy (v0.1)

- **Terminal completa**: emulador de `alacritty_terminal`, colores ANSI/256/truecolor, scrollback, selección con doble y triple clic, pegado con bracketed paste, IME para teclas muertas (´ ¨ ñ).
- **Pestañas y splits** con divisores arrastrables.
- **Sidebar de agentes**: cada panel agrupado por proyecto, con estado *Working / Waiting / Done*, búsqueda y filtros. El punto de estado late mientras el agente trabaja.
- **Detección de agentes**: reconoce `claude`, `codex`, `agy`, `gemini`, `opencode`, `aider`, `cursor-agent` y `copilot` aunque corran bajo node/bun/python.
- **Tokens por sesión** (Claude Code): contexto actual, total de la conversación y modelo, leídos de forma incremental y sin duplicados desde `~/.claude/projects`.
- **Las conversaciones no se pierden**: al lanzar `claude`, nictalope le asigna un `--session-id`. Al cerrar guarda pestañas, splits y carpetas, y al reabrir retoma cada conversación con `claude --resume <id>`.
- **Notificación de macOS** cuando un agente termina y la ventana no está al frente.
- **Temas incluidos** con selector en vivo (sidebar o ⌘⌥T): nictalope (negro minimalista con acento verde, por defecto), grafito, tokyo-night, catppuccin-mocha, gruvbox-dark, dracula, nord y github-light.
- **Varias sesiones y varias cuentas**: abre tantas sesiones de Claude (o Codex, agy…) como quieras, cada una en su pestaña o split. Con **perfiles**, cada panel usa su propia cuenta de Claude (`CLAUDE_CONFIG_DIR`), su cuenta de GitHub (token de `gh` solo en ese panel) y su identidad de git, elegidos al abrir la sesión o según la carpeta. La cuenta global del sistema no se toca.
- **Mascotas en pixel art** que reaccionan a tus agentes: duermen si no pasa nada, caminan mientras uno trabaja, preguntan cuando uno te espera y celebran cuando termina. Al hacer clic te cuentan cómo van tus sesiones. Trae búho, gato, zorro, fantasma y robot, y puedes dibujar las tuyas en `[[pet.custom]]`.
- **Amigable desde el primer minuto**: bienvenida para elegir tema y mascota, tarjetas de «prueba esto» con un botón para aplicarlo, y vista previa en vivo de los temas al pasar el mouse.
- **Aviso de nuevas versiones** con los pasos para actualizar (se apaga con `[updates] check = false`).
- **Seguridad local**: confirmación al pegar varias líneas, control del portapapeles (OSC 52) y archivos de estado privados. Ver [SECURITY.md](SECURITY.md).
- **Config en TOML con recarga en caliente** (`~/.config/nictalope/config.toml`): fuente, colores, atajos, animaciones y lanzadores. Si guardas un error, se queda la config anterior y el error aparece en la barra de estado.

## Instalar

Requiere macOS en Apple Silicon y Rust estable.

```bash
git clone https://github.com/Santiago1916/nictalope.git
```

```bash
cd nictalope && ./scripts/install.sh
```

Compila, arma `nictalope.app` con su ícono y la instala en `~/Applications`. Ábrela desde Spotlight o Launchpad; para dejarla en el Dock: clic derecho en el ícono › Opciones › Mantener en el Dock. Para actualizar, el mismo comando después de `git pull`.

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

## Privacidad

Sin telemetría. La única llamada de red es el aviso de versiones (opcional). Toda la información de procesos y tokens se lee en local (`ps`, `lsof` y los transcripts de los agentes en tu disco).

## Estado y hoja de ruta

Es un proyecto joven. [ROADMAP.md](ROADMAP.md) tiene lo que viene: cambio rápido de cuenta de GitHub, panel de métricas, paleta de comandos y workflows como Warp, validación en navegador con Playwright, hooks de Claude Code para un estado exacto y un daemon para que los agentes sobrevivan al cierre de la ventana. La arquitectura está en [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## ¿En qué se diferencia?

[docs/COMPARISON.md](docs/COMPARISON.md) la compara función por función con Warp, Ghostty, iTerm2, WezTerm, Kitty, Alacritty, Wave, Tabby, cmux y herdr.

## Contribuir

- [CONTRIBUTING.md](CONTRIBUTING.md): flujo y reglas de commits (Conventional Commits).
- [Principios del proyecto](docs/PRINCIPLES.md).
- [Código de conducta](CODE_OF_CONDUCT.md).
- [Seguridad](SECURITY.md).
- [CHANGELOG](CHANGELOG.md).

Licencia [MIT](LICENSE).
