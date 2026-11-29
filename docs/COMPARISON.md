# nictalope frente a otras terminales (noviembre de 2026)

nictalope se verificó leyendo su código de `develop` el 2026-11-29. Las celdas de Warp, Ghostty, iTerm2, cmux, herdr, Wave y Tabby salen de su documentación, consultada el 2026-11-28. Las de WezTerm, Kitty y Alacritty salen de documentación conocida y no se re-verificaron ese día. ¿Ves algo mal? Abre un issue.

**Leyenda:** ✓ sí · ~ parcial · ✗ no · ? sin verificar · — no aplica (herdr es una TUI).

| Función | nictalope | Warp | Ghostty | iTerm2 | WezTerm | Kitty | Alacritty | Wave | Tabby | cmux | herdr |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Render por GPU | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ~ | ✓ | — |
| Ligaduras | ✗ | ? | ✓ | ✓ | ✓ | ✓ | ✗ | ? | ✓ | ✓ | — |
| Emoji a color | ~ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | — |
| Imágenes (kitty / sixel) | ✗ | ✓ | ✓ | ✓ | ✓ | ✓ | ✗ | ? | ? | ✓ | ? |
| Protocolo de teclado kitty | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? | ? | ✓ | ? |
| Mouse reporting (SGR) | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? |
| IME y teclas muertas | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | — |
| Pestañas y splits | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ | ✓ | ✓ | ✓ |
| Detach/attach (procesos vivos sin UI) | ✗ | ✗ | ✗ | ~ | ✓ | ✗ | ✗ | ~ | ✗ | ~ | ✓ |
| Restaurar layout y cwd | ✓ | ✓ | ✓ | ✓ | ~ | ~ | ✗ | ✓ | ✓ | ✓ | ✓ |
| Retomar la conversación del agente | ✓ | ? | ✗ | ? | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ | ✓ |
| Búsqueda en el historial | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ | ? | ✓ | ✓ | ? |
| Hiperenlaces OSC 8 y rutas clicables | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? |
| Marcas de prompt OSC 133 | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ✗ | ? | ? | ✓ | ? |
| Paleta de comandos | ✓ (⌘P) | ✓ | ✓ | ~ | ✓ | ? | ✗ | ? | ? | ? | ✗ |
| Workflows / snippets | ✓ (con parámetros, tuyos y del repo) | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ~ | ? | ~ |
| Panel de estado de agentes | ✓ | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ~ | ✓ | ✓ |
| Estado exacto por hooks | ✓ (Claude, Codex, agy, opencode) | ✓ | ~ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ | ✓ |
| Tokens por sesión de agente | ✓ (Claude) | ~ | ✗ | ? | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| Perfiles de cuenta (Claude + GitHub + git) | ✓ | ✗ | ✗ | ~ (perfiles de terminal) | ~ | ~ | ✗ | ~ | ~ | ✗ | ✗ |
| Notificación al terminar | ✓ | ✓ | ~ | ✓ | ~ | ~ | ✗ | ? | ? | ✓ | ✓ |
| Notificaciones OSC 9/99/777 | ✗ | ? | ✓ | ~ | ✓ | ✓ | ✗ | ? | ? | ✓ | ? |
| Quick terminal con hotkey | ✓ (salvo Wayland) | ✓ | ✓ | ✓ | ✗ | ✓ | ✗ | ✗ | ✓ | ? | ✗ |
| Temas con vista previa | ✓ (en vivo) | ✓ | ~ | ✓ | ~ | ✓ | ~ | ✓ | ✓ | ~ | ✓ |
| Config con recarga en caliente | ✓ | ~ | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ | ✓ |
| Mascotas que reaccionan a los agentes | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| Confirmar pegado de varias líneas | ✓ | ? | ? | ✓ | ? | ? | ✗ | ? | ✓ | ? | ? |
| Transparencia y blur | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | — |
| Sin cuenta ni nube | ✓ | ✗ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ |
| Sin telemetría | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ✓ | ✗ | ? | ✗ | ? |
| Subrayado ondulado y de color (undercurl) | ✓ | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ? | ? | ✓ | — |
| Lector de pantalla (texto de la grilla) | ✓ (AccessKit) | ? | ~ | ✓ | ✗ | ✗ | ✗ | ? | ~ | ? | — |
| Ajustes en la interfaz con diseños y vista previa | ✓ | ✓ | ✗ | ~ | ✗ | ✗ | ✗ | ~ | ~ | ? | ✗ |
| Rama, PR con CI, puertos y costo por panel | ✓ | ~ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ~ | ~ |
| API o scripting | ✓ (`nictalope split/send/read-screen/notify/list`) | ? | ~ | ✓ | ✓ | ✓ | ~ | ✓ | ✓ | ✓ | ✓ |

