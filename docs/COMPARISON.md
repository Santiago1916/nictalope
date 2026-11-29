# nictalope frente a otras terminales (noviembre de 2026)

nictalope se verificó leyendo su código de `develop` el 2026-11-29 (tras `v0.3.0`). Las celdas de las demás terminales salen de su documentación oficial, consultada el 2026-11-28 y el 2026-11-29; lo que no se pudo comprobar ahí queda como `?`. ¿Ves algo mal? Abre un issue.

**Leyenda:** ✓ sí · ~ parcial · ✗ no · ? sin verificar · — no aplica (herdr es una TUI).

| Función | nictalope | Warp | Ghostty | iTerm2 | WezTerm | Kitty | Alacritty | Wave | Tabby | cmux | herdr |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Render por GPU | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ~ | ✓ | — |
| Ligaduras | ✗ | ✓ | ✓ | ✓ | ✓ | ✓ | ✗ | ? | ✓ | ✓ | — |
| Emoji a color | ~ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | — |
| Imágenes (kitty / sixel) | ✗ | ✓ | ✓ | ✓ | ✓ | ✓ | ✗ | ? | ? | ✓ | ? |
| Protocolo de teclado kitty | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? | ? | ✓ | ? |
| Mouse reporting (SGR) | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? |
| IME y teclas muertas | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | — |
| Pestañas y splits | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ | ✓ | ✓ | ✓ |
| Detach/attach (procesos vivos sin UI) | ✗ | ✗ | ✗ | ~ | ✓ | ✗ | ✗ | ~ | ✗ | ~ | ✓ |
| Restaurar layout y cwd | ✓ | ✓ | ✓ | ✓ | ~ | ~ | ✗ | ✓ | ✓ | ✓ | ✓ |
| Retomar la conversación del agente | ✓ | ? | ✗ | ? | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ | ✓ |
| Búsqueda en el historial | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ? |
| Hiperenlaces OSC 8 y rutas clicables | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? |
| Marcas de prompt OSC 133 | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ✗ | ? | ? | ✓ | ? |
| Paleta de comandos | ✓ (⌃Espacio / ⌘P) | ✓ | ✓ | ~ | ✓ | ✓ | ✗ | ✓ | ? | ✓ | ✗ |
| Workflows / snippets | ✓ (con parámetros, tuyos y del repo) | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ~ | ? | ~ |
| Panel de estado de agentes | ✓ | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ~ | ✓ | ✓ |
| Estado exacto por hooks | ✓ (Claude, Codex, agy, opencode) | ✓ | ~ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ | ✓ |
| Tokens por sesión de agente | ✓ (Claude) | ~ | ✗ | ? | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| Perfiles de cuenta (Claude + GitHub + git) | ✓ | ✗ | ✗ | ~ (perfiles de terminal) | ~ | ~ | ✗ | ~ | ~ | ✗ | ✗ |
| Notificación al terminar | ✓ | ✓ | ~ | ✓ | ~ | ~ | ✗ | ~ | ? | ✓ | ✓ |
| Notificaciones OSC 9/99/777 | ✗ | ? | ✓ | ~ | ✓ | ✓ | ✗ | ? | ? | ✓ | ? |
| Quick terminal con hotkey | ✓ (salvo Wayland) | ✓ | ✓ | ✓ | ✗ | ✓ | ✗ | ✗ | ✓ | ? | ✗ |
| Temas con vista previa | ✓ (en vivo) | ✓ | ~ | ✓ | ~ | ✓ | ~ | ✓ | ✓ | ~ | ✓ |
| Config con recarga en caliente | ✓ | ~ | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ | ✓ |
| Mascotas que reaccionan a los agentes | ✓ (13 y propias) | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| Confirmar pegado de varias líneas | ✓ | ? | ✓ | ✓ | ✗ | ~ | ✗ | ? | ✓ | ? | ? |
| Transparencia y blur | ✓ (blur en macOS) | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | — |
| Sin cuenta ni nube | ✓ | ✗ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ |
| Sin telemetría | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ✓ | ✗ | ? | ✗ | ? |
| Subrayado ondulado y de color (undercurl) | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? | ? | ✓ | — |
| Lector de pantalla (texto de la grilla) | ✓ (AccessKit) | ~ | ~ | ✓ | ✗ | ✗ | ✗ | ? | ~ | ? | — |
| Ajustes en la interfaz (diseños, distribuciones y vista previa) | ✓ | ✓ | ✗ | ~ | ✗ | ✗ | ✗ | ~ | ~ | ~ | ✗ |
| Rama, PR con CI, puertos y costo por panel | ✓ | ~ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ~ | ~ |
| Tapar secretos en pantalla | ✓ | ~ | ✗ | ? | ✗ | ✗ | ✗ | ? | ? | ? | ? |
| Bóveda de claves en el llavero | ✓ | ~ | ✗ | ✓ | ✗ | ✗ | ✗ | ? | ~ | ? | ? |
| Plugins o extensiones | ✓ (declarativos, aprobados por hash) | ? | ✗ | ✓ | ✓ | ✓ | ✗ | ? | ✓ | ~ | ✓ |
| Modo despierto y activadores programados | ✓ | ~ (agentes en la nube) | ✗ | ? | ✗ | ✗ | ✗ | ? | ? | ? | ? |
| API o scripting | ✓ (`nictalope split/send/read-screen/notify/list`, token por panel) | ~ | ~ | ✓ | ✓ | ✓ | ~ | ✓ | ✓ | ✓ | ✓ |

