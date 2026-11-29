# nictalope frente a otras terminales (noviembre de 2026)

nictalope se verificó leyendo su código. Las celdas de Warp, Ghostty, iTerm2, cmux, herdr, Wave y Tabby salen de su documentación, consultada el 2026-11-28. Las de WezTerm, Kitty y Alacritty salen de documentación conocida y no se re-verificaron ese día. ¿Ves algo mal? Abre un issue.

**Leyenda:** ✓ sí · ~ parcial · ✗ no · ? sin verificar · — no aplica (herdr es una TUI).

| Función | nictalope | Warp | Ghostty | iTerm2 | WezTerm | Kitty | Alacritty | Wave | Tabby | cmux | herdr |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Render por GPU | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ~ | ✓ | — |
| Ligaduras | ✗ | ? | ✓ | ✓ | ✓ | ✓ | ✗ | ? | ✓ | ✓ | — |
| Emoji a color | ~ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | — |
| Imágenes (kitty / sixel) | ✗ | ✓ | ✓ | ✓ | ✓ | ✓ | ✗ | ? | ? | ✓ | ? |
| Protocolo de teclado kitty | ✗ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? | ? | ✓ | ? |
| Mouse reporting (SGR) | ✗ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? |
| IME y teclas muertas | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | — |
| Pestañas y splits | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ | ✓ | ✓ | ✓ |
| Detach/attach (procesos vivos sin UI) | ✗ | ✗ | ✗ | ~ | ✓ | ✗ | ✗ | ~ | ✗ | ~ | ✓ |
| Restaurar layout y cwd | ✓ | ✓ | ✓ | ✓ | ~ | ~ | ✗ | ✓ | ✓ | ✓ | ✓ |
| Retomar la conversación del agente | ✓ | ? | ✗ | ? | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ | ✓ |
| Búsqueda en el historial | ✗ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ | ? | ✓ | ✓ | ? |
| Hiperenlaces OSC 8 y rutas clicables | ✗ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? |
| Marcas de prompt OSC 133 | ✗ | ~ | ✓ | ✓ | ✓ | ✓ | ✗ | ? | ? | ✓ | ? |
| Paleta de comandos | ✗ | ✓ | ✓ | ~ | ✓ | ? | ✗ | ? | ? | ? | ✗ |
| Workflows / snippets | ~ | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ~ | ? | ~ |
| Panel de estado de agentes | ✓ | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ~ | ✓ | ✓ |
| Estado exacto por hooks | ✗ (heurística) | ✓ | ~ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ | ✓ |
| Tokens por sesión de agente | ✓ (Claude) | ~ | ✗ | ? | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| Perfiles de cuenta (Claude + GitHub + git) | ✓ | ✗ | ✗ | ~ (perfiles de terminal) | ~ | ~ | ✗ | ~ | ~ | ✗ | ✗ |
| Notificación al terminar | ✓ | ✓ | ~ | ✓ | ~ | ~ | ✗ | ? | ? | ✓ | ✓ |
| Notificaciones OSC 9/99/777 | ✗ | ? | ✓ | ~ | ✓ | ✓ | ✗ | ? | ? | ✓ | ? |
| Quick terminal con hotkey | ✗ | ✓ | ✓ | ✓ | ✗ | ✓ | ✗ | ✗ | ✓ | ? | ✗ |
| Temas con vista previa | ✓ (en vivo) | ✓ | ~ | ✓ | ~ | ✓ | ~ | ✓ | ✓ | ~ | ✓ |
| Config con recarga en caliente | ✓ | ~ | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ | ✓ |
| Mascotas que reaccionan a los agentes | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| Confirmar pegado de varias líneas | ✓ | ? | ? | ✓ | ? | ? | ✗ | ? | ✓ | ? | ? |
| Transparencia y blur | ✗ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | — |
| Sin cuenta ni nube | ✓ | ✗ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ |
| Sin telemetría | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ✓ | ✗ | ? | ✗ | ? |
| API o scripting | ✗ | ? | ~ | ✓ | ✓ | ✓ | ~ | ✓ | ✓ | ✓ | ✓ |

## Lo que nictalope ya tiene y las demás no

- **Tokens por sesión** en el sidebar y la barra de estado (contexto, total y modelo). No encontramos algo equivalente; Warp solo muestra créditos de su propio agente.
- **Perfiles de cuenta** que juntan Claude, GitHub y la identidad de git por panel o por carpeta, sin tocar la cuenta global.
- **Mascotas** que reaccionan al estado de los agentes (incluidas las dibujadas por el usuario) y **sugerencias** que aplican la acción con un clic.
- **El conjunto:** GUI nativa en Rust, MIT, sin cuenta ni telemetría, con sidebar de agentes. cmux tiene sidebar pero es GPL y usa Sentry; herdr es una TUI; Warp exige login para su IA.

**Compartido, no exclusivo:** el sidebar de agentes y retomar conversaciones (cmux, herdr, iTerm2 3.7, Warp), el selector de temas (Kitty, Ghostty, Warp) y la confirmación de pegado (iTerm2, Tabby).

## Lo que nos falta, por valor

Está priorizado en [ROADMAP.md](../ROADMAP.md): búsqueda en el historial, estado exacto con hooks y OSC 7501/9/777, enlaces y rutas clicables, protocolo de teclado kitty y mouse SGR, API por socket, OSC 133, paleta de comandos, rama y PR en el sidebar, daemon, undercurl, quick terminal, transparencia, accesibilidad, imágenes y ligaduras.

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
