# Hoja de ruta

Ordenada por valor para una terminal de uso diario con agentes. El detalle de dónde copiar cada cosa está en [docs/COMPARISON.md](docs/COMPARISON.md), y las 20 funciones «con esteroides» (con cómo implementarlas) en [docs/IDEAS.md](docs/IDEAS.md).

## Plan por versiones

- **v0.2 «Saber y decidir»** (hecha, publicada como v0.2.0):
  - puente de hooks y statusLine de Claude sin tocar tu `settings.json`;
  - bandeja de aprobaciones en el sidebar;
  - cuotas reales de 5 h y 7 días, y costo;
  - sesiones en segundo plano (`claude agents`);
  - plan y subagentes visibles;
  - avisos al teléfono (opt-in);
  - arrastrar archivos e imágenes;
  - selección rápida;
  - búsqueda en el historial, enlaces clicables y teclado kitty con ratón SGR.
- **v0.3 «Revisar sin salir»** (hecha):
  - el mismo puente para Codex, agy y opencode;
  - archivos tocados y choques entre agentes;
  - revisión de diffs con comentarios que vuelven al agente;
  - nictalope como «IDE» de Claude Code;
  - compositor de prompts;
  - lector en markdown.
- **v0.4 «Orquestar»** (hecha):
  - mismo prompt a N agentes en worktrees;
  - cola de prompts y relevo entre agentes;
  - layouts por proyecto;
  - difusión a paneles;
  - grabación asciicast;
  - tarjeta para compartir.
- **Extender** (hecho): plugins declarativos con el de Playwright de ejemplo, flujos guardados y panel de métricas.
- **Épica 004** (hecha, publicada en v0.3.0):
  - API local (`nictalope split`, `send`, `read-screen`, `notify`, `list`) con token por panel y acceso a otros paneles desactivado por defecto;
  - OSC 133: saltar entre prompts, copiar la salida de un comando y avisar cuando termina uno largo;
  - rama, PR con su CI, puertos y costo de la rama en el sidebar;
  - undercurl y color de subrayado;
  - semáforo de contexto con `/compact` en un clic;
  - nueva sesión de Claude en la misma carpeta;
  - cerrar tareas de cauce (`ops done`) con su evidencia;
  - permisos de agy en la bandeja (OSC 7501, comprobados contra el prompt en pantalla);
  - grupos de intentos que sobreviven al reinicio.
- **Épica 005** (hecha, publicada en v0.3.0):
  - panel de ajustes con 8 diseños, distribuciones de ventana y vista previa en vivo, transparencia en % y opciones de privacidad;
  - quick terminal con hotkey global;
  - transparencia y blur;
  - accesibilidad con AccessKit (texto de la grilla y controles para lectores de pantalla);
  - detector de agente atascado;
  - guardia de secretos (también en notificaciones y avisos push);
  - grabadora de vuelo.
- **Épica 006** (hecha, publicada en v0.3.0):
  - modo despierto y activadores programados (Horario, `nictalope schedule`);
  - Ajustes con Claves (bóveda), Horario y Plugins;
  - plugin de Archify;
  - vista previa de imágenes pegadas;
  - 8 mascotas nuevas con voz propia;
  - kit de componentes y negrita real;
  - prueba de humo de la interfaz en la CI.
- **Integraciones:** cauce hecha: estado, sidecar `<repo>-ops` al lado del repo, tomar, soltar y cerrar tareas con confirmación y abrir su worktree.

## En curso

- **Estabilización antes de la v1.0:** una o dos semanas de uso diario sin funciones nuevas, anotando lo que falle como issues y corrigiéndolo por tandas.
- **Siguiente del daemon:** hardened runtime y claves en el llavero para que deje de confiar en cualquier proceso del mismo usuario.

## Después

