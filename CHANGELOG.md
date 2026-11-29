# Changelog

## [0.3.0](https://github.com/Santiago1916/nictalope/compare/v0.2.0...v0.3.0) (2026-11-29)


### Añadido

* **a11y:** let screen readers read the panes and the controls ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **agy:** answer agy permission prompts from the sidebar ([#42](https://github.com/Santiago1916/nictalope/issues/42)) ([b8257f7](https://github.com/Santiago1916/nictalope/commit/b8257f7216394ab5f64829df928fa6df4120603a))
* **api:** let agents drive the terminal from inside a pane ([#38](https://github.com/Santiago1916/nictalope/issues/38)) ([6e768b8](https://github.com/Santiago1916/nictalope/commit/6e768b879feecd47bbe6ec78e248946ffbbb11a4))
* **cauce:** close claimed tasks from the app with their evidence ([#40](https://github.com/Santiago1916/nictalope/issues/40)) ([2eca371](https://github.com/Santiago1916/nictalope/commit/2eca37135732b0e96f943da7bae1d4c36634f6ed))
* **flight:** add a timeline of what the pane's agent did ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **pet:** add eight new pixel-art pets with their own voices ([2509f54](https://github.com/Santiago1916/nictalope/commit/2509f5412a476a16a898c36ea741c43438d5db7a))
* **plugins:** add the Archify plugin ([2509f54](https://github.com/Santiago1916/nictalope/commit/2509f5412a476a16a898c36ea741c43438d5db7a))
* **quick:** add a quick terminal behind a global hotkey ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **secrets:** mask API keys on screen and warn before they leak ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **settings:** add a settings panel with designs, layouts and live preview ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **settings:** add keys vault, schedule and plugins sections ([2509f54](https://github.com/Santiago1916/nictalope/commit/2509f5412a476a16a898c36ea741c43438d5db7a))
* **sidebar:** keep attempts across restarts and warn on full context ([#39](https://github.com/Santiago1916/nictalope/issues/39)) ([aaf581c](https://github.com/Santiago1916/nictalope/commit/aaf581c6e5e04fd0c90264286d29399d35029ad3))
* **sidebar:** show branch, PR, ports and branch cost per pane ([#41](https://github.com/Santiago1916/nictalope/issues/41)) ([2dd80ab](https://github.com/Santiago1916/nictalope/commit/2dd80abd9da30054f3311ddddf73921b92fb38d4))
* **stuck:** flag agents that go in circles in the sidebar ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **terminal:** add OSC 133 shell marks and styled underlines ([#43](https://github.com/Santiago1916/nictalope/issues/43)) ([093a907](https://github.com/Santiago1916/nictalope/commit/093a907b0f3f9b6a49314491e75025f6fb1e9e13))
* **terminal:** show thumbnails of pasted images next to their marker ([2509f54](https://github.com/Santiago1916/nictalope/commit/2509f5412a476a16a898c36ea741c43438d5db7a))
* **ui:** add a shared ui kit with real bold titles ([2509f54](https://github.com/Santiago1916/nictalope/commit/2509f5412a476a16a898c36ea741c43438d5db7a))
* **unattended:** add stay-awake mode and timed agent triggers ([2509f54](https://github.com/Santiago1916/nictalope/commit/2509f5412a476a16a898c36ea741c43438d5db7a))
* **window:** translucent background with optional macOS blur ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))


### Corregido

* **app:** keep agent alerts flowing while the window is hidden ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **keys:** stop next theme and new Claude tab from clashing off macOS ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **security:** harden the agent API, agy prompts and notifications ([#52](https://github.com/Santiago1916/nictalope/issues/52)) ([d5577ac](https://github.com/Santiago1916/nictalope/commit/d5577ac9d321dd02d8f0af4d4f88526ce359a395))


### Documentación

* document epic 006 in the README and roadmap ([2509f54](https://github.com/Santiago1916/nictalope/commit/2509f5412a476a16a898c36ea741c43438d5db7a))
* document epics 004 and 005 in the README and roadmap ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* refresh the terminal comparison against develop ([a619433](https://github.com/Santiago1916/nictalope/commit/a619433b76480271627c04abcbee7bb58b35bddf))

## [0.2.0](https://github.com/Santiago1916/nictalope/compare/v0.1.0...v0.2.0) (2026-11-29)


### Añadido

* **attempts:** same prompt to N agents in worktrees and compare ([#31](https://github.com/Santiago1916/nictalope/issues/31)) ([9994486](https://github.com/Santiago1916/nictalope/commit/99944860868ec190888e0b9c7fb81463db443032))
* **bridge:** exact agent status, approvals inbox and real quotas via Claude hooks ([#17](https://github.com/Santiago1916/nictalope/issues/17)) ([262f6ee](https://github.com/Santiago1916/nictalope/commit/262f6ee4250b8c6a82c763b35653893fd018c415))
* **bridge:** feed Codex, agy and opencode into the hook state ([#27](https://github.com/Santiago1916/nictalope/issues/27)) ([2ceb714](https://github.com/Santiago1916/nictalope/commit/2ceb7147a5d914e112a82989bd30828d2ebd5729))
* **cauce:** find sibling sidecars and claim tasks from the sidebar ([#24](https://github.com/Santiago1916/nictalope/issues/24)) ([d64aee6](https://github.com/Santiago1916/nictalope/commit/d64aee6067ab342c7c67dd4981fc14ade81e9810))
* **cauce:** show cauce tasks and pending decisions in the sidebar ([#13](https://github.com/Santiago1916/nictalope/issues/13)) ([9d84fe8](https://github.com/Santiago1916/nictalope/commit/9d84fe84b8b17f06113f0a84d8954e7799933ccf))
* **composer:** write long prompts with [@files](https://github.com/files), a library and history ([#22](https://github.com/Santiago1916/nictalope/issues/22)) ([61556fa](https://github.com/Santiago1916/nictalope/commit/61556faf6522e2100fd85f7ba879e1006e417232))
* **ide:** let Claude Code use nictalope as its IDE ([#28](https://github.com/Santiago1916/nictalope/issues/28)) ([6b21c45](https://github.com/Santiago1916/nictalope/commit/6b21c450907f2ca2e77df971a32688791be9b27a))
* **mcp:** share MCP servers across agents and keep secrets in the keychain ([#16](https://github.com/Santiago1916/nictalope/issues/16)) ([a004025](https://github.com/Santiago1916/nictalope/commit/a004025124b8063501d2c9d8cfe650ed0d098234))
* **orchestrate:** broadcast, prompt queue, relay and project layouts ([#26](https://github.com/Santiago1916/nictalope/issues/26)) ([b13e291](https://github.com/Santiago1916/nictalope/commit/b13e291ece09110df3476c6a3099ca1d2c2d85bb))
* **plugins:** declarative plugins and a Playwright example ([#25](https://github.com/Santiago1916/nictalope/issues/25)) ([c1a0504](https://github.com/Santiago1916/nictalope/commit/c1a0504e72ffd838424d35e78d0369cfd00f32bd))
* **reader:** read the agent's answers as markdown ([#23](https://github.com/Santiago1916/nictalope/issues/23)) ([c0704e3](https://github.com/Santiago1916/nictalope/commit/c0704e37810e68ad49cbb32d1b7af7e674048a15))
* **record:** record panes as asciicast and share session cards ([#29](https://github.com/Santiago1916/nictalope/issues/29)) ([3862532](https://github.com/Santiago1916/nictalope/commit/38625320246dcd80d8aadac308e723526f52c56f))
* **review:** review the agent's diff and send line comments back ([#21](https://github.com/Santiago1916/nictalope/issues/21)) ([cd05cd7](https://github.com/Santiago1916/nictalope/commit/cd05cd753836b9251df7a42e9a9d617b9a24da41))
* saved workflows and a usage metrics panel ([#30](https://github.com/Santiago1916/nictalope/issues/30)) ([191d0a9](https://github.com/Santiago1916/nictalope/commit/191d0a99667c47a0dbb1e1aaf4e54d6965574d28))
* **terminal:** add history search, clickable links, quick select and file drop ([#19](https://github.com/Santiago1916/nictalope/issues/19)) ([d5dc4da](https://github.com/Santiago1916/nictalope/commit/d5dc4da479e329c7caa6431d52ed3a083c2553d4))
* **terminal:** speak the kitty keyboard protocol and report the mouse to TUIs ([#20](https://github.com/Santiago1916/nictalope/issues/20)) ([22a25fc](https://github.com/Santiago1916/nictalope/commit/22a25fc377489b686fefc13cbb876c53bffe3f60))
* **ui:** add a quick search bar and Spanish, English and Portuguese ([#15](https://github.com/Santiago1916/nictalope/issues/15)) ([92becfc](https://github.com/Santiago1916/nictalope/commit/92becfc57c30f76b02e0302fd2bde80f81726e0b))


### Corregido

* **ci:** ignore the squash suffix when checking commit length ([#34](https://github.com/Santiago1916/nictalope/issues/34)) ([e90d473](https://github.com/Santiago1916/nictalope/commit/e90d4735f7db7552f2dc4b2e83e8ac6dacc5f83d))


### Documentación

* add a screenshot gallery to the README ([#18](https://github.com/Santiago1916/nictalope/issues/18)) ([1a0995a](https://github.com/Santiago1916/nictalope/commit/1a0995ac92d86f0100abdf692d0a9597d6f58c94))
* **roadmap:** mark v0.3 and v0.4 as done ([#32](https://github.com/Santiago1916/nictalope/issues/32)) ([6823a6c](https://github.com/Santiago1916/nictalope/commit/6823a6c2fd41b5c3ee23521ade85d37b890aab33))

## [0.1.0] - 2026-11-28

Primera versión pública.

### Añadido
- Vista dividida como en el navegador: arrastrar una pestaña o una sesión del sidebar al terminal, o usar el clic derecho, y devolver un panel a su propia pestaña.
- Perfiles de cuenta: cada perfil junta una cuenta de Claude (`CLAUDE_CONFIG_DIR`), una de GitHub (token de `gh` solo en sus paneles) y una identidad de git. Se elige al abrir la sesión o según la carpeta.
- Etiqueta del perfil en el sidebar y en la barra de estado.
- `NICTALOPE_CONFIG` y `NICTALOPE_DATA_DIR` para usar otra config o carpeta de estado.
- Comparación con otras terminales en `docs/COMPARISON.md` y principios del proyecto en `docs/PRINCIPLES.md`.
- Ramas `main` (producción) y `develop` (desarrollo) protegidas, con code review obligatorio y guía de revisión.
- Sección de instalación completa en el README: requisitos, release, primer uso, actualizar, desinstalar y problemas comunes.
- Reglas de commits (Conventional Commits) con hook local y verificación en PRs, plantillas de issues y PRs, Dependabot y workflow de releases.
- Terminal con pestañas y splits, emulador de `alacritty_terminal`, IME y teclado español seguro.
- Sidebar de agentes con estado Working / Waiting / Done, búsqueda, filtros y notificaciones de macOS.
- Tokens por sesión de Claude Code y retomado de conversaciones con `claude --resume`.
- Mascotas en pixel art que reaccionan a los agentes, también dibujadas por el usuario.
- Bienvenida, sugerencias con acción de un clic y vista previa de temas en vivo.
- 8 temas, con el negro minimalista por defecto; config TOML con recarga en caliente.
- Aviso de nuevas versiones (opt-out), confirmación de pegado de varias líneas y control de OSC 52.
- `scripts/install.sh` arma e instala `nictalope.app` con ícono.

- Funciona en macOS (Apple Silicon e Intel), Linux y Windows. En Linux/Windows los atajos usan Ctrl+Shift y Ctrl+C interrumpe salvo que haya selección. Instaladores para cada sistema, releases con paquetes para los tres y CI en los cuatro.
- Versionado automático con release-please y etiquetado automático de PRs por área.

### Corregido
- Abierta desde una terminal con Claude Code, nictalope heredaba sus variables internas y los `claude` de los paneles no guardaban la conversación (sin tokens ni retomado). Ahora se limpian al arrancar.
- Al retomar una conversación, el redibujado inicial ya no marca la sesión como terminada ni dispara una notificación falsa.
