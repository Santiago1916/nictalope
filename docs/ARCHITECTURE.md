# Arquitectura

## Módulos

| Archivo | Qué hace |
|---|---|
| `src/main.rs` | Arranca eframe con la ventana sin barra de título. |
| `src/app.rs` | La ventana: pestañas, splits, sidebar, barra de estado, teclado, animaciones y guardado del estado. |
| `src/pane.rs` | Un panel = PTY + `alacritty_terminal::Term` + su hilo `EventLoop` + el pintado de la grilla. |
| `src/layout.rs` | Árbol de splits (`Node::Leaf` / `Node::Split`) y sus divisores. |
| `src/keys.rs` | Atajos configurables y traducción de teclas a secuencias de escape. |
| `src/config.rs` | `config.toml`, la plantilla comentada y el watcher de recarga en caliente. |
| `src/themes.rs` | Temas incluidos. |
| `src/sessions.rs` | Hilo monitor: procesos y carpetas con `sysinfo` (igual en los 3 sistemas), agente detectado y tokens de los transcripts. |
| `src/platform.rs` | Lo que cambia entre macOS, Linux y Windows: fuentes, abrir enlaces, notificaciones, portapapeles, `curl`, `gh`. |
| `src/profiles.rs` | Perfiles de cuenta (Claude + GitHub + git) y el entorno que reciben sus paneles. |
| `src/pet.rs`, `src/tips.rs` | Mascotas en pixel art, ícono de la app y sugerencias. |
| `src/updates.rs` | Aviso de versiones nuevas (GitHub Releases). |
| `src/cauce.rs` | Integración de solo lectura con cauce: detecta la instancia y lee `runners`, `human`, `inbox` y `recurring` (`--json`) en un hilo aparte. |
| `src/i18n.rs` | Textos de la interfaz en español, inglés y portugués; idioma automático según el sistema. |
| `src/palette.rs` | Barra de búsqueda rápida: búsqueda difusa de acciones, sesiones, archivos, temas, mascotas e idiomas. |
| `src/bridge.rs` | Puente con los agentes: canal local, `nictalope hook` y `nictalope statusline`, y los settings por sesión para Claude. |
| `src/mcp.rs` | MCP compartido: lee `mcp.toml` y se lo pasa a cada agente al abrirlo (`--mcp-config`, `-c` o `agy mcp add`). |
| `src/secrets.rs` | Bóveda de secretos en el llavero del sistema (crate `keyring`); referencias `secret:nombre`. |
| `src/image.rs` | PNG e ICO sin dependencias, para exportar el ícono. |
| `src/state.rs` | `state.json`: pestañas, carpetas y session id para retomar conversaciones. |

## Hilos y datos

```
UI (egui) ──escribe──▶ Notifier ──▶ EventLoop del panel (1 hilo por PTY) ──▶ Term (FairMutex)
    ▲                                         │
    │ eventos (Wakeup, Title, Bell, Exit) ◀───┘
    │
    ├── Snapshot cada 1,5 s ◀── monitor (sysinfo + transcripts incrementales)
    └── aviso de recarga ◀──── watcher de ~/.config/nictalope
```

- La UI es la única dueña de `App`. El monitor recibe la lista de paneles (pid del shell, pgid en primer plano vía `tcgetpgrp` y session id) por un `Arc<Mutex<Vec<Target>>>`.
- egui solo repinta cuando hay eventos. Mientras algún agente está en *Working*, repinta a ~20 fps para el pulso de estado; si las animaciones están apagadas, cada 0,5 s.

## Persistencia de conversaciones

Se hace por fases:

1. **(hecho)** Guardar el layout y, por panel, `{cwd, comando, agente, session_id}`. A `claude` se le asigna un `--session-id` al lanzarlo, así su transcript queda identificado sin adivinar. Al reabrir: `claude --resume <id>`, `codex resume --last` o `agy -c`.
2. **(siguiente)** Hooks de Claude Code que informan el session id y el estado exactos.
3. **(si hace falta)** Un daemon dueño de los PTY y una GUI que se conecta por socket Unix (snapshot al conectar y después bytes crudos), para que cualquier proceso sobreviva al cierre o a un crash de la GUI.

## Almacenamiento

- `~/.config/nictalope/config.toml`: configuración.
- `~/Library/Application Support/nictalope/state.json`: estado. Se escribe de forma atómica (tmp + rename) cada 3 s si cambió, y al salir.

## Decisiones

- **egui + glow** en vez de wgpu: baja la memoria gráfica de ~175 MB a ~100 MB con la misma interfaz.
- **`alacritty_terminal`** como emulador (también lo usan Zed y Rio). `ghostty-vt` es una alternativa a evaluar.
- **Sin red ni telemetría.** Todo lo que se muestra sale de procesos y archivos locales.

## Desarrollo

- `NICTALOPE_TYPE='texto\n'` teclea en el primer panel al arrancar.
- `NICTALOPE_SCREENSHOT=/tmp/x.bmp` guarda una captura de la propia ventana y cierra la app.

Sirven para probar el render sin permisos de grabación de pantalla.
