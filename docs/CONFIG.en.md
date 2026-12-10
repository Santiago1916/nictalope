# Configuration

[Español](CONFIG.md) · **English** · [← README](../README.en.md)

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
codex_home = "~/.codex-work"             # optional: another Codex account (CODEX_HOME)
paths = ["~/Documents/Working"]
```

“New session” asks which profile to launch with, and folders matching `paths` pick theirs automatically—isolating `CLAUDE_CONFIG_DIR`, the `gh` token, and git identity per pane without touching your global system account.

Each profile remembers the last 5-hour and 7-day quota its panes reported (`profile_quotas.json` in the data folder), and "New session" shows it next to its name, in orange from 80 %. Right-click a card › **Open with another profile** opens the same folder and agent with another account, as a new session: the conversation does not move, since its transcript lives with the account.

## Commit, push and PR from the review

```toml
[review]
ship = true         # "Commit…" button in the review (⌘⇧R) and ⌘P › "Commit, push and PR…"
pr_draft = false    # new PRs start as drafts
```

The commands (`git add`, `git commit -- <files>`, `git push` and `gh pr create`) are shown before they run and use the pane profile's git identity and `gh` token. The commit takes only the ticked files; anything you had staged in other files stays as it was. Without `gh` there is no PR option, and without a remote it only commits.

## Tasks

```toml
[tasks]
enabled = true
branch_prefix = "feat/"         # branch: feat/<name>, or feat/<number>-<title> from an issue
dir = ""                        # empty: <repo>-tareas next to the repo; otherwise <dir>/<repo>
agent = "claude"                # the agent each task starts with (if installed)
copy = [".env", ".env.local"]   # ignored files copied from the repo into the new worktree
watch_merged = true             # ask GitHub (`gh pr view`) whether each task's PR was merged
```

Tasks are saved in `tasks.json` (data folder, `0600`). A pane working inside a task's folder is that task's pane, so a restored session links it again. `copy` only takes relative paths inside the repo and never overwrites a file already in the worktree. Issues and the merged-PR check use `gh` with the account of the task folder's profile; without `gh`, tasks are made from a name and archived by hand.

## Triggers

Work that arrives on its own becomes a **proposal** in the sidebar ("Work arrived"): "Create task…" opens "New task" already filled in, and you confirm it. It never starts an agent by itself.

```toml
[triggers]
enabled = false
poll_mins = 10                  # how often issues are checked
ci_failed = true                # propose sending a task's red PR checks to its agent
webhook_port = 0                # 0 = no webhook; otherwise POST http://127.0.0.1:<port>/task
webhook_token = "secret:nictalope-webhook"   # Authorization: Bearer <token>, 16+ characters

[[triggers.issues]]
repo = "~/src/shop"
label = "agent"
```

- **Issues:** every `poll_mins`, `gh issue list --label` in each `[[triggers.issues]]` repo (with that folder's profile account). The first round only records what is there: what arrives later is proposed.
- **Red CI:** when a task's PR goes red, the proposal opens "From the PR…" to send the checks to its agent.
- **Local webhook:** listens on `127.0.0.1` only. A `POST /task` with `{"title": "…", "body": "…", "repo": "shop"}` and the token proposes a task (`body` is the first prompt; `repo` is the name or path of a watched repo or one with tasks). For Slack or Sentry, a forwarder running on your machine. Bodies up to 64 KiB and 20 pending proposals at once.

## Phone notices

```toml
[integrations.push]
enabled = false
url = ""            # e.g. "https://ntfy.sh/my-secret-topic-123"
click = false       # true = tapping the notice opens the remote ([remote])
```

With `click = true` and the remote running over LAN or Tailscale, the notice carries a link to its page: that sends the remote's IP and port (never the token) to the push service. That is why it is off by default.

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

![Keys section in Settings showing sample keys, where they are used, and a missing key](img/settings-vault.webp)

> **Important:** an agent can read its own environment variables and send them to its model provider; use scoped, revocable tokens. On macOS, choose “Always Allow” when Keychain asks for permission after installing or updating.

## cauce integration

If a repo uses [cauce](https://github.com/ingeniomaps/cauce) (verifiable planning for agents), nictalope detects it in `ops/`, at the repo root, or in a sibling `<repo>-ops` repo:
- **Sidebar and status bar:** displays **◆ cauce** with pending human decisions, inbox ideas, overdue recurring items, and the task claimed by each agent.
- **Actions (always with confirmation):** run `/onboard`, `/flow`, or `/autobuild`; **claim** or **release** a task; **open its worktree**; or **Close…**, which validates and runs `ops done` with its evidence form (`tests` pre-filled per `CN → ` criterion and the latest `commit` from `task/<task>`).

![Form for closing a cauce task with its evidence](img/cauce-done.webp)

Refreshes in the background every 30s via the CLI's `--json` commands (requires Node.js; `[integrations.cauce] enabled = false` disables it).
