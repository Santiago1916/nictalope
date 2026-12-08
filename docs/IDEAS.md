# nictalope con esteroides: investigación de funciones (noviembre de 2026)

La idea central: casi todo lo valioso se apoya en un **puente de eventos** con los agentes. Claude Code ya ofrece:
- más de 30 eventos de hook;
- un statusLine con las cuotas reales;
- `claude agents --json`;
- un protocolo de IDE.

Las demás terminales usan poco de eso, o lo instalan editando `~/.claude/settings.json`, que Claude a veces reescribe.

## Top 20 (impacto × diferenciación / esfuerzo)

✅ hecha · ◐ hecha en parte (lo que falta está en [Pendientes](#pendientes)).

| # | Función | Por qué importa | Quién la tiene | Esfuerzo | Cómo en este stack |
|---|---|---|---|---|---|
| 1 ✅ | **Puente de hooks y statusLine sin tocar settings** | Estado exacto y datos reales, sin heurística | iTerm2 3.7, cmux, herdr (editan settings o usan wrappers) | media | Al lanzar `claude`, agregar `--settings '<json>'` con hooks que llaman a `nictalope hook` y escriben a un socket con `NICTALOPE_PANE_ID`. Para el statusLine, un wrapper reenvía el JSON y llama al statusLine original. |
| 2 ✅ | **Bandeja de aprobaciones** en el sidebar | Lo que más cuesta es encontrar la pestaña que espera permiso | apps de menú (Vibe Notch, CC Gate); ninguna terminal | media | El hook `PermissionRequest` espera la respuesta por el socket. Botones Permitir / Permitir en la sesión (`updatedPermissions` con `destination:"session"`) / Denegar. Si vence el timeout, aparece el prompt normal. |
| 3 ✅ | **Cuotas reales de 5 h y 7 días, y costo** | ccusage estima; el statusLine trae `rate_limits.*.used_percentage` y `resets_at` | Orca, ccstatusline | baja | Barra con cuenta regresiva, aviso al 80 % y mascota «cansada»; `cost.total_cost_usd` por panel y por perfil. |
| 4 ◐ | **Sesiones en segundo plano de Claude en el sidebar** | Detach/attach real hoy, sin escribir un daemon | solo la TUI `claude agents` | baja | `claude agents --json --all` en el monitor; clic abre `claude attach <id>`; botón «Mandar al fondo» (`claude --bg`). |
| 5 ✅ | **Plan y subagentes visibles** | Ver «3/7 tareas» y qué subagente corre | nadie | baja | Hooks `TaskCreated`/`TaskCompleted`/`SubagentStart`/`SubagentStop` como árbol bajo cada sesión; `PreCompact`/`PostCompact` marcan las compactaciones. |
| 6 ✅ | **Avisos al teléfono** (opt-in) y botón Remote Control | Agentes largos lejos del escritorio | plugins sueltos (ntfy); Warp, Orca, T3 con nube propia | baja | `[integrations.push]` con ntfy vía `curl` en `Notification`/`Stop`; botón que corre `/remote-control`. |
| 7 ✅ | **El mismo puente para Codex, agy y opencode** | Principio 4: no casarse con un agente | herdr, cmux (parcial) | media | Hecho (`src/agent_bridge.rs`, trait `AgentBridge`). Codex: hooks por `-c hooks={...}` con su hash de confianza en `hooks.state` de la misma capa; agy: `.agents/hooks.json` en una carpeta propia sumada con `--add-dir`, y sus permisos por OSC 7501 contrastados con la pantalla; opencode: plugin propio por `OPENCODE_CONFIG_CONTENT` (`permission.hook("evaluate")`). |
| 8 ✅ | **Archivos tocados y choques en vivo** | Avisa antes de que dos agentes pisen el mismo archivo | nadie | baja-media | Con `PostToolUse` (`tool_input.file_path`), un mapa archivo → panel; si un `PreToolUse` cae sobre un archivo ocupado, devolver `permissionDecision:"ask"`. |
| 9 ✅ | **Revisar diffs con comentarios que vuelven al agente** | Revisar es el cuello de botella con agentes en paralelo | Warp, Orca, Conductor | alta | SHA base en `SessionStart`, `git diff` con el crate `similar` pintado en egui; los comentarios se envían como un prompt con `archivo:línea`. |
| 10 ✅ | **nictalope como «IDE» de Claude Code** | Aceptar o rechazar ediciones en un diff nativo y mandar la selección como contexto | VS Code, JetBrains, claudecode.nvim; ninguna terminal | alta | WebSocket MCP (`tungstenite`) + `~/.claude/ide/<port>.lock`; `openDiff`, `getCurrentSelection`, `at_mentioned`. |
| 11 ✅ | **Compositor de prompts** (⌘⇧E) | Prompts largos con mouse, @archivos y biblioteca | Warp | media | Editor flotante; búsqueda difusa con `ignore` + `nucleo`; biblioteca en `~/.config/nictalope/prompts/` y `.claude/commands`. |
| 12 ✅ | **Arrastrar archivos e imágenes** al prompt | Las capturas son contexto diario | Warp, cmux | baja | `dropped_files` de egui inserta la ruta; una imagen del portapapeles se guarda como PNG y se inserta su ruta. |
| 13 ✅ | **Mismo prompt a N agentes en worktrees, y comparar** | Elegir la mejor solución en vez de esperar | Orca, Conductor | media | `claude -w` o `git worktree add`; diffs del #9 lado a lado. |
| 14 ✅ | **Cola de prompts y relevo entre agentes** | «Cuando termines, haz X» o «pásale esto a Codex» | Orca (parcial) | baja-media | Cola por panel que se vacía en `Stop`; relevo con el último mensaje del transcript. |
| 15 ✅ | **Layouts por proyecto** (`.nictalope.toml`) | Agente, dev server y tests con un clic | Warp, cmux, tmuxinator | baja-media | Pestañas, splits, comandos y perfil por repo; la primera vez pide confiar en el archivo. |
| 16 ✅ | **Selección rápida** (hints) | Copiar SHAs, rutas, UUIDs y URLs sin mouse | kitty, WezTerm | baja | Regex sobre la grilla visible con etiquetas superpuestas. |
| 17 ✅ | **Difusión a paneles elegidos** | Mandar `/compact` o `git pull` a varios agentes | kitty, Warp | baja | Selección múltiple en el sidebar y un input que escribe en cada panel, con confirmación. |
| 18 ✅ | **Grabación asciicast v3 con marcadores** | Depurar corridas largas y compartirlas | asciinema (externo) | media | Bytes del PTY en NDJSON v3, con los eventos de hook como marcadores. Opt-in. |
| 19 ✅ | **Lector en markdown de la última respuesta** | Las TUIs cortan los bloques de código | GUIs (T3 Code, Orca) | media | Último mensaje del transcript con `egui_commonmark` y botón para copiar cada bloque. |
| 20 ✅ | **Tarjeta para compartir y resumen semanal local** | Lo que hace que la gente publique capturas | nadie | baja | PNG con `image.rs`: tiempo, tokens, `+/−`, archivos y la mascota celebrando. |

## Pendientes

Estado a diciembre de 2026 (v0.10.0 en curso): las 20 están hechas, 19 completas. A esta le falta una parte:

| # | Qué hay | Qué falta |
|---|---|---|
| 4 | Sesiones en segundo plano en el sidebar (`claude agents --json`) y clic para retomarlas | Botón «Mandar al fondo» (`claude --bg`) |

Completadas en diciembre de 2026:
- **#6:** «Seguir en el teléfono (Remote Control de Claude)», en el menú del panel y en ⌘P, manda `/remote-control` a la sesión. Se suma al remoto propio de nictalope (`[remote]`): Remote Control sirve solo para Claude, pasa por Anthropic y funciona desde cualquier red; el de nictalope sirve para cualquier terminal y no sale de tu red.
- **#8:** `[integrations.claude] clash_guard`: si otro agente editó el archivo por última vez, el `PreToolUse` de Claude responde `permissionDecision:"ask"` y Claude te pregunta antes de editarlo.
- **#18:** las grabaciones son asciicast v3, con un marcador por prompt, permiso, subagente, compactación y fin de turno, y el código de salida al final.
- **#20:** «Resumen de la semana» (⌘P o el panel de métricas): tarjeta PNG con tokens y costo contra la semana anterior, días y horas activas, una barra por día y los proyectos con más uso.

## Paquetes de release sugeridos

- **v0.2 «Saber y decidir»:** del #1 al #6, más el #12 y el #16, junto con búsqueda, enlaces y teclado kitty. La promesa: «nunca más una pestaña esperando sin que lo sepas, y aprobar desde el sidebar».
- **v0.3 «Revisar sin salir»:** #7, #8, #9, #10, #11 y #19.
- **v0.4 «Orquestar»:** #13, #14, #15, #17, #18 y #20.

## Qué no construir

- **Hooks instalados editando `~/.claude/settings.json`:** Claude lo reescribe. Usar `--settings` o `--plugin-dir` por sesión.
- **Auto-aprobar todo** o un modo de permisos sin control global: va contra el principio 3. Usar la bandeja con reglas acotadas a la sesión.
- **Relay o nube propia para el teléfono, o importar cookies del navegador:** rompe los principios 1 y 2. Delegar en Remote Control de Claude, ntfy o Tailscale.
- **IA propia o chat estilo Warp:** exige cuenta o red, y el usuario ya tiene agentes.
- **Navegador embebido, explorador de archivos o editor completo:** rompe el objetivo de memoria.
- **Reemplazar la TUI por un chat ACP:** sería otro producto.
- **Receptor OTLP con prompts:** hooks y statusLine alcanzan.
- **Gestor SSH:** fuera de foco. (La bóveda de secretos sí se hizo al final: el llavero del sistema con `secret:nombre`.)
- **Touch ID para sudo:** basta una sugerencia, sin editar PAM.
- **Dictado propio:** Claude Code y el sistema ya lo traen. (Al final se hizo en v0.8.0 como modo voz, `[voice]`, con el dictado y las voces del sistema o un `stt_cmd` propio.)
- **Parsear `~/.claude/jobs/`:** su formato cambia; usar `claude agents --json`.

## Fuentes principales

- **Claude Code:**
  - Hooks: https://code.claude.com/docs/en/hooks
  - statusLine: https://code.claude.com/docs/en/statusline
  - Agent view: https://code.claude.com/docs/en/agent-view
  - CLI: https://code.claude.com/docs/en/cli-reference
  - Remote Control: https://code.claude.com/docs/en/remote-control
- **Protocolo de IDE:** https://raw.githubusercontent.com/coder/claudecode.nvim/main/PROTOCOL.md
- **Pedido en Zed:** https://github.com/zed-industries/zed/discussions/58338
- **Codex:** https://learn.chatgpt.com/docs/hooks
- **agy:** https://antigravity.google/docs/hooks.md
- **ACP:** https://zed.dev/acp
- **Warp:** https://docs.warp.dev/code/code-review/interactive-code-review
- **cmux:** https://raw.githubusercontent.com/manaflow-ai/cmux/HEAD/README.md
- **Orca:** https://raw.githubusercontent.com/stablyai/orca/HEAD/README.md
- **herdr:** https://herdr.dev/tui/docs/socket-api/
- **iTerm2:** https://iterm2.com/claude-code-integration.html
- **asciicast v3:** https://docs.asciinema.org/manual/asciicast/v3/
- **kitty broadcast:** https://sw.kovidgoyal.net/kitty/kittens/broadcast/

«Nadie» significa nadie entre lo revisado. Lo marcado «no verificado» no se pudo comprobar.
