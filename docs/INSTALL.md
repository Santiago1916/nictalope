# Instalar nictalope

**Español** · [English](INSTALL.en.md) · [← README](../README.md)

Funciona en **macOS (Apple Silicon e Intel)**, con compilaciones en **beta** para **Linux y Windows 10/11** (compiladas y verificadas con prueba de humo de interfaz en CI, pendientes de prueba manual completa en [#12](https://github.com/Santiago1916/nictalope/issues/12)).

## Homebrew (macOS, lo más fácil)

```bash
brew install --cask santiago1916/tap/nictalope
```

Deja `nictalope.app` en `/Applications` y el comando `nictalope` en tu `PATH`. Se actualiza con `brew upgrade --cask nictalope` y se desinstala con `brew uninstall --cask nictalope` (`--zap` borra también la configuración).

## Descargar un release

En [Releases](https://github.com/Santiago1916/nictalope/releases/latest) baja el paquete de tu sistema. Cada uno trae su `.sha256` para verificar la descarga.

| Sistema | Paquete | Cómo instalarlo |
|---|---|---|
| macOS (Apple Silicon e Intel) | `nictalope-vX.Y.Z-macos-universal.zip` | Descomprime y mueve `nictalope.app` a `/Applications` (ver nota abajo). |
| Linux x86_64 | `nictalope-vX.Y.Z-linux-x86_64.tar.gz` | `tar xzf` el archivo y corre `./linux/install.sh`: queda en `~/.local/bin` y en el menú de apps. |
| Windows x86_64 | `nictalope-vX.Y.Z-windows-x86_64.zip` | Descomprime en una carpeta y abre `nictalope.exe`. |

**Nota para macOS:** la app no está notarizada por Apple y la primera vez macOS la bloquea. Para permitirla:

```bash
xattr -dr com.apple.quarantine /Applications/nictalope.app
```

**Nota para Windows:** SmartScreen puede mostrar «Windows protegió tu PC»; elige «Más información › Ejecutar de todas formas».

## Compilar desde el código

Necesitas [Rust estable](https://rustup.rs). Opcional: los agentes que uses (`claude`, `codex`, `agy`…) y [`gh`](https://cli.github.com) para los perfiles con cuentas de GitHub y PRs en el sidebar.

**macOS** (requiere `xcode-select --install`) y **Linux**:

```bash
git clone https://github.com/Santiago1916/nictalope.git && cd nictalope && ./scripts/install.sh
```

- En macOS arma `nictalope.app` con su ícono y la deja en `/Applications` (o en `~/Applications` si no puedes escribir ahí), registrada en Spotlight para que la encuentres buscando «nictalope».
- En Linux deja el binario en `~/.local/bin` y agrega nictalope al menú de aplicaciones. Primero instala las librerías de ventana (Debian/Ubuntu):

```bash
sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev libgl1-mesa-dev
```

**Windows** (PowerShell, con [Build Tools de Visual Studio](https://visualstudio.microsoft.com/visual-cpp-build-tools/) para Rust):

```powershell
git clone https://github.com/Santiago1916/nictalope.git; cd nictalope; .\scripts\install.ps1
```

Queda en `%LOCALAPPDATA%\Programs\nictalope` y en el Menú Inicio. Si clonas, usa la rama `main`: es la versión estable.

## Primer uso, actualizar y desinstalar

1. Abre **nictalope** (Spotlight/Launchpad, menú de aplicaciones o Menú Inicio), elige idioma, diseño y mascota en la bienvenida, mira el agente de demostración o abre el tuyo desde el último paso y fíjala en el Dock o la barra de tareas.
2. Ajusta todo desde **⚙ Ajustes** (`⌘,` / `Ctrl+Shift+,`) o editando `~/.config/nictalope/config.toml` (`%APPDATA%\nictalope\config.toml` en Windows) con `⌘⌥,` / `Ctrl+Shift+Alt+,`.
3. **Actualizar:** la app avisa cuando sale un release nuevo. Con Homebrew: `brew upgrade --cask nictalope`. Si compilaste: `cd nictalope && git pull && ./scripts/install.sh` (Windows: `git pull; .\scripts\install.ps1`).
4. **Desinstalar** (las conversaciones viven en `~/.claude` y similares, no se tocan):
   - **macOS:** `rm -rf /Applications/nictalope.app ~/Applications/nictalope.app ~/.config/nictalope ~/Library/Application\ Support/nictalope`
   - **Linux:** `rm -f ~/.local/bin/nictalope ~/.local/share/applications/nictalope.desktop && rm -rf ~/.config/nictalope ~/.local/share/nictalope`
   - **Windows:** borra `%LOCALAPPDATA%\Programs\nictalope`, `%APPDATA%\nictalope` y el acceso directo del Menú Inicio.

## Problemas comunes

| Síntoma | Solución |
|---|---|
| macOS: «no se puede abrir porque es de un desarrollador no identificado» | Corre el `xattr` de arriba, o clic derecho › Abrir. |
| `claude` o `gh` «command not found» dentro de nictalope | En macOS y Linux se abre un shell de login: revisa que tu `PATH` esté en `~/.zprofile`, `~/.zshrc` o `~/.bashrc`. |
| Linux: no abre la ventana | Faltan las librerías de X11/Wayland de arriba, o los drivers de OpenGL. |
| Windows: quiero otro shell | `[terminal] shell = "pwsh.exe"` (o `cmd.exe`) en la config. |
| No veo tokens en la barra | Aparecen en paneles con Claude Code, Codex, `agy` u `opencode`, después de su primera respuesta. |
| La config no carga | El error aparece en la barra de estado; mientras tanto sigue la config anterior. |
