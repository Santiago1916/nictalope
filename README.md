# nictalope

**Español** · [English](README.en.md)

[![CI](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml/badge.svg)](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml) [![Licencia MIT](https://img.shields.io/badge/licencia-MIT-4ade80)](LICENSE) ![Plataformas](https://img.shields.io/badge/macOS%20%C2%B7%20Linux%20%C2%B7%20Windows-131313) [![Release](https://img.shields.io/github/v/release/Santiago1916/nictalope?color=4ade80)](https://github.com/Santiago1916/nictalope/releases/latest)

> *nictálope: que ve en la oscuridad.*

**La torre de control de tus agentes de IA.** Pon a trabajar en paralelo a Claude Code, Codex, Gemini, `agy`, opencode, aider o cualquiera de otros 25 agentes, y nictalope te dice cuál trabaja, cuál terminó y cuál te necesita, con el permiso a un clic desde el sidebar. Es una terminal liviana hecha en Rust, para macOS, Linux y Windows, sin telemetría.

![Un agente trabaja, pide permiso, se aprueba desde la tarjeta «Te necesitan» y la mascota avisa cuando termina](docs/img/demo.gif)

<p align="center"><i>El agente de demostración de la bienvenida: trabaja, pide permiso, lo apruebas desde la tarjeta «Te necesitan» y la mascota avisa cuando termina.</i></p>

## Instalar

Baja el paquete de tu sistema en [Releases](https://github.com/Santiago1916/nictalope/releases/latest): macOS (universal), Linux y Windows, cada uno con su `.sha256`. En macOS también:

```bash
brew install --cask santiago1916/tap/nictalope
```

Para compilar desde el código, actualizar o desinstalar, mira [docs/INSTALL.md](docs/INSTALL.md). El último paso de la bienvenida lanza un agente de demostración de 30 segundos, así que no necesitas tener ninguno instalado para probarla.

## Por qué nictalope

- **Te necesitan:** los pedidos de permiso de todos tus agentes llegan a una bandeja en el sidebar, sin buscar en qué pestaña están.
- **El estado exacto de cada sesión:** trabajando, esperando, lista o atascada, con su rama, su PR y la CI, los puertos abiertos y lo que lleva gastado.
- **Tokens y cuotas reales:** el contexto de cada sesión y las cuotas de 5 h y 7 días de Claude en la barra de abajo.
- **Las conversaciones vuelven:** al reabrir la app, cada panel retoma su sesión donde quedó.
- **Del agente al PR sin salir:** revisas el diff, comentas por línea, haces commit, push y PR, y le devuelves al agente lo que dijo la revisión.
- **Liviana y tuya:** Rust, `egui` y `alacritty_terminal`, sin telemetría, todo en un `config.toml` que se recarga al guardar y cada función se apaga ahí.

## Así se ve

### Te necesitan: aprueba desde el sidebar

Cuando un agente pide permiso, aparece en el sidebar con **Permitir**, **En la sesión** y **Denegar**. Si no respondes, el agente pregunta en su terminal como siempre. Funciona con Claude Code, Codex, `agy` y opencode.

<p align="center"><img src="docs/img/approvals-card.webp" width="380" alt="Tarjeta Te necesitan con un pedido de Write"></p>

### Cada sesión en una tarjeta

Cada tarjeta dice en qué rama está el panel (`⧉` si es un worktree), si tiene un PR abierto y cómo va su CI, qué puertos dejaron escuchando sus procesos (clic y se abre) y cuánto lleva gastado. Cuando la conversación pasa el 80 % de su contexto ofrece mandarle `/compact`, y si el agente da vueltas (la misma herramienta o el mismo error 4 veces, o 20 minutos sin editar nada) la tarjeta lo marca.

![Tarjetas del sidebar con rama, PR y su CI, puertos y costo](docs/img/sidebar-git.webp)

### Una terminal de verdad

Por dentro es `alacritty_terminal`: truecolor, imágenes (kitty y sixel), emoji a color, ligaduras opcionales, protocolo de teclado kitty y ratón. Encima:

- **⌘F** busca en todo el historial y **⌘↑ / ⌘↓** saltan entre comandos para copiar la salida de uno.
- **⌘E** pone una etiqueta sobre cada link, ruta, hash o IP visible: la letra lo copia y en mayúscula lo pega en el prompt.
- **⌘ + clic** abre URLs y `archivo:línea` en tu editor.
- **Ctrl+Espacio** (o ⌘P) busca acciones, sesiones, archivos, temas y servidores MCP.
- **⌘⇧E** abre un compositor para prompts largos, con `@archivos` y una biblioteca de prompts.
- **La guardia de secretos** tapa las API keys en pantalla y avisa antes de copiarlas, pegarlas o mandarlas.

![Selección rápida: una etiqueta sobre cada ruta, link, hash e IP](docs/img/hints.webp)

### Revisa, comenta y abre el PR

**⌘⇧R** muestra el diff de lo que hizo el agente. Clic en una línea para comentarla, y los comentarios le llegan al agente en un solo prompt. **Commit…** elige los archivos, pide el mensaje y hace commit, push y el PR con la plantilla del repo, mostrando antes los comandos exactos. Con el PR abierto, **Del PR…** junta los hilos sin resolver, los comentarios y el log de los checks en rojo, y se los manda al agente.

| Commit, push y PR | Del PR al agente |
|---|---|
| ![Cuadro de commit, push y PR sobre el diff](docs/img/ship.webp) | ![Hilos, comentarios y un check en rojo del PR, listos para mandar al agente](docs/img/from-pr.webp) |

### Tareas: un worktree con su agente

**⌘⌥N** crea una tarea desde un nombre o desde un issue de GitHub: un worktree con su propia rama, los `.env` copiados y el agente que elijas, con el primer prompt listo. Cada tarea es una tarjeta con su estado, su diff, su PR y sus puertos. Sobrevive al cierre de la app y, cuando el PR se fusiona, te ofrece archivarla. Con **⌘⇧N** mandas el mismo prompt a 2–4 agentes, cada uno en su worktree, y comparas sus diffs.

<p align="center"><img src="docs/img/task-card.webp" width="340" alt="Una tarea en el sidebar con su rama y los botones Revisar, Commit y Archivar"></p>

### Navegador con «Elegir»

**⌘⇧I** abre la página de tu dev server en un panel (es tu Chrome, por CDP; nictalope no trae navegador propio). Con **⌘⇧C** o «Elegir» haces clic en un elemento y se lo mandas al agente con su selector, su HTML, los estilos que importan y una captura, junto con lo que quieres cambiar.

<p align="center"><img src="docs/img/design-pick.webp" width="480" alt="Un botón elegido en el visor, con su selector y el cuadro ¿Qué cambiar?"></p>

### Que un agente coordine a los demás

Los agentes manejan la terminal desde la terminal: abren paneles, mandan comandos, leen la pantalla y reparten trabajo en tareas.

```bash
nictalope split --down -- cargo test                  # un panel nuevo con los tests
nictalope read-screen --pane 3                        # lo que muestra ese panel
nictalope task new "Arreglar el login" --prompt "…"   # una tarea con su worktree y su agente
nictalope wait --pane 4                               # espera a que ese agente termine su turno
```

Lo mismo está como servidor MCP (`nictalope mcp`). Crear tareas viene apagado, y la primera de cada panel la confirmas tú. Más en [docs/API.md](docs/API.md).

### Y además

Terminal rápida con un atajo global, notas en markdown por proyecto, grabación asciicast, métricas de uso y resumen de la semana, horario con modo despierto, control desde el celular en tu red local, perfiles de cuenta por carpeta, 8 temas, 8 diseños, 17 mascotas, español, inglés y portugués, y lector de pantalla. Todo está, con capturas, en [docs/FEATURES.md](docs/FEATURES.md).

<p align="center"><img src="docs/img/pets.webp" width="520" alt="Las mascotas en pixel art, dormidas en el pie del sidebar"></p>

## Documentación

| | |
|---|---|
| [Funciones y capturas](docs/FEATURES.md) | Todo lo que hace hoy, con imágenes. |
| [Instalar](docs/INSTALL.md) | Releases, compilar, primer uso, actualizar, desinstalar y problemas comunes. |
| [Atajos de teclado](docs/SHORTCUTS.md) | Los atajos por defecto en macOS, Linux y Windows. |
| [Configuración](docs/CONFIG.md) | `config.toml`, perfiles de cuenta, MCP compartido, bóveda de secretos y cauce. |
| [Distribuciones](docs/LAYOUTS.md) · [Flujos](docs/WORKFLOWS.md) · [Plugins](docs/PLUGINS.md) · [API](docs/API.md) | Para automatizar y extender. |
| [Arquitectura](docs/ARCHITECTURE.md) · [Comparativa](docs/COMPARISON.md) | Cómo está hecha y en qué se diferencia de Warp, Ghostty, iTerm2, WezTerm y otras. |

Los atajos están en macOS. En Linux y Windows, `⌘` es `Ctrl+Shift` (y `⌘⇧`, `Ctrl+Shift+Alt`); la lista completa está en [docs/SHORTCUTS.md](docs/SHORTCUTS.md).

## Privacidad

Sin telemetría. Por su cuenta solo consulta una vez al día si hay release nuevo en GitHub (`[updates] check = false` lo apaga); los avisos push (`[integrations.push]`) son opt-in y el estado de PR usa tu `gh` local si tienes sesión (`[sidebar.git] pr = false`). Procesos, ramas, puertos y tokens se leen en local (`.git`, `lsof`/`netstat` y los transcripts en tu disco). Más en [SECURITY.md](SECURITY.md).

## Estado

macOS es la plataforma principal; Linux y Windows están en beta, pendientes de prueba manual completa en [#12](https://github.com/Santiago1916/nictalope/issues/12). Lo que falta para la v1.0 está en [ROADMAP.md](ROADMAP.md).

## Contribuir

Issues y PRs en español o inglés. [CONTRIBUTING.md](CONTRIBUTING.md) explica las ramas (`main` = producción, `develop` = desarrollo), el flujo y Conventional Commits.

[Guía de code review](docs/REVIEW.md) · [Principios del proyecto](docs/PRINCIPLES.md) · [Código de conducta](CODE_OF_CONDUCT.md) · [Seguridad](SECURITY.md) · [CHANGELOG](CHANGELOG.md)

Licencia [MIT](LICENSE).
