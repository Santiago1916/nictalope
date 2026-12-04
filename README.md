# nictalope

**Español** · [English](README.en.md)

[![CI](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml/badge.svg)](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml) [![Licencia MIT](https://img.shields.io/badge/licencia-MIT-4ade80)](LICENSE) ![Plataformas](https://img.shields.io/badge/macOS%20%C2%B7%20Linux%20%C2%B7%20Windows-131313) [![Release](https://img.shields.io/github/v/release/Santiago1916/nictalope?color=4ade80)](https://github.com/Santiago1916/nictalope/releases/latest)

> *nictálope: que ve en la oscuridad.*

**La torre de control de tus agentes de IA.** Pon a trabajar a Claude Code, Codex, Gemini, `agy`, opencode o aider en paralelo y nictalope te dice cuál trabaja, cuál terminó y cuál te necesita, con el permiso a un clic desde el sidebar. Es una terminal liviana hecha en Rust, para macOS, Linux y Windows, sin telemetría.

![Un agente trabaja, pide permiso, se aprueba desde la tarjeta «Te necesitan» y la mascota avisa cuando termina](docs/img/demo.gif)

<p align="center"><i>El agente de demostración de la bienvenida: trabaja, pide permiso, lo apruebas desde la tarjeta «Te necesitan» y la mascota avisa cuando termina.</i></p>

## Instalar

```bash
brew install --cask santiago1916/tap/nictalope
```

En Linux, en Windows o sin Homebrew, baja el paquete de tu sistema en [Releases](https://github.com/Santiago1916/nictalope/releases/latest) o compila desde el código: los pasos están en [docs/INSTALL.md](docs/INSTALL.md). El último paso de la bienvenida lanza un agente de demostración de 30 segundos, así que no necesitas tener ninguno instalado para probarla.

## Por qué nictalope

- **Te necesitan:** los pedidos de permiso de todos tus agentes llegan a una bandeja en el sidebar con **Permitir**, **En la sesión** y **Denegar**, sin buscar en qué pestaña están.
- **El estado exacto de cada sesión:** trabajando, esperando, lista o atascada, con su rama, su PR y la CI, los puertos abiertos y lo que lleva gastado.
- **Tokens y cuotas reales:** el contexto de cada sesión y las cuotas de 5 h y 7 días de Claude en la barra de abajo.
- **Las conversaciones vuelven:** al reabrir la app, cada panel retoma su sesión donde quedó.
- **Liviana y tuya:** Rust, `egui` y `alacritty_terminal`, sin telemetría, con todo en un `config.toml` que se recarga al guardar.
- **Y mascotas:** 17 en pixel art que tiemblan cuando un agente te pide algo y celebran cuando termina.

## Documentación

| | |
|---|---|
| [Funciones y capturas](docs/FEATURES.md) | Todo lo que hace hoy, con imágenes. |
| [Instalar](docs/INSTALL.md) | Releases, compilar, primer uso, actualizar, desinstalar y problemas comunes. |
| [Atajos de teclado](docs/SHORTCUTS.md) | Los atajos por defecto en macOS, Linux y Windows. |
| [Configuración](docs/CONFIG.md) | `config.toml`, perfiles de cuenta, MCP compartido, bóveda de secretos y cauce. |
| [Distribuciones](docs/LAYOUTS.md) · [Flujos](docs/WORKFLOWS.md) · [Plugins](docs/PLUGINS.md) · [API](docs/API.md) | Para automatizar y extender. |
| [Arquitectura](docs/ARCHITECTURE.md) · [Comparativa](docs/COMPARISON.md) | Cómo está hecha y en qué se diferencia de Warp, Ghostty, iTerm2, WezTerm y otras. |

## Privacidad

Sin telemetría. Por su cuenta solo consulta una vez al día si hay release nuevo en GitHub (`[updates] check = false` lo apaga); los avisos push (`[integrations.push]`) son opt-in y el estado de PR usa tu `gh` local si tienes sesión (`[sidebar.git] pr = false`). Procesos, ramas, puertos y tokens se leen en local (`.git`, `lsof`/`netstat` y los transcripts en tu disco). Más en [SECURITY.md](SECURITY.md).

## Estado

macOS es la plataforma principal; Linux y Windows están en beta, pendientes de prueba manual completa en [#12](https://github.com/Santiago1916/nictalope/issues/12). Lo que falta para la v1.0 está en [ROADMAP.md](ROADMAP.md).

## Contribuir

Issues y PRs en español o inglés. [CONTRIBUTING.md](CONTRIBUTING.md) explica las ramas (`main` = producción, `develop` = desarrollo), el flujo y Conventional Commits.

[Guía de code review](docs/REVIEW.md) · [Principios del proyecto](docs/PRINCIPLES.md) · [Código de conducta](CODE_OF_CONDUCT.md) · [Seguridad](SECURITY.md) · [CHANGELOG](CHANGELOG.md)

Licencia [MIT](LICENSE).