- **Pruebas a mano** en Linux y Windows, y con sesiones reales de Codex y opencode.
- **Lo que falta de las 20 ideas** ([docs/IDEAS.md](docs/IDEAS.md#pendientes)): botón «Mandar al fondo» (`claude --bg`).

## Ideas propias (ninguna terminal las tiene, según lo revisado)

- **De la épica 007, publicadas en v0.4.0:** costo acumulado por PR entre ramas y worktrees, freno de gasto por sesión, puntos de control por turno para cualquier agente y verificación del repo al terminar el turno.

## Hecho

- **v0.1:** emulador, pestañas y splits, sidebar de agentes, tokens por sesión, retomado con `claude --resume`, temas con vista previa, mascotas, bienvenida y sugerencias, aviso de versiones, seguridad de pegado y portapapeles, `nictalope.app`.
- **v0.2.0** (publicada desde develop con todo lo de ese momento): v0.2 a v0.4 y Extender del plan de arriba, perfiles de cuenta (Claude + GitHub + git) y reglas open source del repo.
- **v0.3.0** (publicada): épicas 004, 005 y 006 del plan de arriba, más el endurecimiento de seguridad de la API (token por panel y acceso entre paneles desactivado por defecto), de los prompts de agy verificados contra la pantalla y de las notificaciones.
- **v0.4.0** (publicada): épica 007: avisos OSC 9/99/777, costo por PR, puntos de control por turno, verificación al terminar el turno, freno de gasto, consumo fuera de Claude, quick terminal en Wayland, imágenes de kitty y sixel, ligaduras opt-in y emoji a color, y el daemon dueño de los PTY (`[daemon] enabled`, opt-in en macOS y Linux). Y el pulido: cursor sin parpadeo rápido (el foco saltaba en cada cuadro) y `[terminal] cursor_blink`, sidebar en riel de solo íconos (`⌘⌥B`), bienvenida en cuatro pasos, terminal rápida que se desliza, permisos de `agy` leídos por estructura en es/en/pt, Acrylic o Mica en Windows 11, ☕ del modo despierto como pastilla en la barra de estado cuando está activo, agrupado de texto Unicode al pintar, tope de memoria y tira de miniaturas pegadas, e instalador que deja la app en `/Applications` para Spotlight.
- **v0.5.0 y v0.6.0** (publicadas): visor de navegador integrado por CDP (`⌘⇧I`), panel de notas y checklists (`⌘⇧J`), vista dividida soltando pestañas/tarjetas en bordes, actualizador in-app opt-in con verificación SHA-256, endurecimiento de seguridad (`cauce`, `platform::open`, `ide`, `api`, `plugins`), modularización de `app.rs`, notarización en macOS y migración de capturas a WebP.
- **v0.7.0** (publicada): terminal web remota local-first para móvil por LAN y Tailscale (`[remote]`) y corrección de sesiones independientes por panel en Claude.
- **v0.8.0** (publicada): modo voz con dictado por micrófono, respuestas habladas de agentes, visualizador Nocturnal Iris en escritorio/móvil (`[voice]`), confirmación al cerrar para conservar o descartar datos (`[terminal] on_close`) y recuperación automática tras cierres inesperados.
- **v0.9.0** (publicada): panel lateral de métricas de sistema y espacio (RAM, CPU por panel, peso en disco de proyectos abiertos y limpieza segura de caché de Níctalope, con botón junto a Notas y Navegador y acoplamiento derecha/izquierda `⇄`)), agente de demostración en la bienvenida, notificaciones nativas en macOS con el logo de nictalope que al clic abren el panel que avisó, mascota y color por tipo de aviso (Ajustes › Avisos) y vista previa de `.md` con ⌘+clic (`[terminal] markdown_preview`).
- **v0.10.0** (en curso): lo que faltaba de las ideas #6, #8, #18 y #20: botón de Remote Control, freno de choques entre agentes (`clash_guard`), grabación asciicast v3 con marcadores y resumen de la semana.
- **Ideas propias ya hechas:** detector de choques entre agentes, archivos tocados por sesión, detector de agente atascado, costo por rama, guardia de secretos, grabadora de vuelo y vista previa de imágenes pegadas junto a su marcador.
