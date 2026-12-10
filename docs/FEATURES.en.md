# nictalope features

[Español](FEATURES.md) · **English** · [← README](../README.en.md)

![nictalope: Claude Code on the left, tests on the right, and the sidebar with sessions, claimed cauce task, profile, and pets](img/hero.webp)

<p align="center"><i>Claude Code working side by side with tests. The sidebar shows every session with its exact status, its claimed task in cauce, and its account profile, while the status bar below shows live 5h and 7d quotas.</i></p>

## What it does today

- **Modern emulator and input:** `alacritty_terminal` with ANSI/256/truecolor, inline images via the kitty graphics protocol and sixel (`[images]`), color emoji and opt-in ligatures (`[font] ligatures`), true bold, styled and colored underlines, scrollback, double/triple-click selection, bracketed paste, IME dead keys (`´ ¨ ñ`), kitty keyboard protocol (unambiguous `⇧⏎`, `Esc`, `Tab`, and `Ctrl+letter`), and SGR mouse (`⇧ + drag` always selects).
- **Desktop notifications from the terminal:** programs can send notifications with OSC 9, 99 and 777 (at most 3 in a row per pane, with the pane number in front of the title so nothing can pose as nictalope; `[notify] osc = false` turns them off).
- **Notifications that take you to the conversation (macOS):** they carry nictalope's icon, and clicking one brings the window up and focuses the pane that sent it (approvals, “done”, stuck, budget, OSC and `nictalope notify`). macOS asks for permission the first time; without it, or outside `nictalope.app`, they go through `osascript` as before.
- **Notification pet and colors:** in **Settings › Notifications** you pick the notifications' pet (the sidebar's, another one, or none) and a color per kind: needs you (yellow), done (green), error (red) and info (blue). On macOS the notification carries a thumbnail with the pet on its kind's color, and the in-app notice uses the same color and pet (`[notify] pet` and `color_*`).
- **On-screen navigation:** OSC 133 prompt marks (`⌘↑`/`⌘↓`, `⌘⇧G`, long-command notifications), history search (`⌘F`), OSC 8 links and `file:line` (`⌘ + click`), quick select (`⌘E`), file and image drag-and-drop, and thumbnails above `[Image #1]`.
- **Panes and window:** reorderable tabs, draggable splits, side-by-side view by dropping tabs or sidebar cards onto any edge, built-in CDP browser inspector (`⌘⇧I`) with «Pick» (`⌘⇧C`: click an element on the page and send the agent its selector, HTML, styles, and a screenshot, along with what to change), project-scoped and global Markdown notes and checklists (`⌘⇧J`), toggleable system & storage metrics panel (live RAM/CPU per pane, open project disk usage highlighting `target/` and `node_modules/`, confirmed cleanup of caches and leftover temp files, and session uptime, dockable right or left with `⇄`), 8 layouts (`[layout] default`), per-repo layouts (`.nictalope.toml`), global quick terminal (`[quick_terminal]`), and translucent background with blur on macOS and Windows 11.
- **Agents and continuity:** detects `claude`, `codex`, `agy`, `gemini`, `opencode`, `aider`, `cursor-agent`, and `copilot`, plus Amp, Goose, Qwen Code, Crush, Droid, Cline, Kilo Code, Auggie, Kimi, Kiro, Continue (`cn`), Grok, Vibe, Codebuff, Plandex, OpenHands, Devin for Terminal, Hermes Agent, MiMo Code, OpenClaude, CodeBuddy Code, Command Code (`commandcode`) and Freebuff (including under node/bun/python; Goose only counts with `session`, `run`, `web` or no subcommand, so pressly/goose migrations don't; the full hook bridge covers Claude, Codex, `agy` and `opencode`, and the rest get their status from the screen). Installed ones are offered in the welcome, in “New task” and in attempts; prompts on quit whether to keep or discard session data (`[terminal] on_close = "ask" | "keep" | "discard"`), resumes Claude conversations via `--session-id` / `claude --resume`, and automatically recovers the latest autosaved session after an unexpected crash.
- **Local-first mobile web terminal (LAN & Tailscale):** monitor panes, send prompts, and approve agent requests from your phone over your own network with no cloud relay (`[remote]`, QR pairing + one-time token via `⌘P` or the status bar). The **Tasks** tab lists your tasks with their agent status and diff, shows each one's diff and commits (secrets masked) and, with `allow_spawn`, creates a new one in a pane's repo with its first prompt. With `[integrations.push] click = true`, tapping an ntfy notice opens the remote (the link carries no token). To follow a Claude session from any network, the pane menu has “Continue on your phone”, which sends it `/remote-control` (Claude's Remote Control: it goes through Anthropic and needs a claude.ai login).
- **Voice mode & Nocturnal Iris:** microphone dictation and spoken agent replies on both desktop (with the animated Nocturnal Iris overlay and native macOS speech helper) and mobile (`[voice]`, via `⌘P` or the status bar).
- **Processes that survive closing the window (optional, macOS and Linux):** with `[daemon] enabled = true`, a daemon owns the PTYs; closing the window only disconnects, and on reopen every pane comes back in place with the latest of its screen and its process still running (`nictalope daemon list | stop`). While the window is closed, any program running as your user can read and write those panes ([SECURITY.md](../SECURITY.md)).
- **Per-pane token-authenticated local bridge (`127.0.0.1`):** exact status, “Needs approval” tray, and edited files across Claude Code, Codex, `agy` (permissions via `OSC 7501` verified on screen), and `opencode`; live 5-hour and 7-day quotas, tasks, subagents, background `claude agents`, Claude IDE integration (native diffs and `⌘⌥K`), and desktop or ntfy notifications.
- **Sidebar and monitoring:** per-project cards with branch/worktree, PR + CI (`gh`), listening ports, branch cost (or PR cost across its branches and worktrees), tokens and context warnings (`/compact`), edit-clash alerts across agents (if another agent already edited a file, Claude asks you before overwriting it: `[integrations.claude] clash_guard`), stuck-agent detection, and `cauce` task management (including `ops done`).
- **Review, compose, measure, and share:** diff review with inline comments (`⌘⇧R`) and commit, push and PR from it, prompt composer with `@files`, library, and history (`⌘⇧E`), Markdown reader (`⌘⇧M`), agent timeline (`⌘⇧L`), asciicast recording (`⌘⇧O`), PNG share card, a weekly summary card (tokens and cost against the week before, a bar per day, top projects; ⌘P › *Weekly summary* or the metrics panel), and local usage metrics (`⌘⇧U`).
- **Automation and extensibility:** broadcast, prompt queue, response relay, tasks in their own worktree from a name or an issue (`⌘⌥N`), same prompt across 2–4 agents in persistent worktrees (`⌘⇧N`), CLI API (`split | send | read-screen | notify | list`), scheduled triggers (`[[schedule]]`) with Stay awake (`[awake]`), TOML workflows, shared MCP (`mcp.toml`), and hash-approved declarative plugins (Playwright and Archify bundled).
- **Accounts and local security:** per-pane or per-folder profiles (Claude + Codex + `gh` + git) with each account's last quota in “New session” and “Open with another profile” on the card, encrypted secrets in the system keychain (`secret:name`), on-screen and copy/paste/send secrets guard, multiline paste confirmation, OSC 52 clipboard control, and `0600` state files ([SECURITY.md](../SECURITY.md)).
- **Customization and accessibility:** live Settings view (`⌘,`) that preserves comments in `config.toml` (with hot reload), 8 designs, 8 themes, 17 pets + `[[pet.custom]]`, Spanish/English/Portuguese UI, screen reader support (AccessKit), and optional update checks.

## Tour

### Needs approval: approve from the sidebar
When an agent asks for permission, it shows up in the sidebar with **Allow**, **For session**, and **Deny**—without hunting for which tab it is in. If you don't respond there, you can still answer in the agent's terminal as usual.

<p align="center"><img src="img/approvals-card.webp" width="380" alt="Needs approval card with a Write request"></p>

![Claude asks for permission to create a file and nictalope shows it in the tray](img/approvals.webp)

### Branch, PR, ports, and context on every card
Each sidebar card shows:
- which branch the pane is on (`⧉` if it is a worktree);
- whether that branch has an open PR and how its CI is doing (`✓` `✗` `●`); clicking the PR opens it on GitHub;
- which ports its processes are listening on; clicking one opens `http://localhost:PORT`;
- how much Claude has spent on that branch.

Everything is polled in the background (the PR via `gh`, if you are signed in), and each item can be turned off under `[sidebar.git]`.

When a conversation passes 80% of its context window (`[sidebar] context_warn`), the card warns in orange and offers to send `/compact`. Every project folder in the sidebar also has a **＋** button (or right-click › *New Claude session here*).

![Sidebar cards showing branch, PR and CI status, ports, and cost](img/sidebar-git.webp)

### Warns when an agent is spinning in circles
nictalope incrementally reads each Claude Code session transcript and flags the card when the agent gets stuck in the current turn:
- the same tool with the same input 4 times;
- the same error 4 times (normalizing numbers, timestamps, and temp paths);
- 150k output tokens or 20 minutes without editing any file.

Right-click to send “Stop and tell me what you tried and what failed.” or ignore the warning. It clears automatically as soon as the agent edits a file or starts a new turn. Thresholds are configured under `[stuck]`.

![Stuck agent card showing why the warning triggered](img/stuck-agent.webp)

### Find anything with Ctrl+Space
Actions, sessions, files, themes, layouts, pets, languages, workflows, plugins, secrets, and MCP servers (`Ctrl+Space` or `⌘P`). Supports prefixes (`>` actions, `@` sessions, `/` files, `#` themes); selecting a file inserts `@path` when Claude is running in the pane, or pastes the path in a shell.

| Files | Themes |
|---|---|
| ![Command palette showing files under src](img/palette.webp) | ![Command palette filtering themes](img/palette-themes.webp) |

### Search, open, and copy without leaving the keyboard
- **⌘F** searches full scrollback history with a match counter (`Enter` older, `⇧Enter` newer).
- **⌘ + click** (`Ctrl + click` on Linux/Windows) opens URLs and OSC 8 links in your browser, and `file:line:column` in your editor (VS Code, Cursor, Zed, or `[terminal] editor`).
- **⌘E** places a label over every visible link, path, hash, or IP: type the letter to copy it, or uppercase to paste it into the prompt.
- **Drag files or images** onto a pane to paste their escaped path into the prompt.
- **See what you pasted:** when you paste an image (`⌃V` or `⌘V`) or drop it onto a pane, a bottom strip shows it while your prompt is unsubmitted and its thumbnail appears above the `[Image #1]` marker; hover to enlarge and click to open (Settings › Window or `[terminal] image_previews` and `image_strip`).

![History search with highlighted matches](img/search.webp)

![Quick select: a label over every path, link, hash, and IP](img/hints.webp)

![Thumbnails of two pasted images above their [Image #1] and [Image #2] markers, with the first enlarged](img/image-previews.webp)

![Bottom strip of unsubmitted pasted images below the prompt, with hover preview](img/image-strip.webp)

### Jump between commands and copy their output
nictalope recognizes OSC 133 prompt marks, and in zsh and bash injects them automatically without touching your `~/.zshrc` or `~/.bashrc` (`[shell] integration = false` disables it).
- **⌘↑ and ⌘↓** jump to the previous or next prompt.
- **⌘⇧G** copies the last command's output; **right-click** copies the output of the command under the pointer, even up in scrollback.
- If a command takes longer than 15s while you are in another window, nictalope notifies you when it finishes with its exit code (`[shell] notify_after_secs`).
- Renders curly, double, dotted, and dashed underlines in their own color.

![Prompt marks: jumping between commands and copying command output](img/shell-marks.webp)

### Mask API keys before they leak
Locally detects GitHub, OpenAI, Anthropic, AWS, Slack, Google, and Stripe keys, PEM private keys, JWTs, and `*_KEY=value` / `TOKEN` / `SECRET` / `PASSWORD` assignments with high-entropy values, and renders them masked (`ghp_••••2Ua4`).
- **⌘⌥V** (or `⌘ + click` on a secret) reveals them briefly.
- Before copying, pasting, or sending one to an agent (composer, broadcast, plugin actions, `nictalope send`), nictalope asks for confirmation and offers to send it masked.
- `nictalope read-screen`, screen readers, and notifications also receive them masked. Configure with `mask` and `warn` under `[secrets]`.

![Secrets guard: a masked key on screen and the confirmation prompt before pasting](img/secret-guard.webp)

### Review agent changes and comment inline
**⌘⇧R** (or right-click › *Review changes*) opens a diff of everything changed in the repo since the Claude session started, including already committed changes (for other agents or shells, it diffs against `HEAD`). Files touched by that agent come first, with a dedicated filter.
- **Click a line** to add a comment (drafts are kept per pane); **double-click** to open it in your editor.
- **Send to agent** sends all your comments in a single prompt with `file:line` and the code snippet.
- **Commit…** (or ⌘P › *Commit, push and PR…*) picks the files, asks for the message, and commits, pushes and opens the PR (`gh pr create`, with the repo's template and an optional draft), showing the exact commands before they run. On the main branch it proposes a new branch from the message (`feat(x): something` → `feat/something`). It runs with the pane profile's git identity and `gh` account; if a command fails it shows which one and its output, and what ran before stays done. `[review] ship = false` turns it off and `pr_draft = true` opens PRs as drafts.
- **From the PR…** (in the review or on the task card, with a PR open; also ⌘P) gathers what the PR says: unresolved review threads with their `file:line`, the comments, and the failing checks with the last 80 lines of their log (`gh run view --log-failed`). Tick what you want and it goes to the agent as one prompt, with secrets masked.

![Review changes view with inline comments](img/review.webp)

### Write long prompts without fighting the TUI
**⌘⇧E** opens a multiline composer over the pane:
- **`@` mentions files** with fuzzy search; if text was selected in the terminal, it starts quoted.
- **Library** (`~/.config/nictalope/prompts/*.md`, plugin prompts, and Claude `/name` commands) and sent prompt **history**.
- **⌘⏎ sends** (or **Queue** while the agent is working); **Esc** keeps the draft for that pane.

![Prompt composer with @file mention](img/compose.webp)

### Read responses as Markdown and inspect the timeline
- **Markdown reader (⌘⇧M):** renders Claude's responses with headings, tables, and full code blocks with a copy button (`←` / `→` step between turns, updating live).
- **`.md` file preview:** ⌘ + click on a `.md` path in the terminal (`docs/IDEAS.md`) opens it formatted in the same reader without leaving nictalope: colored headings and bold text, links that open in place (with “← Back”), live reload when the file changes, and an “Open in editor” button. `file.md:12` still opens the editor; `[terminal] markdown_preview = false` turns it off.
- **Flight recorder (⌘⇧L):** plots the session as a timeline (working, waiting, and idle spans; every tool call with command, duration, and failure status; your messages and per-turn tokens). Clicking a message opens that turn in the reader.

![Markdown reader showing a table and code block](img/reader.webp)

![Flight recorder: timeline of a Claude session](img/flight.webp)

### nictalope as a Claude IDE and bridge for Codex, agy, and opencode
`claude` launched inside nictalope gets hooks, `statusLine` (`--settings`, without touching your `settings.json`), and a local WebSocket server (`~/.claude/ide/`, so `/ide` shows “nictalope”):
- **Exact status, live quotas (5-hour and 7-day), tasks, subagents, and background sessions** (`claude agents`, with a button for `claude attach`), plus a heads-up when two panes edit the same file and optional mobile push notifications via [ntfy](https://ntfy.sh) (`[integrations.push]`).
- **Native IDE diffs and context:** with `--permission-mode default`, every edit arrives as a native diff with **Accept** (`⌘⏎`) and **Reject** (`⌘⌫`); **⌘⌥K** sends your terminal selection or a review line to Claude (`[integrations.claude]`).
- **Codex, `agy`, and `opencode`** share the same bridge without touching their global config (`[integrations.agents]`): `-c` hooks for Codex, a temp directory via `--add-dir` for `agy`, and an environment plugin for `opencode`. All three report status, edited files, last message, per-session tokens and cost, and permission requests under “Needs approval” (`agy` via `OSC 7501`, verifying that it matches the on-screen prompt before displaying or answering it; its menu is read by structure, in English, Spanish, or Portuguese).

![Claude diff inside nictalope with Accept and Reject](img/claude-ide.webp)

![An agy permission request in the Needs approval tray](img/agy-approvals.webp)

### Agents can drive the terminal
From any pane, an agent or script can split panes, send input, read screen output, trigger notifications, and list open panes:

```bash
nictalope split -- npm run dev                # open a pane beside this one and print its id
nictalope send --pane 5 --enter "npm test"    # type text and press Enter
nictalope read-screen --pane 5 --lines 100    # read screen and scrollback as plain text
nictalope notify "Done" "tests pass"          # system notification
nictalope list --json                         # list open panes
nictalope task new "Fix the login" --prompt "…"   # a task with its own worktree and agent
nictalope wait --pane 7                       # wait for that agent to end its turn
```

A coordinating agent can split work into tasks (`[api] create_tasks`; you confirm each pane's first one) and follow them with `task list` and `wait`. The same is available as MCP tools through `nictalope mcp` (`[api] mcp = true` hands it to Claude and Codex).

Traffic stays on localhost (`127.0.0.1`) and **every pane gets its own token** on launch (revoked when closed), so no pane can impersonate another. Reading or typing into other panes is off by default (`read_other_panes = false`, `send_other_panes = false`; child panes created by that same pane via `nictalope split` count as its own) and can be changed in **⚙ Settings › Privacy** or `[api]`. Details in [docs/API.md](API.md).

![An agent splits a pane, runs tests, and reads the output](img/api.webp)

### Orchestration, parallel attempts, and project layouts
- **Broadcast, queue, and relay:** `⌘ + click` (`Ctrl + click` on Linux/Windows) selects sidebar cards to send them the same text after confirmation; the composer queues prompts while an agent is busy; right-click › *Send last response to…* forwards it to another pane.
- **Project layouts (`.nictalope.toml`):** tabs, splits, commands, and account profile ready to open from the sidebar after reviewing and trusting the file ([docs/LAYOUTS.md](LAYOUTS.md)).
- **Verify after each turn:** with `[verify] command = "cargo test -q"` in a trusted `.nictalope.toml`, nictalope runs the check in the background whenever an agent finishes a turn; if it fails, one click sends the tail of the output—with secrets masked—back to the agent.
- **Per-turn checkpoints:** at the start of every turn in any agent, nictalope snapshots the working tree under `refs/nictalope/checkpoints` without touching your index, branch, or stash; restore any checkpoint with a preview from the flight recorder or pane menu. Each session keeps 20, and sessions with no turns in 14 days are deleted, also in repos you stop using (`nictalope checkpoints prune [--all] [--dry-run]` does it by hand).
- **Per-pane spend brake (`[budget] session_usd`):** using the cost from Claude, Codex, `agy`, or `opencode`, warns at 80%, and at 100% puts the session on hold (permissions, queue, relays, and `nictalope send`) until you raise the budget or choose “Continue”.
- **Tasks (⌘⌥N, ⌘P › *New task…* or “＋ Task” in the sidebar):** a task is a worktree with its own branch and agent. Make one from a name or a GitHub issue (picked from `gh issue list`, with a filter); an issue's title and body become the first prompt, which you see and edit before creating it. It lands in `<repo>-tareas/<name>` on `feat/<name>` (or `feat/<number>-<title>`), with the agent you pick and the profile that folder gets, and the repo's `.env` files are copied in (`[tasks] copy`) so it runs. Each task is a sidebar card with the agent's status, its diff (`+/−` and files), the PR with its CI and its ports (click one to open it in the viewer), and buttons to **Review** (⌘⇧R), **Commit…** (commit, push and PR) or **Open** its agent again. With `[triggers]` (off by default) they arrive on their own as proposals: labelled issues, a task's red PR CI, or a local webhook on `127.0.0.1` (to forward Slack, Sentry…), and each opens "New task" already filled in for you to confirm. Tasks survive closing the app; once GitHub says the PR was merged, the card offers **Archive**: it closes the pane and removes the worktree and the local branch, showing the commands and always asking first.
- **Send same prompt to multiple agents (⌘⇧N):** runs the same task across 2–4 agents (Claude, Codex, `agy`, `opencode`), each in its own worktree (`<repo>-intentos/<slug>-<n>`, branch `intento/<slug>-<n>`). Compare their diffs, merge the winner (`git merge --no-ff`) after previewing the exact git commands, and discard the rest; attempt groups survive restarts. Merging also offers to remove the winner's worktree, and **Clean up old attempts** (palette, or “Review” next to the `<repo>-intentos` size in the metrics panel) lists attempts idle for 14 days or more, pre-selects only merged ones, and shows the commands before removing anything.

![Project layout with Claude, dev server, and tests](img/layout-proyecto.webp)

![Comparing attempts across multiple agents](img/intentos.webp)

### Record, share, workflows, and metrics
- **Record (⌘⇧O) and share:** records the pane in [asciicast v3](https://docs.asciinema.org/manual/asciicast/v3/) to `~/Movies/nictalope`, with a marker for every agent event (prompt, permission, subagent, compaction, and end of turn) to jump between chapters in the player (asciinema 3.0 or newer) (`~/Videos/nictalope` on Linux/Windows; keystrokes are excluded unless `[recording] input = true`). “Share this session” saves to `~/Pictures/nictalope` and copies a PNG card to your clipboard with the agent, model, duration, tokens, cost, changed files, and pet.
- **Saved workflows:** parameterized commands with `{{parameters}}` in `~/.config/nictalope/workflows/` or `.nictalope/workflows/` in the repo, runnable from `⌘P` ([docs/WORKFLOWS.md](WORKFLOWS.md)).
- **Metrics (⌘⇧U):** indexes transcripts from `~/.claude` and every profile in the background to break down tokens and estimated cost by day, project, model, agent, and profile, with 5-hour and 7-day windows (`[metrics.prices]`).

![Session share card](img/share-card.webp)

![Claude Code usage metrics](img/metrics.webp)

### Plugins: extend it without the bloat
A plugin is a folder with a `plugin.toml` under `~/.config/nictalope/plugins/` ([docs/PLUGINS.md](PLUGINS.md)). No scripting runtime: it declares external commands, actions or agent prompts (`prompt` / `ask`) in `⌘P`, MCP servers, composer library prompts, event hooks (`stop`, `file_edit`, `permission`), status bar segments, `env` variables, and generated file patterns (`[[outputs]]`) to offer opening them when ready. Nothing runs without your explicit approval (re-validated whenever any file changes).

```bash
nictalope plugin add playwright   # bundled: playwright and archify (also accepts a folder or git URL)
nictalope plugin add archify
nictalope plugin list             # also: approve | enable | disable | revoke | remove <name>
```

**Playwright** adds UI test runs, `codegen`, opening the latest report, and headless `@playwright/mcp` with a built-in CDP live browser panel (`⌘⇧I`, `[browser]`) where you can inspect and interact with the agent's page, `localhost`, `playwright test --ui`, or `show-report` without external browser windows. **[Archify](https://github.com/tt-a1i/archify)** installs the skill into the current project only and asks the agent for interactive HTML diagrams of the repo, the branch, or a question—offering a button to open the HTML as soon as it is written. Manage plugins from **⚙ Settings › Plugins** as well.

![Playwright actions in the command palette](img/plugins.webp)

### Quick terminal on a global shortcut
A system-wide shortcut (`⌃\`` by default; `Ctrl+\`` on Linux/Windows) drops a terminal down from the top edge of the screen over any app, and pressing it again returns focus to where you were (`Esc` also hides it when the shell is idle at its prompt). Disabled by default so it won't shadow other apps' shortcuts: enable it and record a custom shortcut (e.g. `⌥Space`) in **⚙ Settings › Privacy** or `[quick_terminal]`. Even while disabled, you can open it from `⌘P`. Requires no Accessibility permissions on macOS; on Linux it works on both X11 and Wayland (via the XDG `GlobalShortcuts` portal in GNOME, KDE, or Hyprland; if the desktop doesn't offer it, nictalope tells you). It slides in and out in 180 ms (honors macOS «Reduce motion»; `[quick_terminal] animate = false` makes it instant).

![Quick terminal dropping down from the top of the screen](img/quick-terminal.webp)

### Live settings, designs, and layouts
**⚙ Settings** (`⌘,`) brings together nine sections: **Design** (8 bundled designs—Nictalope, Paper, Neon, Minimal, Glass, Retro, Nordic, and Pastel—previewed live across the whole window on hover), **Layout** (Classic, Focus, Compact, Sidebar on the right, Featured, Columns, 2×2 Grid, and Stack, applied to the current tab or to new tabs via `[layout] default`), **Colors**, **Pet**, **Window**, **Privacy**, **Keys**, **Schedule**, and **Plugins**. Clicking “Save” updates only the keys you touched in `config.toml`, preserving your comments; `Esc` reverts.

![Settings view showing the design gallery](img/settings.webp)

![Featured layout with three panes and the layout gallery](img/layouts.webp)

**Compact** turns the sidebar into an icons-only rail (`[sidebar] style = "rail"`, `⌘⌥B` toggles it with the full one): one row per pane with the agent icon in its status color (working, waiting on you, done, stuck, high context, needs permission), a dot when it needs you, and the full card in the tooltip; it honors `side` and translucency.

![Icons-only rail with seven panes in different states: idle, working, needs permission, done, high context, stuck, and waiting](img/sidebar-rail.webp)

### Schedule and Stay awake
Model 5-hour usage windows start with your first message. With `[[schedule]]`, nictalope sends a short prompt at a scheduled time: in `mode = "oneshot"` it runs a lightweight headless call without tools or MCP (`claude -p` with haiku, honoring the profile); in `mode = "pane"` it opens a new pane in that folder without touching existing panes. If the app was closed or the computer was asleep past `grace_mins`, the run is marked “skipped” (never fires late), and if multiple windows are open, only one fires triggers. The **Schedule** view (`⌘P` or Settings › Schedule) shows your workday, the 5-hour windows, the next run, and “Run now”; via CLI: `nictalope schedule list | run <name or id>` (`run` only for `oneshot` triggers).

**Stay awake** (`☕` in the status bar, Settings › Schedule, or `[awake] mode = "off" | "on" | "auto"`; clicking the `☕` cycles off → on → auto, and while it is active it shows as an accent-colored «☕ awake» pill) prevents idle sleep while an agent is working or a scheduled trigger is coming up (IOKit on macOS, `SetThreadExecutionState` on Windows, `systemd-inhibit` on Linux) and releases automatically when turned off or when nictalope quits.

![Schedule view showing your workday and 5-hour windows](img/schedule.webp)

### Transparency, themes, pets, languages, and screen readers
- **Translucent background:** `[window] opacity` from `0.3` to `1.0` (0–70% transparency in Settings › Window) while keeping text opaque; `blur = true` blurs the background on macOS and on Windows 11 22H2+ (Acrylic or Mica via `[window] backdrop`; Windows 10 and Linux get opacity only), and on Linux/Windows enabling it or lowering opacity below `1.0` for the first time prompts for a restart.
- **8 live themes (`⌘⌥T`):** `nictalope` (default), `grafito`, `tokyo-night`, `catppuccin-mocha`, `gruvbox-dark`, `dracula`, `nord`, and `github-light`, overridable via `[colors]`.
- **17 pixel-art pets:** `buho`, `gato`, `zorro`, `fantasma`, `robot`, `perro`, `pinguino`, `rana`, `pulpo`, `capibara`, `ajolote`, `mapache`, `dragon`, `conejo`, `panda`, `tortuga`, and `abeja`, drawn at 24×24 with light and shade (in `assets/pets/`). They walk with a four-step cycle that eases in and out, breathe, swish their tails, twitch their ears or flap their wings, yawn and lie down to sleep, and stretch when they wake up. Their eyes follow the cursor and, when an agent asks for permission, look at the «Needs approval» card. Rub the cursor back and forth over one to pet it and it lets out hearts. They react to agents: they shake with a «!» when one asks for permission, sweat when one is stuck, throw confetti when one finishes, and greet you by time of day. They also tell you when a command that ran for more than 3 s fails, when a PR's CI turns red (or green after running), and when a session's context is filling up. Hovering one shows a card with its mood, your sessions, today's tokens and cost, the fullest context, and any red PRs. Clicking a pet takes you to the session that needs you, and right-clicking opens a menu to go there, mute them for an hour, swap one for another species, or remove one. `[pet] talk = false` turns off the bubbles and `alerts = false` the Dock bounce. Custom sprites go in `[[pet.custom]]`.
- **Four-step welcome and languages:** language (Spanish, English, or Portuguese, `[ui] language`) and what the app does with your platform's shortcuts, a design with live preview, a pet, and finally a 30-second **demo agent** that asks for permission so you see the «Needs approval» card and the alert without installing anything (also `nictalope demo-agent`), plus a button for each installed agent (Claude Code, Codex, `agy`, opencode, Gemini). Bring it back with `⌘P` › *Show welcome screen*.
- **Steady cursor:** the cursor does not blink or flicker even when a program keeps hiding and showing it (a spinner); `[terminal] cursor_blink = true` makes it blink gently every 530 ms, staying solid while you type.
- **Accessibility:** exposes every pane and control to VoiceOver, Narrator, and Orca via AccessKit (`[ui] accessibility = "auto" | "on" | "off"`), honoring masked secrets.

![Translucent window showing the desktop behind it](img/translucent.webp)

![Four themes side by side](img/themes.webp)

<p align="center"><img src="img/pets.webp" width="520" alt="The pixel-art pets sleeping at the bottom of the sidebar"></p>

![First step of the welcome: language and what nictalope does, with its shortcuts](img/welcome.webp)
