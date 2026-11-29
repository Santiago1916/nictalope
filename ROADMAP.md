# Hoja de ruta

Ordenada por valor. La dificultad es una estimación: baja, media o alta.

## Próximo (v0.2)

- **Paleta de comandos (⌘P) y workflows guardados**, como Warp: buscar acciones, temas, lanzadores y comandos frecuentes; workflows con parámetros en `~/.config/nictalope/workflows/*.toml`. *Media.*
- **Cambio rápido de cuenta de GitHub**: un chip en la barra de estado con la cuenta activa (`gh auth status --json hosts`), cambio con `gh auth switch`, e identidad por carpeta (`[[github.identity]] path = "~/Private" user = "..."`) que le pasa `GH_TOKEN` solo a los paneles de esa carpeta, sin tocar la cuenta global. Ojo: si `GITHUB_TOKEN` está en el entorno, `gh auth switch` no tiene efecto. *Baja-media.*
- **Panel de métricas**: tokens por día, proyecto, modelo y agente, con las ventanas de 5 h y de 7 días. Indexador incremental sobre los JSONL de `~/.claude/projects` (y `~/.codex/sessions`) en SQLite, deduplicando por `message.id + requestId`. *Media.*
- **Hooks de Claude Code para un estado exacto**: `SessionStart`, `UserPromptSubmit`, `Notification` y `Stop` llaman a `nictalope hook` por un socket Unix, con `NICTALOPE_PANE_ID` en el entorno de cada panel. Así se sabe working, waiting o blocked sin heurística. La instalación pide confirmación y hace backup. *Media.*
- **Costo en dólares y límites** con el JSON del `statusLine` de Claude Code (`cost.total_cost_usd`, `rate_limits.five_hour`, `rate_limits.seven_day`). *Baja.*
- **Validación en navegador**: un panel o lanzador de Playwright (`npx playwright test --ui`, `playwright codegen`), previsualización del dev server del panel, y un lanzador de Claude con el MCP de Playwright para que el agente valide en el navegador. *Media.*
- **Notificaciones OSC 9/99/777** de cualquier CLI, más un panel «Te necesitan» que salte al último agente que espera. *Baja.*

## Después

- **Renderer**: copiar solo las filas dañadas bajo el lock (`term.damage()`), un `LayoutJob` por fila cacheado, fondos fusionados y box-drawing dibujado como primitivas. *Media.*
- **Mouse reporting** (SGR) y **protocolo de teclado kitty**. *Media.*
- **Worktree por agente**: un lanzador que crea la rama y el worktree, corre el script de setup y limpia los huérfanos. *Media.*
- **Sidebar con rama git, PR y puertos** escuchando por proyecto. *Media.*
- **Importar temas** de Ghostty, Alacritty o iTerm2, con sync claro u oscuro según el sistema. *Baja-media.*
- **API por socket** (`nictalope split`, `nictalope notify`, `nictalope read-screen`) para que los agentes manejen la terminal. *Media.*
- **Daemon `nictalope-d`** dueño de los PTY, para que cualquier agente (no solo Claude) siga vivo al cerrar la ventana, arrancado por launchd. *Alta.* Mientras tanto, Claude Code ya ofrece `claude --bg`, `claude agents` y `claude attach`.
- **.app firmada** con Info.plist (`NSAppSleepDisabled`), icono e instalación en `~/Applications`. *Baja.*
- **Memoria**: hoy el heap propio ronda 20 MB; el resto es la superficie Retina de la ventana. Medir `phys_footprint` y bajarlo. *Media.*

## Hecho en v0.1

Emulador, pestañas y splits, sidebar de agentes con estados animados, detección de agentes, tokens por sesión, restauración con `claude --resume`, temas con selector en vivo, config en TOML con recarga en caliente, notificaciones de macOS y atajos aptos para teclado español.
