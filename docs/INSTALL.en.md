# Installing nictalope

[Español](INSTALL.md) · **English** · [← README](../README.en.md)

Runs on **macOS (Apple Silicon and Intel)**, with **beta** builds for **Linux and Windows 10/11** (built and UI-smoke-tested in CI, pending full manual testing in [#12](https://github.com/Santiago1916/nictalope/issues/12)).

## Homebrew (macOS, easiest)

```bash
brew install --cask santiago1916/tap/nictalope
```

It puts `nictalope.app` in `/Applications` and the `nictalope` command on your `PATH`. Update with `brew upgrade --cask nictalope` and uninstall with `brew uninstall --cask nictalope` (`--zap` also removes your settings).

## Download a release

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

## Build from source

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

## First launch, updating, and uninstalling

1. Open **nictalope** (Spotlight/Launchpad, your app menu, or the Start Menu), pick your language, design, and pet on the welcome screen, watch the demo agent or open your own from the last step, and pin it to your Dock or taskbar.
2. Customize everything from **⚙ Settings** (`⌘,` / `Ctrl+Shift+,`) or by editing `~/.config/nictalope/config.toml` (`%APPDATA%\nictalope\config.toml` on Windows) with `⌘⌥,` / `Ctrl+Shift+Alt+,`.
3. **Updating:** the app notifies you when a new release is out. With Homebrew: `brew upgrade --cask nictalope`. If you built from source: `cd nictalope && git pull && ./scripts/install.sh` (Windows: `git pull; .\scripts\install.ps1`).
4. **Uninstalling** (agent conversations live in `~/.claude` and similar folders and are never touched):
   - **macOS:** `rm -rf /Applications/nictalope.app ~/Applications/nictalope.app ~/.config/nictalope ~/Library/Application\ Support/nictalope`
   - **Linux:** `rm -f ~/.local/bin/nictalope ~/.local/share/applications/nictalope.desktop && rm -rf ~/.config/nictalope ~/.local/share/nictalope`
   - **Windows:** delete `%LOCALAPPDATA%\Programs\nictalope`, `%APPDATA%\nictalope`, and the Start Menu shortcut.

## Troubleshooting

| Symptom | Fix |
|---|---|
| macOS: “cannot be opened because it is from an unidentified developer” | Run the `xattr` command above, or right-click › Open. |
| `claude` or `gh` says “command not found” inside nictalope | macOS and Linux spawn a login shell: make sure your `PATH` is set in `~/.zprofile`, `~/.zshrc`, or `~/.bashrc`. |
| Linux: window won't open | Install the X11/Wayland libraries above, or check your OpenGL drivers. |
| Windows: want a different shell | Set `[terminal] shell = "pwsh.exe"` (or `cmd.exe`) in `config.toml`. |
| No token count in the status bar | Tokens show up in Claude Code, Codex, `agy`, and `opencode` panes after their first response. |
| Config fails to load | The error is shown in the status bar while the previous valid config stays active. |
