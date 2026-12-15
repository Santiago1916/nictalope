# nictalope

[Español](README.md) · **English**

[![CI](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml/badge.svg)](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml) [![MIT License](https://img.shields.io/badge/license-MIT-4ade80)](LICENSE) ![Platforms](https://img.shields.io/badge/macOS%20%C2%B7%20Linux%20%C2%B7%20Windows-131313) [![Release](https://img.shields.io/github/v/release/Santiago1916/nictalope?color=4ade80)](https://github.com/Santiago1916/nictalope/releases/latest)

> *nictálope: one who sees in the dark.*

**A control tower for your AI coding agents.** Run Claude Code, Codex, Gemini, `agy`, opencode, aider, or any of 25 other agents side by side, and nictalope tells you which one is working, which one is done, and which one needs you, with permission requests one click away in the sidebar. It's a lightweight terminal written in Rust, for macOS, Linux, and Windows, with zero telemetry.

![An agent works, asks for permission, gets approved from the «Needs approval» card, and the pet speaks up when it's done](docs/img/demo.en.gif)

<p align="center"><i>The welcome screen's demo agent: it works, asks for permission, you approve it from the «Needs approval» card, and the pet tells you when it's done.</i></p>

## Install

Grab your system's package from [Releases](https://github.com/Santiago1916/nictalope/releases/latest): macOS (universal), Linux, and Windows, each with its `.sha256`. On macOS you can also run:

```bash
brew install --cask santiago1916/tap/nictalope
```

To build from source, update, or uninstall, see [docs/INSTALL.en.md](docs/INSTALL.en.md). The last step of the welcome screen launches a 30-second demo agent, so you don't need any agent installed to try it.

## Why nictalope

- **Needs approval:** permission requests from every agent land in a sidebar tray, without hunting for the right tab.
- **The exact status of every session:** working, waiting, done, or stuck, with its branch, PR and CI, open ports, and spend so far.
- **Real tokens and quotas:** each session's context and Claude's 5h and 7d quotas in the status bar.
- **Conversations come back:** reopen the app and every pane resumes its session where it left off.
- **From agent to PR without leaving:** review the diff, comment per line, commit, push, and open the PR, then hand the review back to the agent.
- **Light and yours:** Rust, `egui`, and `alacritty_terminal`, zero telemetry, everything in a `config.toml` that reloads on save, where every feature can be switched off.

## What it looks like

### Needs approval: approve from the sidebar

When an agent asks for permission, it shows up in the sidebar with **Allow**, **For session**, and **Deny**. If you don't answer, the agent asks in its terminal as usual. It works with Claude Code, Codex, `agy`, and opencode.

<p align="center"><img src="docs/img/approvals-card.webp" width="380" alt="Needs approval card with a Write request"></p>

### Every session in a card

Each card shows the pane's branch (`⧉` for a worktree), whether it has an open PR and how its CI is doing, which ports its processes are listening on (click to open), and how much it has spent. When the conversation passes 80% of its context it offers to send `/compact`, and when the agent goes in circles (the same tool or the same error 4 times, or 20 minutes without editing anything) the card flags it.

![Sidebar cards showing branch, PR and CI status, ports, and cost](docs/img/sidebar-git.webp)

### A real terminal

Under the hood it's `alacritty_terminal`: truecolor, images (kitty and sixel), color emoji, optional ligatures, the kitty keyboard protocol, and mouse support. On top of that:

- **⌘F** searches the whole history, and **⌘↑ / ⌘↓** jump between commands so you can copy one's output.
- **⌘E** puts a label on every visible link, path, hash, or IP: the letter copies it, the capital letter pastes it into the prompt.
- **⌘ + click** opens URLs, and `file:line` in your editor.
- **Ctrl+Space** (or ⌘P) searches actions, sessions, files, themes, and MCP servers.
- **⌘⇧E** opens a composer for long prompts, with `@files` and a prompt library.
- **The secrets guard** masks API keys on screen and warns you before you copy, paste, or send one.

![Quick select: a label over every path, link, hash, and IP](docs/img/hints.webp)

### Review, comment, and open the PR

**⌘⇧R** shows the diff of what the agent did. Click a line to comment on it, and the comments reach the agent in one prompt. **Commit…** picks the files, asks for the message, and commits, pushes, and opens the PR with the repo's template, showing the exact commands first. With the PR open, **From the PR…** gathers unresolved threads, comments, and the log of failing checks, and sends them to the agent.

| Commit, push, and PR | From the PR to the agent |
|---|---|
| ![Commit, push, and PR dialog over the diff](docs/img/ship.webp) | ![PR threads, comments, and a failing check, ready to send to the agent](docs/img/from-pr.webp) |

### Tasks: a worktree with its agent

**⌘⌥N** creates a task from a name or a GitHub issue: a worktree on its own branch, with the `.env` files copied and the agent you pick, and the first prompt ready. Each task is a card with its status, diff, PR, and ports. It survives closing the app and, once the PR is merged, offers to archive it. With **⌘⇧N** you send the same prompt to 2–4 agents, each in its own worktree, and compare their diffs.

<p align="center"><img src="docs/img/task-card.webp" width="340" alt="A task in the sidebar with its branch and the Review, Commit, and Archive buttons"></p>

### Browser with «Pick»

**⌘⇧I** opens your dev server's page in a pane (it's your Chrome, over CDP; nictalope doesn't ship its own browser). With **⌘⇧C** or «Pick» you click an element and send it to the agent with its selector, HTML, the styles that matter, and a screenshot, along with what you want changed.

<p align="center"><img src="docs/img/design-pick.webp" width="480" alt="A button picked in the viewer, with its selector and the What to change? box"></p>

### Let one agent coordinate the rest

Agents drive the terminal from the terminal: they open panes, send commands, read the screen, and hand out work as tasks.

```bash
nictalope split --down -- cargo test                  # a new pane running the tests
nictalope read-screen --pane 3                        # what that pane shows
nictalope task new "Fix the login" --prompt "…"       # a task with its worktree and agent
nictalope wait --pane 4                               # wait for that agent to finish its turn
```

The same actions are available as an MCP server (`nictalope mcp`). Creating tasks is off by default, and you confirm each pane's first one. More in [docs/API.md](docs/API.md).

### And also

A quick terminal on a global hotkey, per-project markdown notes, asciicast recording, usage metrics and a weekly summary, a schedule with keep-awake mode, control from your phone on your local network, per-folder account profiles, 8 themes, 8 designs, 17 pets, Spanish, English, and Portuguese, and screen reader support. Everything, with screenshots, is in [docs/FEATURES.en.md](docs/FEATURES.en.md).

<p align="center"><img src="docs/img/pets.webp" width="520" alt="The pixel-art pets sleeping at the bottom of the sidebar"></p>

## Documentation

| | |
|---|---|
| [Features and screenshots](docs/FEATURES.en.md) | Everything it does today, with pictures. |
| [Install](docs/INSTALL.en.md) | Releases, building from source, first run, updating, uninstalling, and troubleshooting. |
| [Keyboard shortcuts](docs/SHORTCUTS.en.md) | Default shortcuts on macOS, Linux, and Windows. |
| [Configuration](docs/CONFIG.en.md) | `config.toml`, account profiles, shared MCP, keychain secrets, and cauce. |
| [Layouts](docs/LAYOUTS.md) · [Workflows](docs/WORKFLOWS.md) · [Plugins](docs/PLUGINS.md) · [API](docs/API.md) | Automating and extending it (in Spanish). |
| [Architecture](docs/ARCHITECTURE.md) · [Comparison](docs/COMPARISON.md) | How it's built and how it differs from Warp, Ghostty, iTerm2, WezTerm, and others (in Spanish). |

Shortcuts are shown for macOS. On Linux and Windows, `⌘` is `Ctrl+Shift` (and `⌘⇧` is `Ctrl+Shift+Alt`); the full list is in [docs/SHORTCUTS.en.md](docs/SHORTCUTS.en.md).

## Privacy

Zero telemetry. On its own, nictalope only checks GitHub once a day for a new release (`[updates] check = false` disables it); push notifications (`[integrations.push]`) are opt-in, and PR status uses your local `gh` session if signed in (`[sidebar.git] pr = false`). Processes, branches, ports, and token counts are read locally (`.git`, `lsof`/`netstat`, and transcripts on disk). More in [SECURITY.md](SECURITY.md).

## Status

macOS is the main platform; Linux and Windows are in beta, pending full hands-on testing in [#12](https://github.com/Santiago1916/nictalope/issues/12). What's left before v1.0 is in [ROADMAP.md](ROADMAP.md).

## Contributing

Issues and PRs in English or Spanish are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) covers branches (`main` = production, `develop` = active development), the workflow, and Conventional Commits.

[Code review guide](docs/REVIEW.md) · [Project principles](docs/PRINCIPLES.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Security](SECURITY.md) · [CHANGELOG](CHANGELOG.md)

[MIT](LICENSE) License.
