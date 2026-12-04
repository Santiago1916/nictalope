# nictalope

[Español](README.md) · **English**

[![CI](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml/badge.svg)](https://github.com/Santiago1916/nictalope/actions/workflows/ci.yml) [![MIT License](https://img.shields.io/badge/license-MIT-4ade80)](LICENSE) ![Platforms](https://img.shields.io/badge/macOS%20%C2%B7%20Linux%20%C2%B7%20Windows-131313) [![Release](https://img.shields.io/github/v/release/Santiago1916/nictalope?color=4ade80)](https://github.com/Santiago1916/nictalope/releases/latest)

> *nictálope: one who sees in the dark.*

A terminal for macOS, Linux, and Windows written in Rust (`egui` + `alacritty_terminal`), built for working with AI agents (Claude Code, Codex, Antigravity `agy`, Gemini, opencode, aider…). Lightweight, telemetry-free, and configurable end to end. Issues and PRs in English or Spanish are welcome.

![nictalope: Claude Code on the left, tests on the right, and the sidebar with sessions, claimed cauce task, profile, and pets](docs/img/hero.webp)

<p align="center"><i>Claude Code working side by side with tests. The sidebar shows every session with its exact status, its claimed task in cauce, and its account profile, while the status bar below shows live 5h and 7d quotas.</i></p>

## Tour

### Needs approval: approve from the sidebar
When an agent asks for permission, it shows up in the sidebar with **Allow**, **For session**, and **Deny**—without hunting for which tab it is in. If you don't respond there, you can still answer in the agent's terminal as usual.

<p align="center"><img src="docs/img/approvals-card.webp" width="380" alt="Needs approval card with a Write request"></p>

![Claude asks for permission to create a file and nictalope shows it in the tray](docs/img/approvals.webp)

### Branch, PR, ports, and context on every card
Each sidebar card shows:
- which branch the pane is on (`⧉` if it is a worktree);
- whether that branch has an open PR and how its CI is doing (`✓` `✗` `●`); clicking the PR opens it on GitHub;
- which ports its processes are listening on; clicking one opens `http://localhost:PORT`;
- how much Claude has spent on that branch.

Everything is polled in the background (the PR via `gh`, if you are signed in), and each item can be turned off under `[sidebar.git]`.

When a conversation passes 80% of its context window (`[sidebar] context_warn`), the card warns in orange and offers to send `/compact`. Every project folder in the sidebar also has a **＋** button (or right-click › *New Claude session here*).

![Sidebar cards showing branch, PR and CI status, ports, and cost](docs/img/sidebar-git.webp)

### Warns when an agent is spinning in circles
nictalope incrementally reads each Claude Code session transcript and flags the card when the agent gets stuck in the current turn:
- the same tool with the same input 4 times;
- the same error 4 times (normalizing numbers, timestamps, and temp paths);
- 150k output tokens or 20 minutes without editing any file.

Right-click to send “Stop and tell me what you tried and what failed.” or ignore the warning. It clears automatically as soon as the agent edits a file or starts a new turn. Thresholds are configured under `[stuck]`.

![Stuck agent card showing why the warning triggered](docs/img/stuck-agent.webp)

### Find anything with Ctrl+Space
Actions, sessions, files, themes, layouts, pets, languages, workflows, plugins, secrets, and MCP servers (`Ctrl+Space` or `⌘P`). Supports prefixes (`>` actions, `@` sessions, `/` files, `#` themes); selecting a file inserts `@path` when Claude is running in the pane, or pastes the path in a shell.

| Files | Themes |
|---|---|
| ![Command palette showing files under src](docs/img/palette.webp) | ![Command palette filtering themes](docs/img/palette-themes.webp) |

### Search, open, and copy without leaving the keyboard
- **⌘F** searches full scrollback history with a match counter (`Enter` older, `⇧Enter` newer).
- **⌘ + click** (`Ctrl + click` on Linux/Windows) opens URLs and OSC 8 links in your browser, and `file:line:column` in your editor (VS Code, Cursor, Zed, or `[terminal] editor`).
- **⌘E** places a label over every visible link, path, hash, or IP: type the letter to copy it, or uppercase to paste it into the prompt.
- **Drag files or images** onto a pane to paste their escaped path into the prompt.
- **See what you pasted:** when you paste an image (`⌃V` or `⌘V`) or drop it onto a pane, a bottom strip shows it while your prompt is unsubmitted and its thumbnail appears above the `[Image #1]` marker; hover to enlarge and click to open (Settings › Window or `[terminal] image_previews` and `image_strip`).

![History search with highlighted matches](docs/img/search.webp)

![Quick select: a label over every path, link, hash, and IP](docs/img/hints.webp)

![Thumbnails of two pasted images above their [Image #1] and [Image #2] markers, with the first enlarged](docs/img/image-previews.webp)

![Bottom strip of unsubmitted pasted images below the prompt, with hover preview](docs/img/image-strip.webp)

### Jump between commands and copy their output
nictalope recognizes OSC 133 prompt marks, and in zsh and bash injects them automatically without touching your `~/.zshrc` or `~/.bashrc` (`[shell] integration = false` disables it).
- **⌘↑ and ⌘↓** jump to the previous or next prompt.
- **⌘⇧G** copies the last command's output; **right-click** copies the output of the command under the pointer, even up in scrollback.
- If a command takes longer than 15s while you are in another window, nictalope notifies you when it finishes with its exit code (`[shell] notify_after_secs`).
- Renders curly, double, dotted, and dashed underlines in their own color.

![Prompt marks: jumping between commands and copying command output](docs/img/shell-marks.webp)

### Mask API keys before they leak
Locally detects GitHub, OpenAI, Anthropic, AWS, Slack, Google, and Stripe keys, PEM private keys, JWTs, and `*_KEY=value` / `TOKEN` / `SECRET` / `PASSWORD` assignments with high-entropy values, and renders them masked (`ghp_••••2Ua4`).
- **⌘⌥V** (or `⌘ + click` on a secret) reveals them briefly.
- Before copying, pasting, or sending one to an agent (composer, broadcast, plugin actions, `nictalope send`), nictalope asks for confirmation and offers to send it masked.
- `nictalope read-screen`, screen readers, and notifications also receive them masked. Configure with `mask` and `warn` under `[secrets]`.

![Secrets guard: a masked key on screen and the confirmation prompt before pasting](docs/img/secret-guard.webp)

### Review agent changes and comment inline
**⌘⇧R** (or right-click › *Review changes*) opens a diff of everything changed in the repo since the Claude session started, including already committed changes (for other agents or shells, it diffs against `HEAD`). Files touched by that agent come first, with a dedicated filter.
- **Click a line** to add a comment (drafts are kept per pane); **double-click** to open it in your editor.
- **Send to agent** sends all your comments in a single prompt with `file:line` and the code snippet.

![Review changes view with inline comments](docs/img/review.webp)

### Write long prompts without fighting the TUI
**⌘⇧E** opens a multiline composer over the pane:
- **`@` mentions files** with fuzzy search; if text was selected in the terminal, it starts quoted.
- **Library** (`~/.config/nictalope/prompts/*.md`, plugin prompts, and Claude `/name` commands) and sent prompt **history**.
- **⌘⏎ sends** (or **Queue** while the agent is working); **Esc** keeps the draft for that pane.

![Prompt composer with @file mention](docs/img/compose.webp)

### Read responses as Markdown and inspect the timeline
- **Markdown reader (⌘⇧M):** renders Claude's responses with headings, tables, and full code blocks with a copy button (`←` / `→` step between turns, updating live).
- **Flight recorder (⌘⇧L):** plots the session as a timeline (working, waiting, and idle spans; every tool call with command, duration, and failure status; your messages and per-turn tokens). Clicking a message opens that turn in the reader.

![Markdown reader showing a table and code block](docs/img/reader.webp)

![Flight recorder: timeline of a Claude session](docs/img/flight.webp)

### nictalope as a Claude IDE and bridge for Codex, agy, and opencode
`claude` launched inside nictalope gets hooks, `statusLine` (`--settings`, without touching your `settings.json`), and a local WebSocket server (`~/.claude/ide/`, so `/ide` shows “nictalope”):
- **Exact status, live quotas (5-hour and 7-day), tasks, subagents, and background sessions** (`claude agents`, with a button for `claude attach`), plus a heads-up when two panes edit the same file and optional mobile push notifications via [ntfy](https://ntfy.sh) (`[integrations.push]`).
- **Native IDE diffs and context:** with `--permission-mode default`, every edit arrives as a native diff with **Accept** (`⌘⏎`) and **Reject** (`⌘⌫`); **⌘⌥K** sends your terminal selection or a review line to Claude (`[integrations.claude]`).
- **Codex, `agy`, and `opencode`** share the same bridge without touching their global config (`[integrations.agents]`): `-c` hooks for Codex, a temp directory via `--add-dir` for `agy`, and an environment plugin for `opencode`. All three report status, edited files, last message, per-session tokens and cost, and permission requests under “Needs approval” (`agy` via `OSC 7501`, verifying that it matches the on-screen prompt before displaying or answering it; its menu is read by structure, in English, Spanish, or Portuguese).

![Claude diff inside nictalope with Accept and Reject](docs/img/claude-ide.webp)

![An agy permission request in the Needs approval tray](docs/img/agy-approvals.webp)

### Agents can drive the terminal
From any pane, an agent or script can split panes, send input, read screen output, trigger notifications, and list open panes:

```bash
nictalope split -- npm run dev                # open a pane beside this one and print its id
nictalope send --pane 5 --enter "npm test"    # type text and press Enter
nictalope read-screen --pane 5 --lines 100    # read screen and scrollback as plain text
nictalope notify "Done" "tests pass"          # system notification
nictalope list --json                         # list open panes
```

Traffic stays on localhost (`127.0.0.1`) and **every pane gets its own token** on launch (revoked when closed), so no pane can impersonate another. Reading or typing into other panes is off by default (`read_other_panes = false`, `send_other_panes = false`; child panes created by that same pane via `nictalope split` count as its own) and can be changed in **⚙ Settings › Privacy** or `[api]`. Details in [docs/API.md](docs/API.md).

![An agent splits a pane, runs tests, and reads the output](docs/img/api.webp)

### Orchestration, parallel attempts, and project layouts
- **Broadcast, queue, and relay:** `⌘ + click` (`Ctrl + click` on Linux/Windows) selects sidebar cards to send them the same text after confirmation; the composer queues prompts while an agent is busy; right-click › *Send last response to…* forwards it to another pane.
- **Project layouts (`.nictalope.toml`):** tabs, splits, commands, and account profile ready to open from the sidebar after reviewing and trusting the file ([docs/LAYOUTS.md](docs/LAYOUTS.md)).
- **Verify after each turn:** with `[verify] command = "cargo test -q"` in a trusted `.nictalope.toml`, nictalope runs the check in the background whenever an agent finishes a turn; if it fails, one click sends the tail of the output—with secrets masked—back to the agent.
- **Per-turn checkpoints:** at the start of every turn in any agent, nictalope snapshots the working tree under `refs/nictalope/checkpoints` without touching your index, branch, or stash; restore any checkpoint with a preview from the flight recorder or pane menu. Each session keeps 20, and sessions with no turns in 14 days are deleted, also in repos you stop using (`nictalope checkpoints prune [--all] [--dry-run]` does it by hand).
- **Per-pane spend brake (`[budget] session_usd`):** using the cost from Claude, Codex, `agy`, or `opencode`, warns at 80%, and at 100% puts the session on hold (permissions, queue, relays, and `nictalope send`) until you raise the budget or choose “Continue”.
- **Send same prompt to multiple agents (⌘⇧N):** runs the same task across 2–4 agents (Claude, Codex, `agy`, `opencode`), each in its own worktree (`<repo>-intentos/<slug>-<n>`, branch `intento/<slug>-<n>`). Compare their diffs, merge the winner (`git merge --no-ff`) after previewing the exact git commands, and discard the rest; attempt groups survive restarts. Merging also offers to remove the winner's worktree, and **Clean up old attempts** (palette, or “Review” next to the `<repo>-intentos` size in the metrics panel) lists attempts idle for 14 days or more, pre-selects only merged ones, and shows the commands before removing anything.

![Project layout with Claude, dev server, and tests](docs/img/layout-proyecto.webp)

![Comparing attempts across multiple agents](docs/img/intentos.webp)

### Record, share, workflows, and metrics
- **Record (⌘⇧O) and share:** records the pane in [asciicast v2](https://docs.asciinema.org/manual/asciicast/v2/) to `~/Movies/nictalope` (`~/Videos/nictalope` on Linux/Windows; keystrokes are excluded unless `[recording] input = true`). “Share this session” saves to `~/Pictures/nictalope` and copies a PNG card to your clipboard with the agent, model, duration, tokens, cost, changed files, and pet.
- **Saved workflows:** parameterized commands with `{{parameters}}` in `~/.config/nictalope/workflows/` or `.nictalope/workflows/` in the repo, runnable from `⌘P` ([docs/WORKFLOWS.md](docs/WORKFLOWS.md)).
- **Metrics (⌘⇧U):** indexes transcripts from `~/.claude` and every profile in the background to break down tokens and estimated cost by day, project, model, agent, and profile, with 5-hour and 7-day windows (`[metrics.prices]`).

![Session share card](docs/img/share-card.webp)

![Claude Code usage metrics](docs/img/metrics.webp)

### Plugins: extend it without the bloat
A plugin is a folder with a `plugin.toml` under `~/.config/nictalope/plugins/` ([docs/PLUGINS.md](docs/PLUGINS.md)). No scripting runtime: it declares external commands, actions or agent prompts (`prompt` / `ask`) in `⌘P`, MCP servers, composer library prompts, event hooks (`stop`, `file_edit`, `permission`), status bar segments, `env` variables, and generated file patterns (`[[outputs]]`) to offer opening them when ready. Nothing runs without your explicit approval (re-validated whenever any file changes).

```bash
nictalope plugin add playwright   # bundled: playwright and archify (also accepts a folder or git URL)
nictalope plugin add archify
nictalope plugin list             # also: approve | enable | disable | revoke | remove <name>
```

**Playwright** adds UI test runs, `codegen`, opening the latest report, and headless `@playwright/mcp` with a built-in CDP live browser panel (`⌘⇧I`, `[browser]`) where you can inspect and interact with the agent's page, `localhost`, `playwright test --ui`, or `show-report` without external browser windows. **[Archify](https://github.com/tt-a1i/archify)** installs the skill into the current project only and asks the agent for interactive HTML diagrams of the repo, the branch, or a question—offering a button to open the HTML as soon as it is written. Manage plugins from **⚙ Settings › Plugins** as well.

![Playwright actions in the command palette](docs/img/plugins.webp)

### Quick terminal on a global shortcut
A system-wide shortcut (`⌃\`` by default; `Ctrl+\`` on Linux/Windows) drops a terminal down from the top edge of the screen over any app, and pressing it again returns focus to where you were (`Esc` also hides it when the shell is idle at its prompt). Disabled by default so it won't shadow other apps' shortcuts: enable it and record a custom shortcut (e.g. `⌥Space`) in **⚙ Settings › Privacy** or `[quick_terminal]`. Even while disabled, you can open it from `⌘P`. Requires no Accessibility permissions on macOS; on Linux it works on both X11 and Wayland (via the XDG `GlobalShortcuts` portal in GNOME, KDE, or Hyprland; if the desktop doesn't offer it, nictalope tells you). It slides in and out in 180 ms (honors macOS «Reduce motion»; `[quick_terminal] animate = false` makes it instant).

![Quick terminal dropping down from the top of the screen](docs/img/quick-terminal.webp)

### Live settings, designs, and layouts
**⚙ Settings** (`⌘,`) brings together nine sections: **Design** (8 bundled designs—Nictalope, Paper, Neon, Minimal, Glass, Retro, Nordic, and Pastel—previewed live across the whole window on hover), **Layout** (Classic, Focus, Compact, Sidebar on the right, Featured, Columns, 2×2 Grid, and Stack, applied to the current tab or to new tabs via `[layout] default`), **Colors**, **Pet**, **Window**, **Privacy**, **Keys**, **Schedule**, and **Plugins**. Clicking “Save” updates only the keys you touched in `config.toml`, preserving your comments; `Esc` reverts.

![Settings view showing the design gallery](docs/img/settings.webp)

![Featured layout with three panes and the layout gallery](docs/img/layouts.webp)

**Compact** turns the sidebar into an icons-only rail (`[sidebar] style = "rail"`, `⌘⌥B` toggles it with the full one): one row per pane with the agent icon in its status color (working, waiting on you, done, stuck, high context, needs permission), a dot when it needs you, and the full card in the tooltip; it honors `side` and translucency.

![Icons-only rail with seven panes in different states: idle, working, needs permission, done, high context, stuck, and waiting](docs/img/sidebar-rail.webp)

### Schedule and Stay awake
Model 5-hour usage windows start with your first message. With `[[schedule]]`, nictalope sends a short prompt at a scheduled time: in `mode = "oneshot"` it runs a lightweight headless call without tools or MCP (`claude -p` with haiku, honoring the profile); in `mode = "pane"` it opens a new pane in that folder without touching existing panes. If the app was closed or the computer was asleep past `grace_mins`, the run is marked “skipped” (never fires late), and if multiple windows are open, only one fires triggers. The **Schedule** view (`⌘P` or Settings › Schedule) shows your workday, the 5-hour windows, the next run, and “Run now”; via CLI: `nictalope schedule list | run <name or id>` (`run` only for `oneshot` triggers).

**Stay awake** (`☕` in the status bar, Settings › Schedule, or `[awake] mode = "off" | "on" | "auto"`; clicking the `☕` cycles off → on → auto, and while it is active it shows as an accent-colored «☕ awake» pill) prevents idle sleep while an agent is working or a scheduled trigger is coming up (IOKit on macOS, `SetThreadExecutionState` on Windows, `systemd-inhibit` on Linux) and releases automatically when turned off or when nictalope quits.

![Schedule view showing your workday and 5-hour windows](docs/img/schedule.webp)

### Transparency, themes, pets, languages, and screen readers
- **Translucent background:** `[window] opacity` from `0.3` to `1.0` (0–70% transparency in Settings › Window) while keeping text opaque; `blur = true` blurs the background on macOS and on Windows 11 22H2+ (Acrylic or Mica via `[window] backdrop`; Windows 10 and Linux get opacity only), and on Linux/Windows enabling it or lowering opacity below `1.0` for the first time prompts for a restart.
- **8 live themes (`⌘⌥T`):** `nictalope` (default), `grafito`, `tokyo-night`, `catppuccin-mocha`, `gruvbox-dark`, `dracula`, `nord`, and `github-light`, overridable via `[colors]`.
- **13 pixel-art pets:** `buho`, `gato`, `zorro`, `fantasma`, `robot`, `perro`, `pinguino`, `rana`, `pulpo`, `capibara`, `ajolote`, `mapache`, and `dragon`. They react to agent activity, speak in their own voice when clicked, and support custom sprites via `[[pet.custom]]`.
- **Four-step welcome and languages:** language (Spanish, English, or Portuguese, `[ui] language`) and what the app does with your platform's shortcuts, a design with live preview, a pet, and a button for each installed agent (Claude Code, Codex, `agy`, opencode, Gemini). Bring it back with `⌘P` › *Show welcome screen*.
- **Steady cursor:** the cursor does not blink or flicker even when a program keeps hiding and showing it (a spinner); `[terminal] cursor_blink = true` makes it blink gently every 530 ms, staying solid while you type.
- **Accessibility:** exposes every pane and control to VoiceOver, Narrator, and Orca via AccessKit (`[ui] accessibility = "auto" | "on" | "off"`), honoring masked secrets.

![Translucent window showing the desktop behind it](docs/img/translucent.webp)

![Four themes side by side](docs/img/themes.webp)

<p align="center"><img src="docs/img/pets.webp" width="520" alt="All thirteen pixel-art pets sleeping at the bottom of the sidebar"></p>

![First step of the welcome: language and what nictalope does, with its shortcuts](docs/img/welcome.webp)

## What it does today

- **Modern emulator and input:** `alacritty_terminal` with ANSI/256/truecolor, inline images via the kitty graphics protocol and sixel (`[images]`), color emoji and opt-in ligatures (`[font] ligatures`), true bold, styled and colored underlines, scrollback, double/triple-click selection, bracketed paste, IME dead keys (`´ ¨ ñ`), kitty keyboard protocol (unambiguous `⇧⏎`, `Esc`, `Tab`, and `Ctrl+letter`), and SGR mouse (`⇧ + drag` always selects).
- **Desktop notifications from the terminal:** programs can send notifications with OSC 9, 99 and 777 (at most 3 in a row per pane, with the pane number in front of the title so nothing can pose as nictalope; `[notify] osc = false` turns them off).
- **On-screen navigation:** OSC 133 prompt marks (`⌘↑`/`⌘↓`, `⌘⇧G`, long-command notifications), history search (`⌘F`), OSC 8 links and `file:line` (`⌘ + click`), quick select (`⌘E`), file and image drag-and-drop, and thumbnails above `[Image #1]`.
- **Panes and window:** reorderable tabs, draggable splits, side-by-side view by dropping tabs or sidebar cards onto any edge, built-in CDP browser inspector (`⌘⇧I`), project-scoped and global Markdown notes and checklists (`⌘⇧J`), toggleable system & storage metrics panel (live RAM/CPU per pane, open project disk usage highlighting `target/` and `node_modules/`, confirmed cleanup of caches and leftover temp files, and session uptime, dockable right or left with `⇄`), 8 layouts (`[layout] default`), per-repo layouts (`.nictalope.toml`), global quick terminal (`[quick_terminal]`), and translucent background with blur on macOS and Windows 11.
- **Agents and continuity:** detects `claude`, `codex`, `agy`, `gemini`, `opencode`, `aider`, `cursor-agent`, and `copilot` (including under node/bun/python); prompts on quit whether to keep or discard session data (`[terminal] on_close = "ask" | "keep" | "discard"`), resumes Claude conversations via `--session-id` / `claude --resume`, and automatically recovers the latest autosaved session after an unexpected crash.
- **Local-first mobile web terminal (LAN & Tailscale):** monitor panes, send prompts, and approve agent requests from your phone over your own network with no cloud relay (`[remote]`, QR pairing + one-time token via `⌘P` or the status bar).
- **Voice mode & Nocturnal Iris:** microphone dictation and spoken agent replies on both desktop (with the animated Nocturnal Iris overlay and native macOS speech helper) and mobile (`[voice]`, via `⌘P` or the status bar).
- **Processes that survive closing the window (optional, macOS and Linux):** with `[daemon] enabled = true`, a daemon owns the PTYs; closing the window only disconnects, and on reopen every pane comes back in place with the latest of its screen and its process still running (`nictalope daemon list | stop`). While the window is closed, any program running as your user can read and write those panes ([SECURITY.md](SECURITY.md)).
- **Per-pane token-authenticated local bridge (`127.0.0.1`):** exact status, “Needs approval” tray, and edited files across Claude Code, Codex, `agy` (permissions via `OSC 7501` verified on screen), and `opencode`; live 5-hour and 7-day quotas, tasks, subagents, background `claude agents`, Claude IDE integration (native diffs and `⌘⌥K`), and desktop or ntfy notifications.
- **Sidebar and monitoring:** per-project cards with branch/worktree, PR + CI (`gh`), listening ports, branch cost (or PR cost across its branches and worktrees), tokens and context warnings (`/compact`), edit-clash alerts across agents, stuck-agent detection, and `cauce` task management (including `ops done`).
- **Review, compose, measure, and share:** diff review with inline comments (`⌘⇧R`), prompt composer with `@files`, library, and history (`⌘⇧E`), Markdown reader (`⌘⇧M`), agent timeline (`⌘⇧L`), asciicast recording (`⌘⇧O`), PNG share card, and local usage metrics (`⌘⇧U`).
- **Automation and extensibility:** broadcast, prompt queue, response relay, same prompt across 2–4 agents in persistent worktrees (`⌘⇧N`), CLI API (`split | send | read-screen | notify | list`), scheduled triggers (`[[schedule]]`) with Stay awake (`[awake]`), TOML workflows, shared MCP (`mcp.toml`), and hash-approved declarative plugins (Playwright and Archify bundled).
- **Accounts and local security:** per-pane or per-folder profiles (Claude + `gh` + git), encrypted secrets in the system keychain (`secret:name`), on-screen and copy/paste/send secrets guard, multiline paste confirmation, OSC 52 clipboard control, and `0600` state files ([SECURITY.md](SECURITY.md)).
- **Customization and accessibility:** live Settings view (`⌘,`) that preserves comments in `config.toml` (with hot reload), 8 designs, 8 themes, 13 pets + `[[pet.custom]]`, Spanish/English/Portuguese UI, screen reader support (AccessKit), and optional update checks.

## Install

Runs on **macOS (Apple Silicon and Intel)**, with **beta** builds for **Linux and Windows 10/11** (built and UI-smoke-tested in CI, pending full manual testing in [#12](https://github.com/Santiago1916/nictalope/issues/12)).

### Download a release (easiest)

Grab the package for your OS from [Releases](https://github.com/Santiago1916/nictalope/releases/latest). Each archive includes a `.sha256` file to verify the download.

| OS | Package | How to install |
|---|---|---|
| macOS (Apple Silicon and Intel) | `nictalope-vX.Y.Z-macos-universal.zip` | Unzip and move `nictalope.app` to `/Applications` (see note below). |
| Linux x86_64 | `nictalope-vX.Y.Z-linux-x86_64.tar.gz` | Run `tar xzf` on the archive, then `./linux/install.sh`: installs to `~/.local/bin` and adds an app menu entry. |
| Windows x86_64 | `nictalope-vX.Y.Z-windows-x86_64.zip` | Extract into a folder and run `nictalope.exe`. |

**macOS note:** the app is not notarized by Apple, so Gatekeeper blocks it on first launch. To allow it:

```bash
xattr -dr com.apple.quarantine /Applications/nictalope.app
```

**Windows note:** SmartScreen may show “Windows protected your PC”; click “More info › Run anyway”.

### Build from source

You need [stable Rust](https://rustup.rs). Optional: whichever agents you use (`claude`, `codex`, `agy`…) and [`gh`](https://cli.github.com) for GitHub account profiles and sidebar PR status.

**macOS** (requires `xcode-select --install`) and **Linux**:

```bash
git clone https://github.com/Santiago1916/nictalope.git && cd nictalope && ./scripts/install.sh
```

- On macOS, builds `nictalope.app` with its icon and places it in `/Applications` (or `~/Applications` if you cannot write there), registered with Spotlight so you can find it by searching «nictalope».
- On Linux, installs the binary to `~/.local/bin` and adds nictalope to your application menu. Install the windowing libraries first (Debian/Ubuntu):

```bash
sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev libgl1-mesa-dev
```

**Windows** (PowerShell, with [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) for Rust):

```powershell
git clone https://github.com/Santiago1916/nictalope.git; cd nictalope; .\scripts\install.ps1
```

Installs to `%LOCALAPPDATA%\Programs\nictalope` and the Start Menu. When cloning, stick to the `main` branch for the stable release.

### First launch, updating, and uninstalling

1. Open **nictalope** (Spotlight/Launchpad, your app menu, or the Start Menu), pick your language, design, and pet on the welcome screen, open your agent from the last step, and pin it to your Dock or taskbar.
2. Customize everything from **⚙ Settings** (`⌘,` / `Ctrl+Shift+,`) or by editing `~/.config/nictalope/config.toml` (`%APPDATA%\nictalope\config.toml` on Windows) with `⌘⌥,` / `Ctrl+Shift+Alt+,`.
3. **Updating:** the app notifies you when a new release is out. If you built from source: `cd nictalope && git pull && ./scripts/install.sh` (Windows: `git pull; .\scripts\install.ps1`).
4. **Uninstalling** (agent conversations live in `~/.claude` and similar folders and are never touched):
   - **macOS:** `rm -rf /Applications/nictalope.app ~/Applications/nictalope.app ~/.config/nictalope ~/Library/Application\ Support/nictalope`
   - **Linux:** `rm -f ~/.local/bin/nictalope ~/.local/share/applications/nictalope.desktop && rm -rf ~/.config/nictalope ~/.local/share/nictalope`
   - **Windows:** delete `%LOCALAPPDATA%\Programs\nictalope`, `%APPDATA%\nictalope`, and the Start Menu shortcut.

### Troubleshooting

| Symptom | Fix |
|---|---|
| macOS: “cannot be opened because it is from an unidentified developer” | Run the `xattr` command above, or right-click › Open. |
| `claude` or `gh` says “command not found” inside nictalope | macOS and Linux spawn a login shell: make sure your `PATH` is set in `~/.zprofile`, `~/.zshrc`, or `~/.bashrc`. |
| Linux: window won't open | Install the X11/Wayland libraries above, or check your OpenGL drivers. |
| Windows: want a different shell | Set `[terminal] shell = "pwsh.exe"` (or `cmd.exe`) in `config.toml`. |
| No token count in the status bar | Tokens show up in Claude Code, Codex, `agy`, and `opencode` panes after their first response. |
| Config fails to load | The error is shown in the status bar while the previous valid config stays active. |

## Default shortcuts

| Action | macOS | Linux / Windows |
|---|---|---|
| New tab | `⌘T` | `Ctrl+Shift+T` |
| New tab with Claude Code | `⌘⇧T` | `Ctrl+Shift+Alt+T` |
| Settings | `⌘,` | `Ctrl+Shift+,` |
| Split right / down | `⌘D` / `⌘⇧D` | `Ctrl+Shift+D` / `Ctrl+Shift+Alt+D` |
| View another tab side by side | drag tab onto terminal, or right-click › *View next to the current tab* | same |
| Close pane | `⌘W` | `Ctrl+Shift+W` |
| Next / previous pane | `⌘]` / `⌘[` (or `⌘⌥→` / `⌘⌥←`) | `Ctrl+Shift+]` / `Ctrl+Shift+[` (or `Ctrl+Shift+Alt+→` / `←`) |
| Next / previous tab | `⌃Tab` / `⌃⇧Tab` (or `⌘⇧]` / `⌘⇧[`) | `Ctrl+Tab` / `Ctrl+Shift+Tab` (or `Ctrl+Shift+Alt+]` / `[`) |
| Switch to tab 1–9 | `⌘1` … `⌘9` | `Alt+1` … `Alt+9` |
| Toggle sidebar | `⌘B` | `Ctrl+Shift+B` |
| Icons-only or full sidebar | `⌘⌥B` | `Ctrl+Shift+Alt+B` |
| Command palette | `Ctrl+Space` or `⌘P` | `Ctrl+Space` or `Ctrl+Shift+P` |
| Search history | `⌘F` | `Ctrl+Shift+F` |
| Quick select | `⌘E` | `Ctrl+Shift+E` |
| Previous / next prompt | `⌘↑` / `⌘↓` | `Ctrl+Shift+↑` / `Ctrl+Shift+↓` |
| Copy last command output | `⌘⇧G` | `Ctrl+Shift+Alt+G` |
| Review agent changes | `⌘⇧R` | `Ctrl+Shift+Alt+R` |
| Prompt composer | `⌘⇧E` | `Ctrl+Shift+Alt+E` |
| Markdown reader | `⌘⇧M` | `Ctrl+Shift+Alt+M` |
| Agent timeline | `⌘⇧L` | `Ctrl+Shift+Alt+L` |
| Embedded browser | `⌘⇧I` | `Ctrl+Shift+Alt+I` |
| Markdown notes & checklists | `⌘⇧J` | `Ctrl+Shift+Alt+J` |
| Send selection to Claude | `⌘⌥K` | `Ctrl+Shift+Alt+K` |
| Reveal masked secrets | `⌘⌥V` | `Ctrl+Shift+Alt+V` |
| Send same prompt to multiple agents | `⌘⇧N` | `Ctrl+Shift+Alt+N` |
| Record pane | `⌘⇧O` | `Ctrl+Shift+Alt+O` |
| Usage metrics | `⌘⇧U` | `Ctrl+Shift+Alt+U` |
| Quick terminal (when enabled) | `⌃\`` (global, `[quick_terminal] hotkey`) | `Ctrl+\`` (global on Win/Linux) |
| Next theme | `⌘⌥T` | `Ctrl+Shift+Alt+Y` |
| Font size (+ / − / reset) | `⌘=` (or `⌘+`) / `⌘-` / `⌘0` | `Ctrl+Shift+=` (or `Ctrl+Shift+Alt+=`) / `Ctrl+Shift+-` / `Ctrl+Shift+0` |
| Clear screen and history | `⌘K` | `Ctrl+Shift+K` |
| Open `config.toml` | `⌘⌥,` | `Ctrl+Shift+Alt+,` |

On Linux and Windows, `cmd` maps to `Ctrl+Shift` (so `Ctrl+letter` still reaches the shell), `cmd+shift` and `cmd+alt` add `Alt`, `Ctrl+C` copies when text is selected and sends SIGINT otherwise, and `Ctrl+Shift+C` / `Ctrl+Shift+V` always copy and paste. On macOS, `⌘←`/`⌘→` jump to start/end of line and `⌘⌫` deletes the line.

Every shortcut is customizable under `[keys]` (including unbound actions: `broadcast`, `project_layout`, `share`, `compare_attempts`, `sweep_attempts`, `checkpoints`, `quick_terminal`, `schedule`, and `awake`). On Spanish keyboards `⌥` types `@ # | [ ]`, so `option_as_alt` defaults to `false` while `⌥←`/`⌥→` still jump by word.

## Configuration and account profiles

`config.toml` is created with comments on first run and hot-reloads on save:

```toml
theme = "tokyo-night"

[font]
path = "~/Library/Fonts/JetBrainsMono-Regular.ttf"
size = 14.0

[colors]            # override only what you want on top of the theme
accent = "#ff9e64"

[[launchers]]
name = "Claude in plan mode"
command = "claude --permission-mode plan"

[[profiles]]
name = "Personal"
default = true
claude_config_dir = "~/.claude"
github_user = "your-user"          # already signed in with `gh auth login`
git_email = "your-user@users.noreply.github.com"
paths = ["~/Documents/Private"]

[[profiles]]
name = "Work"
color = "#7aa2d9"
claude_config_dir = "~/.claude-work"   # run /login inside Claude the first time
github_user = "your-work-user"
paths = ["~/Documents/Working"]
```

“New session” asks which profile to launch with, and folders matching `paths` pick theirs automatically—isolating `CLAUDE_CONFIG_DIR`, the `gh` token, and git identity per pane without touching your global system account.

## Shared MCP and keychain secrets

Declare your MCP servers once in `~/.config/nictalope/mcp.toml` (`%APPDATA%\nictalope\mcp.toml` on Windows):

```toml
[[servers]]
name = "bitbucket"
command = "npx"
args = ["-y", "@aashari/mcp-server-atlassian-bitbucket"]
env = { ATLASSIAN_USER_EMAIL = "you@example.com", ATLASSIAN_API_TOKEN = "secret:bitbucket" }
agents = ["claude", "codex", "agy"]   # empty = all agents
profiles = ["Work"]                   # empty = all profiles
```

| Agent | How it receives servers |
|---|---|
| Claude Code | Per-session `--mcp-config`: the generated file holds `${NICTALOPE_SECRET_…}` while the real secret lives only in that pane's environment. |
| Codex | Per-session `-c mcp_servers.…` (servers without secrets). |
| agy | Command palette › “Sync MCP with agy” (`agy mcp add` after confirmation). |

The status bar displays **⚡ MCP n** in panes with injected servers.

`secret:name` references (in `mcp.toml` or in a `[[profiles]]` `env`) are stored encrypted in the **system keychain** (Keychain, Credential Manager, or Secret Service); nictalope only persists the list of names:
- **From the app:** **⚙ Settings › Keys** (or `⌘P` › “Save a secret”) lists saved keys, where each one is used, and any missing references—letting you add (the value is masked on input and wiped from memory), replace, delete, or copy `secret:name`.
- **From the terminal:** `nictalope secret set bitbucket < token.txt`, `nictalope secret list`, and `nictalope secret rm bitbucket`.

![Keys section in Settings showing sample keys, where they are used, and a missing key](docs/img/settings-vault.webp)

> **Important:** an agent can read its own environment variables and send them to its model provider; use scoped, revocable tokens. On macOS, choose “Always Allow” when Keychain asks for permission after installing or updating.

## cauce integration

If a repo uses [cauce](https://github.com/ingeniomaps/cauce) (verifiable planning for agents), nictalope detects it in `ops/`, at the repo root, or in a sibling `<repo>-ops` repo:
- **Sidebar and status bar:** displays **◆ cauce** with pending human decisions, inbox ideas, overdue recurring items, and the task claimed by each agent.
- **Actions (always with confirmation):** run `/onboard`, `/flow`, or `/autobuild`; **claim** or **release** a task; **open its worktree**; or **Close…**, which validates and runs `ops done` with its evidence form (`tests` pre-filled per `CN → ` criterion and the latest `commit` from `task/<task>`).

![Form for closing a cauce task with its evidence](docs/img/cauce-done.webp)

Refreshes in the background every 30s via the CLI's `--json` commands (requires Node.js; `[integrations.cauce] enabled = false` disables it).

## Privacy

Zero telemetry. On its own, nictalope only checks GitHub once a day for a new release (`[updates] check = false` disables it); push notifications (`[integrations.push]`) are opt-in, and PR status uses your local `gh` session if signed in (`[sidebar.git] pr = false`). Processes, branches, ports, and token counts are read locally (`.git`, `lsof`/`netstat`, and transcripts on disk). More in [SECURITY.md](SECURITY.md).

## Status and roadmap

`v0.4.0` is out, with epics 001 to 007 done. What's left is in [ROADMAP.md](ROADMAP.md):
- hands-on testing on Linux and Windows, and with live Codex and `opencode` sessions;
- hardening the daemon (hardened runtime and keychain-held keys) so it doesn't trust any process of the same user;
- a week or two of daily use with no new features, to stabilize before v1.0.

Architecture details are in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), and a feature-by-feature comparison against Warp, Ghostty, iTerm2, WezTerm, Kitty, Alacritty, Wave, Tabby, cmux, and herdr is in [docs/COMPARISON.md](docs/COMPARISON.md).

## Contributing

- [CONTRIBUTING.md](CONTRIBUTING.md): branches (`main` = production, `develop` = active development), workflow, and Conventional Commits.
- [Code review guide](docs/REVIEW.md) · [Project principles](docs/PRINCIPLES.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Security](SECURITY.md) · [CHANGELOG](CHANGELOG.md).

[MIT](LICENSE) License.
