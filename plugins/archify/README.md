# Plugin de Archify

[Archify](https://github.com/tt-a1i/archify) (Apache-2.0) es un *skill* para agentes que convierte un repo, una rama
o una pregunta en un **HTML interactivo y autocontenido** que funciona sin conexión. Este plugin lo trae a nictalope
sin que nada de eso viva en el binario:

- **⌘P › «Archify: instalar en este proyecto»**: instala el skill **solo en el proyecto** (nunca con `--global`)
  para el agente del panel enfocado (Claude Code, Codex, opencode, Cursor o Copilot). Se abre a la derecha, te
  muestra el comando exacto y te pregunta antes de correrlo. `archify-pr` (el compañero para recorrer PRs) no se
  instala por defecto: tiene su propia acción, «Archify: instalar también archify-pr».
- **Pedidos para el agente del panel enfocado** (se pegan como un prompt y pasan por la guardia de secretos):
  - «Archify: diagramar este repo»: un diagrama de arquitectura del repositorio.
  - «Archify: explicar esta rama o PR»: un recorrido de los cambios de la rama actual contra su base.
  - «Archify: diagnóstico de arquitectura»: ciclos de dependencias, acoplamiento y hotspots (soporta Rust).
  - «Archify: responder como página»: te pide la pregunta y el agente la responde como una página.
- **«Abrir diagrama»**: cuando el agente deja un HTML nuevo en `.archify/` (de la carpeta del panel), nictalope te
  avisa con un botón que lo abre en el navegador.
- **Sin chequeo de actualizaciones**: los paneles que abras con el plugin activo llevan
  `ARCHIFY_UPDATE_CHECK_DISABLED=1` y `ARCHIFY_UPDATE_NOTICE_DISABLED=1`.

## Instalarlo

En **⚙ Ajustes › Plugins**, botón **Instalar** al lado de Archify (te muestra lo que va a poder hacer antes de
aprobarlo). Desde la terminal: `nictalope plugin add archify`.

Después, en el panel de tu agente: ⌘P › «Archify: instalar en este proyecto». Necesitas Node 18 o más nuevo
(`npx`); si no está, el script te lo dice. El instalador de skills deja la copia en `.claude/skills/archify` (o
`.agents/skills/archify` para Codex) y un `skills-lock.json` en la raíz del repo: decide si los commiteas. Para quitarlo: el botón **Quitar** en Ajustes, o
`nictalope plugin remove archify` (el skill que quedó en el proyecto, en `.claude/skills/archify` o
`.agents/skills/archify`, se borra a mano o con `npx skills remove archify`).

El formato del manifiesto está en [docs/PLUGINS.md](../../docs/PLUGINS.md).
