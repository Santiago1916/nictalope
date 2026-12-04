# nictalope

[Español](README.md) · **English**

[![CI](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml/badge.svg)](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml) [![MIT License](https://img.shields.io/badge/license-MIT-4ade80)](LICENSE) ![Platforms](https://img.shields.io/badge/macOS%20%C2%B7%20Linux%20%C2%B7%20Windows-131313) [![Release](https://img.shields.io/github/v/release/Santiago1916/nictalope?color=4ade80)](https://github.com/Santiago1916/nictalope/releases/latest)

> *nictálope: one who sees in the dark.*

**A control tower for your AI coding agents.** Run Claude Code, Codex, Gemini, `agy`, opencode, or aider side by side, and nictalope tells you which one is working, which one is done, and which one needs you, with permission requests one click away in the sidebar. It's a lightweight terminal written in Rust, for macOS, Linux, and Windows, with zero telemetry.

![An agent works, asks for permission, gets approved from the «Needs approval» card, and the pet speaks up when it's done](docs/img/demo.en.gif)

<p align="center"><i>The welcome screen's demo agent: it works, asks for permission, you approve it from the «Needs approval» card, and the pet tells you when it's done.</i></p>

## Install

```bash
brew install --cask santiago1916/tap/nictalope
```

On Linux, on Windows, or without Homebrew, grab your system's package from [Releases](https://github.com/Santiago1916/nictalope/releases/latest) or build from source: the steps are in [docs/INSTALL.en.md](docs/INSTALL.en.md). The last step of the welcome screen launches a 30-second demo agent, so you don't need any agent installed to try it.

## Why nictalope

- **Needs approval:** permission requests from every agent land in a sidebar tray with **Allow**, **For session**, and **Deny**, without hunting for the right tab.
- **The exact status of every session:** working, waiting, done, or stuck, with its branch, PR and CI, open ports, and spend so far.
- **Real tokens and quotas:** each session's context and Claude's 5h and 7d quotas in the status bar.
- **Conversations come back:** reopen the app and every pane resumes its session where it left off.
- **Light and yours:** Rust, `egui`, and `alacritty_terminal`, zero telemetry, everything in a `config.toml` that reloads on save.
- **And pets:** 17 pixel-art pets that shake when an agent needs you and celebrate when it's done.

## Documentation

| | |
|---|---|
| [Features and screenshots](docs/FEATURES.en.md) | Everything it does today, with pictures. |
| [Install](docs/INSTALL.en.md) | Releases, building from source, first run, updating, uninstalling, and troubleshooting. |
| [Keyboard shortcuts](docs/SHORTCUTS.en.md) | Default shortcuts on macOS, Linux, and Windows. |
| [Configuration](docs/CONFIG.en.md) | `config.toml`, account profiles, shared MCP, keychain secrets, and cauce. |
| [Layouts](docs/LAYOUTS.md) · [Workflows](docs/WORKFLOWS.md) · [Plugins](docs/PLUGINS.md) · [API](docs/API.md) | Automating and extending it (in Spanish). |
| [Architecture](docs/ARCHITECTURE.md) · [Comparison](docs/COMPARISON.md) | How it's built and how it differs from Warp, Ghostty, iTerm2, WezTerm, and others (in Spanish). |

## Privacy

Zero telemetry. On its own, nictalope only checks GitHub once a day for a new release (`[updates] check = false` disables it); push notifications (`[integrations.push]`) are opt-in, and PR status uses your local `gh` session if signed in (`[sidebar.git] pr = false`). Processes, branches, ports, and token counts are read locally (`.git`, `lsof`/`netstat`, and transcripts on disk). More in [SECURITY.md](SECURITY.md).

## Status

macOS is the main platform; Linux and Windows are in beta, pending full hands-on testing in [#12](https://github.com/Santiago1916/nictalope/issues/12). What's left before v1.0 is in [ROADMAP.md](ROADMAP.md).

## Contributing

Issues and PRs in English or Spanish are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) covers branches (`main` = production, `develop` = active development), the workflow, and Conventional Commits.

[Code review guide](docs/REVIEW.md) · [Project principles](docs/PRINCIPLES.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Security](SECURITY.md) · [CHANGELOG](CHANGELOG.md)

[MIT](LICENSE) License.
