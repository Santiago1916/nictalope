# Keyboard shortcuts

[Español](SHORTCUTS.md) · **English** · [← README](../README.en.md)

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
| Pick a browser element for the agent | `⌘⇧C` | `Ctrl+Shift+Alt+C` |
| Markdown notes & checklists | `⌘⇧J` | `Ctrl+Shift+Alt+J` |
| Send selection to Claude | `⌘⌥K` | `Ctrl+Shift+Alt+K` |
| Reveal masked secrets | `⌘⌥V` | `Ctrl+Shift+Alt+V` |
| New task (worktree, branch and agent) | `⌘⌥N` | `Ctrl+Shift+Alt+A` |
| Send same prompt to multiple agents | `⌘⇧N` | `Ctrl+Shift+Alt+N` |
| Record pane | `⌘⇧O` | `Ctrl+Shift+Alt+O` |
| Usage metrics | `⌘⇧U` | `Ctrl+Shift+Alt+U` |
| Quick terminal (when enabled) | `⌃\`` (global, `[quick_terminal] hotkey`) | `Ctrl+\`` (global on Win/Linux) |
| Next theme | `⌘⌥T` | `Ctrl+Shift+Alt+Y` |
| Font size (+ / − / reset) | `⌘=` (or `⌘+`) / `⌘-` / `⌘0` | `Ctrl+Shift+=` (or `Ctrl+Shift+Alt+=`) / `Ctrl+Shift+-` / `Ctrl+Shift+0` |
| Clear screen and history | `⌘K` | `Ctrl+Shift+K` |
| Open `config.toml` | `⌘⌥,` | `Ctrl+Shift+Alt+,` |

On Linux and Windows, `cmd` maps to `Ctrl+Shift` (so `Ctrl+letter` still reaches the shell), `cmd+shift` and `cmd+alt` add `Alt`, `Ctrl+C` copies when text is selected and sends SIGINT otherwise, and `Ctrl+Shift+C` / `Ctrl+Shift+V` always copy and paste. On macOS, `⌘←`/`⌘→` jump to start/end of line and `⌘⌫` deletes the line.

Every shortcut is customizable under `[keys]` (including unbound actions: `broadcast`, `project_layout`, `share`, `compare_attempts`, `sweep_attempts`, `checkpoints`, `quick_terminal`, `schedule`, `awake`, and `ship`: commit, push and PR). On Spanish keyboards `⌥` types `@ # | [ ]`, so `option_as_alt` defaults to `false` while `⌥←`/`⌥→` still jump by word.
