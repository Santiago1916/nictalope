# Atajos de teclado

**Español** · [English](SHORTCUTS.en.md) · [← README](../README.md)

| Acción | macOS | Linux / Windows |
|---|---|---|
| Nueva pestaña | `⌘T` | `Ctrl+Shift+T` |
| Nueva pestaña con Claude Code | `⌘⇧T` | `Ctrl+Shift+Alt+T` |
| Ajustes | `⌘,` | `Ctrl+Shift+,` |
| Dividir a la derecha / abajo | `⌘D` / `⌘⇧D` | `Ctrl+Shift+D` / `Ctrl+Shift+Alt+D` |
| Ver otra pestaña al lado | arrastrar pestaña al terminal, o clic derecho › *Ver junto a la pestaña actual* | igual |
| Cerrar panel | `⌘W` | `Ctrl+Shift+W` |
| Panel siguiente / anterior | `⌘]` / `⌘[` (o `⌘⌥→` / `⌘⌥←`) | `Ctrl+Shift+]` / `Ctrl+Shift+[` (o `Ctrl+Shift+Alt+→` / `←`) |
| Pestaña siguiente / anterior | `⌃Tab` / `⌃⇧Tab` (o `⌘⇧]` / `⌘⇧[`) | `Ctrl+Tab` / `Ctrl+Shift+Tab` (o `Ctrl+Shift+Alt+]` / `[`) |
| Ir a la pestaña 1–9 | `⌘1` … `⌘9` | `Alt+1` … `Alt+9` |
| Mostrar u ocultar sidebar | `⌘B` | `Ctrl+Shift+B` |
| Sidebar de solo íconos o normal | `⌘⌥B` | `Ctrl+Shift+Alt+B` |
| Barra de búsqueda | `Ctrl+Espacio` o `⌘P` | `Ctrl+Espacio` o `Ctrl+Shift+P` |
| Buscar en el historial | `⌘F` | `Ctrl+Shift+F` |
| Selección rápida | `⌘E` | `Ctrl+Shift+E` |
| Prompt anterior / siguiente | `⌘↑` / `⌘↓` | `Ctrl+Shift+↑` / `Ctrl+Shift+↓` |
| Copiar la salida del último comando | `⌘⇧G` | `Ctrl+Shift+Alt+G` |
| Revisar los cambios del agente | `⌘⇧R` | `Ctrl+Shift+Alt+R` |
| Compositor de prompts | `⌘⇧E` | `Ctrl+Shift+Alt+E` |
| Lector en markdown | `⌘⇧M` | `Ctrl+Shift+Alt+M` |
| Línea de tiempo del agente | `⌘⇧L` | `Ctrl+Shift+Alt+L` |
| Visor de navegador integrado | `⌘⇧I` | `Ctrl+Shift+Alt+I` |
| Elegir un elemento del navegador para el agente | `⌘⇧C` | `Ctrl+Shift+Alt+C` |
| Notas y checklists en markdown | `⌘⇧J` | `Ctrl+Shift+Alt+J` |
| Mandarle a Claude la selección | `⌘⌥K` | `Ctrl+Shift+Alt+K` |
| Mostrar los secretos tapados | `⌘⌥V` | `Ctrl+Shift+Alt+V` |
| Nueva tarea (worktree, rama y agente) | `⌘⌥N` | `Ctrl+Shift+Alt+A` |
| Mismo prompt a varios agentes | `⌘⇧N` | `Ctrl+Shift+Alt+N` |
| Grabar el panel | `⌘⇧O` | `Ctrl+Shift+Alt+O` |
| Métricas de uso | `⌘⇧U` | `Ctrl+Shift+Alt+U` |
| Terminal rápida (si la activas) | `⌃\`` (global, `[quick_terminal] hotkey`) | `Ctrl+\`` (global en Win/Linux) |
| Siguiente tema | `⌘⌥T` | `Ctrl+Shift+Alt+Y` |
| Tamaño de fuente (+ / − / normal) | `⌘=` (o `⌘+`) / `⌘-` / `⌘0` | `Ctrl+Shift+=` (o `Ctrl+Shift+Alt+=`) / `Ctrl+Shift+-` / `Ctrl+Shift+0` |
| Limpiar pantalla e historial | `⌘K` | `Ctrl+Shift+K` |
| Abrir `config.toml` | `⌘⌥,` | `Ctrl+Shift+Alt+,` |

En Linux y Windows `cmd` se traduce a `Ctrl+Shift` (para que `Ctrl+letra` llegue al shell), `cmd+shift` y `cmd+alt` suman `Alt`, `Ctrl+C` copia si hay selección y si no interrumpe, y `Ctrl+Shift+C` / `Ctrl+Shift+V` copian y pegan. En macOS `⌘←`/`⌘→` van al inicio/fin de línea y `⌘⌫` borra la línea.

Todos se personalizan en `[keys]` (también las acciones sin atajo de fábrica: `broadcast`, `project_layout`, `share`, `compare_attempts`, `sweep_attempts`, `checkpoints`, `quick_terminal`, `schedule`, `awake` y `ship`: commit, push y PR). En teclado español `⌥` escribe `@ # | [ ]`, por eso `option_as_alt` viene apagado: `⌥←`/`⌥→` saltan palabras igual.