## Lo que nictalope ya tiene y las demás no

- **Tokens por sesión** en el sidebar y la barra de estado (contexto, total y modelo), y **costo por rama** en la tarjeta de cada panel junto a su PR, su CI y sus puertos.
- **Perfiles de cuenta** que juntan Claude, GitHub y la identidad de git por panel o por carpeta, sin tocar la cuenta global.
- **Vigilancia de agentes:** detector de agente atascado, guardia de secretos que los tapa en pantalla y avisa antes de copiarlos, pegarlos o mandarlos a un agente, grabadora de vuelo y choques entre agentes que tocan los mismos archivos.
- **Mascotas** que reaccionan al estado de los agentes (incluidas las dibujadas por el usuario) y **sugerencias** que aplican la acción con un clic.
- **El conjunto:** GUI nativa en Rust, MIT, sin cuenta ni telemetría, con sidebar de agentes. cmux tiene sidebar pero es GPL y usa Sentry; herdr es una TUI; Warp exige login para su IA.

**Compartido, no exclusivo:** el sidebar de agentes y retomar conversaciones (cmux, herdr, iTerm2 3.7, Warp), el estado exacto por hooks (cmux, herdr, iTerm2, Warp), el selector de temas (Kitty, Ghostty, Warp) y la confirmación de pegado (iTerm2, Tabby).

## Lo que nos falta, por valor

1. **Detach/attach:** un daemon dueño de los PTY (launchd en macOS) para cerrar la ventana y volver sin perder procesos. Hoy al cerrar se restaura el layout, la carpeta y la conversación del agente, pero los procesos mueren. Modelos: herdr y WezTerm. *(alta)*
2. **Avisos OSC 9 / 99 / 777:** los programas que avisan así (las notificaciones de escritorio de Ghostty, Kitty y WezTerm) hoy se pierden. Es el arreglo más barato de la lista. *(baja)*
3. **Imágenes:** protocolo gráfico de kitty y sixel, para previsualizar capturas y gráficos que dejan los agentes. *(alta)*
4. **Ligaduras y emoji a color:** el texto de la grilla sale de las fuentes de egui, sin shaping (las ligaduras no se arman) y con emoji monocromos. *(alta)*
5. **Quick terminal en Wayland:** no hay atajos globales para las apps; habría que ir por el portal `GlobalShortcuts`. *(media)*
6. **Tokens por sesión fuera de Claude:** Codex, agy y opencode tienen estado exacto pero no su consumo. *(media)*

Está priorizado en [ROADMAP.md](../ROADMAP.md).

## Fuentes

- **cmux:** https://github.com/manaflow-ai/cmux
- **herdr:** https://herdr.dev/tui/docs/agents/
- **Warp:** https://www.warp.dev/blog/warp-is-now-open-source, https://docs.warp.dev/agents/cli-agents/overview/
- **Ghostty:** https://ghostty.org/docs/install/release-notes/1-4-0
- **iTerm2:** https://iterm2.com/features.html, https://iterm2.com/documentation-session-status.html
- **Kitty:** https://sw.kovidgoyal.net/kitty/graphics-protocol/, https://sw.kovidgoyal.net/kitty/keyboard-protocol/
- **WezTerm:** https://wezterm.org/multiplexing.html
- **Alacritty:** https://github.com/alacritty/alacritty/blob/master/CHANGELOG.md
- **Wave:** https://docs.waveterm.dev/telemetry
- **Tabby:** https://github.com/Eugeny/tabby
- **OSC 7501:** https://pkg.go.dev/github.com/wolfeidau/osc7501
