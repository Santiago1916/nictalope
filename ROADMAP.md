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
- **Épica 004** (hecha):
  - API por socket (`nictalope split`, `send`, `read-screen`, `notify`, `list`);
  - OSC 133: saltar entre prompts, copiar la salida de un comando y avisar cuando termina uno largo;
  - rama, PR con su CI, puertos y costo de la rama en el sidebar;
  - undercurl y color de subrayado;
  - semáforo de contexto con `/compact` en un clic;
  - nueva sesión de Claude en la misma carpeta;
  - cerrar tareas de cauce (`ops done`) con su evidencia;
  - permisos de agy en la bandeja (OSC 7501);
  - grupos de intentos que sobreviven al reinicio.
- **Épica 005** (hecha):
  - panel de ajustes con 8 diseños y vista previa, transparencia en % en vivo y opciones de privacidad;
  - quick terminal con hotkey global;
  - transparencia y blur;
  - accesibilidad con AccessKit (texto de la grilla para lectores de pantalla);
  - detector de agente atascado;
  - guardia de secretos;
  - grabadora de vuelo.
- **Épica 006** (hecha):
  - modo despierto y activadores programados (Horario, `nictalope schedule`);
  - Ajustes con Claves (bóveda), Horario y Plugins;
  - plugin de Archify;
  - vista previa de imágenes pegadas;
  - 8 mascotas nuevas con voz propia;
  - kit de componentes y negrita real;
  - prueba de humo de la interfaz en la CI.
- **Integraciones:** cauce hecha: estado, sidecar `<repo>-ops` al lado del repo, tomar, soltar y cerrar tareas con confirmación y abrir su worktree.
- **Lo que sigue:** probar a mano en Linux y Windows; Codex y opencode reales.

## Después

- **Daemon dueño de los PTY** (detach/attach) con launchd. Modelos: herdr, WezTerm. *(alta)*
- **Imágenes (protocolo kitty)** evaluando `ghostty-vt`; **ligaduras y emoji a color** con cosmic-text. *(alta)*

## Ideas propias (ninguna terminal las tiene, según lo revisado)

- **Costo por PR:** cuánto costó cada PR, sumando las sesiones de todas sus ramas y worktrees. El costo por rama ya está en el sidebar.

## Hecho

- **v0.1:** emulador, pestañas y splits, sidebar de agentes, tokens por sesión, retomado con `claude --resume`, temas con vista previa, mascotas, bienvenida y sugerencias, aviso de versiones, seguridad de pegado y portapapeles, `nictalope.app`.
- **v0.2.0** (publicada desde develop con todo lo de ese momento): v0.2 a v0.4 y Extender del plan de arriba, perfiles de cuenta (Claude + GitHub + git) y reglas open source del repo.
- **Épicas 004 y 005:** ver el plan por versiones de arriba.
- **Ideas propias ya hechas:** detector de choques entre agentes, archivos tocados por sesión, detector de agente atascado, costo por rama, guardia de secretos y grabadora de vuelo.
