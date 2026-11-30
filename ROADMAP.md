# Hoja de ruta

Ordenada por valor para una terminal de uso diario con agentes. La dificultad va entre paréntesis. El detalle de dónde copiar cada cosa está en [docs/COMPARISON.md](docs/COMPARISON.md), y las 20 funciones «con esteroides» (con cómo implementarlas) en [docs/IDEAS.md](docs/IDEAS.md).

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

- **Épica 007** (ya en `develop`: avisos OSC, costo por PR, puntos de control, verificación al terminar el turno, freno de gasto, consumo fuera de Claude, quick terminal en Wayland, imágenes, ligaduras y emoji a color; el daemon, en su rama):
  - **Avisos de escritorio OSC 9 / 99 / 777** desde el PTY, con límite de frecuencia por panel. *(baja)*
  - **Imágenes en la grilla** con el protocolo gráfico de kitty y sixel, ancladas al scroll y con tope de memoria por panel. *(alta)*
  - **Ligaduras tipográficas opt-in y emoji a color** en la grilla (`[font] ligatures` y `color_emoji`). *(alta)*
  - **Daemon dueño de los PTY** (`nictalope daemon`, opt-in en macOS y Linux) para que los procesos sobrevivan a cierres o reinicios de la ventana y vuelvan con su pantalla. *(alta)*
  - **Costo por PR** en el sidebar, sumando las sesiones de Claude de todas sus ramas y worktrees. *(media)*
  - **Puntos de control por turno de agente** en refs de git (sin tocar el índice ni el stash), con vista previa para restaurar en cualquier agente. *(media)*
  - **Verificación del repo al terminar el turno** (`[verify]` en `.nictalope.toml`), con un clic para devolverle el fallo al agente. *(baja-media)*
  - **Freno de gasto por sesión** (`[budget] session_usd`), que avisa antes y retiene aprobaciones, cola de prompts y relevos cuando una sesión supera su presupuesto. *(baja-media)*
  - **Consumo por sesión fuera de Claude:** tokens, contexto y costo estimado en sesiones de Codex, `agy` y `opencode`, integrados con el freno de gasto. *(media)*
  - **Quick terminal en Wayland** mediante el portal XDG `GlobalShortcuts`, con opción para reconfigurar el atajo desde el escritorio. *(media)*

## Después

- **Pruebas a mano** en Linux y Windows, y con sesiones reales de Codex y opencode.

## Ideas propias (ninguna terminal las tiene, según lo revisado)

- **De la épica 007, ya en `develop`:** costo acumulado por PR entre ramas y worktrees, freno de gasto por sesión, puntos de control por turno para cualquier agente y verificación del repo al terminar el turno.

## Hecho

- **v0.1:** emulador, pestañas y splits, sidebar de agentes, tokens por sesión, retomado con `claude --resume`, temas con vista previa, mascotas, bienvenida y sugerencias, aviso de versiones, seguridad de pegado y portapapeles, `nictalope.app`.
- **v0.2.0** (publicada desde develop con todo lo de ese momento): v0.2 a v0.4 y Extender del plan de arriba, perfiles de cuenta (Claude + GitHub + git) y reglas open source del repo.
- **v0.3.0** (publicada): épicas 004, 005 y 006 del plan de arriba, más el endurecimiento de seguridad de la API (token por panel y acceso entre paneles desactivado por defecto), de los prompts de agy verificados contra la pantalla y de las notificaciones.
- **Ideas propias ya hechas:** detector de choques entre agentes, archivos tocados por sesión, detector de agente atascado, costo por rama, guardia de secretos, grabadora de vuelo y vista previa de imágenes pegadas junto a su marcador.