## Lo que nictalope ya tiene y las demás no

- **Tokens, cuotas y costo por rama:** contexto (con aviso y `/compact` en un clic), total, modelo y cuotas reales de 5 h y 7 días en el sidebar y la barra de estado, más el **costo acumulado de la rama** en cada tarjeta junto a su PR, su CI y sus puertos.
- **Perfiles de cuenta y bóveda local:** cada perfil junta Claude (`CLAUDE_CONFIG_DIR`), GitHub (`gh`) y la identidad de git por panel o carpeta sin tocar la cuenta global, y **Ajustes › Claves** guarda secretos en el llavero del sistema (`secret:nombre` en `mcp.toml` y perfiles) mostrando dónde se usa cada uno y cuál falta.
- **Vigilancia, permisos y seguridad por panel:** bandeja para aprobar permisos desde el sidebar (Claude, Codex, opencode y `agy` por OSC 7501 contrastado contra la pantalla), detector y recuperación de **agente atascado**, **guardia de secretos** que tapa API keys en la grilla, en `read-screen`, en lectores de pantalla y en notificaciones y avisa antes de copiarlas, pegarlas o mandarlas a un agente, **grabadora de vuelo** (línea de tiempo de turnos y herramientas), choques entre agentes que tocan el mismo archivo, y API local con **token secreto por panel** (leer o escribir en otros paneles viene apagado).
- **Trabajo desatendido sin nube:** **modo despierto** (`☕`, automático mientras trabaja un agente o se acerca un disparo, con IOKit, Win32 o `systemd-inhibit`) y **activadores programados** (`[[schedule]]` y vista Horario de 24 h para abrir ventanas de uso de 5 h o mandar mensajes a una hora).
- **Contexto visual y extensión segura:** **vista previa de imágenes pegadas** (miniatura sobre `[Image #1]` al pegar o soltar), revisión de diffs con comentarios por línea, nictalope como IDE de Claude Code, varios intentos en worktrees para comparar, y **plugins declarativos** aprobados por huella SHA-256 con acciones, MCP, prompts al agente y **salidas vigiladas** (`[[outputs]]`, como abrir los diagramas HTML de Archify cuando terminan; incluye Playwright y Archify).
- **Ajustes en vivo y mascotas:** panel de Ajustes con 8 diseños, 8 **distribuciones de ventana**, transparencia, privacidad, claves, horario y plugins que edita `config.toml` sin borrar comentarios; **13 mascotas** en pixel art con voz propia (más las dibujadas por el usuario) y sugerencias de un clic.
- **El conjunto:** GUI nativa en Rust (macOS, Linux y Windows), MIT, sin cuenta ni telemetría, con AccessKit y sidebar de agentes. cmux tiene sidebar pero es solo macOS, GPL y usa Sentry; herdr es una TUI; Warp exige login para su IA y sus agentes programados corren en su nube.

