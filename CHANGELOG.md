# Changelog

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
- Integración con cauce: el sidebar muestra la tarea que tiene tomada cada agente, lo que espera decisión humana, el inbox y el trabajo recurrente vencido, y ofrece sus recorridos (`/onboard`, `/flow`, `/autobuild`). Es de solo lectura.
- Versionado automático con release-please y etiquetado automático de PRs por área.

### Corregido
- Abierta desde una terminal con Claude Code, nictalope heredaba sus variables internas y los `claude` de los paneles no guardaban la conversación (sin tokens ni retomado). Ahora se limpian al arrancar.
- Al retomar una conversación, el redibujado inicial ya no marca la sesión como terminada ni dispara una notificación falsa.