**Compartido, no exclusivo:** el sidebar de agentes y retomar conversaciones (cmux, herdr, iTerm2 3.7, Warp), el estado exacto por hooks (cmux, herdr, iTerm2, Warp), el selector de temas (Kitty, Ghostty, Warp), la confirmación de pegado (Ghostty, iTerm2, Tabby), ocultar secretos (Warp), el llavero integrado (iTerm2) y los plugins (Kitty, WezTerm, iTerm2, Tabby, herdr).

## Lo que nos falta, por valor

1. **Detach/attach (daemon dueño de los PTY):** un daemon (p. ej. con `launchd` en macOS) para cerrar la ventana y volver sin perder procesos. Hoy al cerrar se restauran el layout, la carpeta y la conversación con `claude --resume`, pero los procesos mueren. Modelos: herdr y WezTerm. *(alta)*
2. **Imágenes en la grilla (kitty / sixel):** protocolo gráfico de kitty y sixel para ver en la grilla capturas y gráficos que imprimen los programas y los agentes (hoy solo hay miniatura al pegar o soltar una imagen sobre `[Image #1]`). *(alta)*
3. **Ligaduras y emoji a color:** el texto de la grilla sale de las fuentes de egui, sin shaping (las ligaduras no se arman) y con emoji monocromos. *(alta)*
4. **Checkpoints por turno, verificación al cerrar turno y freno de gasto por sesión:** guardar un punto de vuelta en cada turno, correr una verificación automática cuando el agente termina y frenar la sesión al llegar a un tope de gasto (hoy hay detector de atasco y aviso de contexto, pero no presupuesto con corte ni snapshots por turno). *(media)*
5. **Costo por PR:** sumar lo gastado en todas las sesiones, ramas y worktrees de un mismo PR; hoy la tarjeta muestra el costo por rama. *(baja-media)*
6. **Tokens por sesión fuera de Claude:** Codex, `agy` y opencode tienen estado exacto, archivos tocados y permisos, pero no su consumo de tokens. *(media)*
7. **Avisos OSC 9 / 99 / 777:** los programas que notifican al escritorio con esas secuencias (como en Ghostty, Kitty, WezTerm o cmux) hoy se pierden. Es el arreglo más barato de la lista. *(baja)*
8. **Quick terminal en Wayland:** Wayland no permite atajos globales directos a las apps; habría que pasar por el portal `GlobalShortcuts`. *(media)*

Está priorizado en [ROADMAP.md](../ROADMAP.md).

## Fuentes

- **cmux:** https://github.com/manaflow-ai/cmux, https://cmux.com/
- **herdr:** https://herdr.dev/tui/docs/agents/, https://herdr.dev/
- **Warp:** https://www.warp.dev/blog/warp-is-now-open-source, https://docs.warp.dev/agents/cli-agents/overview/, https://docs.warp.dev/
- **Ghostty:** https://ghostty.org/docs/install/release-notes/1-4-0, https://ghostty.org/docs/config/reference
- **iTerm2:** https://iterm2.com/features.html, https://iterm2.com/documentation-session-status.html, https://iterm2.com/claude-code-integration.html
- **Kitty:** https://sw.kovidgoyal.net/kitty/graphics-protocol/, https://sw.kovidgoyal.net/kitty/keyboard-protocol/, https://sw.kovidgoyal.net/kitty/conf/
- **WezTerm:** https://wezterm.org/multiplexing.html, https://wezterm.org/config/lua/config/index.html
- **Alacritty:** https://github.com/alacritty/alacritty/blob/master/CHANGELOG.md, https://alacritty.org/config-alacritty.html
- **Wave:** https://docs.waveterm.dev/telemetry, https://docs.waveterm.dev/
- **Tabby:** https://github.com/Eugeny/tabby
- **OSC 7501:** https://pkg.go.dev/github.com/wolfeidau/osc7501
