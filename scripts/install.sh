#!/usr/bin/env bash
# Instala nictalope desde el código.
#   macOS: arma nictalope.app (ícono + Info.plist), la firma ad-hoc y la deja en /Applications (o en
#          ~/Applications si no se puede escribir ahí), registrada en Spotlight y LaunchServices.
#   Linux: copia el binario a ~/.local/bin y agrega nictalope al menú de aplicaciones.
# Uso: ./scripts/install.sh               compila e instala
#      ./scripts/install.sh --no-install  solo arma el paquete en target/bundle
# NICTALOPE_PREBUILT_BIN=/ruta/binario usa un binario ya compilado (lo usa el workflow de releases).
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
OS=$(uname -s)
NO_INSTALL=${1:-}

if [[ -n "${NICTALOPE_PREBUILT_BIN:-}" ]]; then
  BIN="$NICTALOPE_PREBUILT_BIN"
else
  echo "› compilando nictalope $VERSION"
  cargo build --release
  BIN=target/release/nictalope
fi
mkdir -p target/bundle

if [[ "$OS" == "Darwin" ]]; then
  APP=target/bundle/nictalope.app
  echo "› armando $APP"
  rm -rf "$APP"
  mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
  cp "$BIN" "$APP/Contents/MacOS/nictalope"

  ICONSET=target/bundle/nictalope.iconset
  rm -rf "$ICONSET" && mkdir -p "$ICONSET"
  for s in 16 32 128 256 512; do
    "$BIN" --export-icon "$ICONSET/icon_${s}x${s}.png" "$s"
    "$BIN" --export-icon "$ICONSET/icon_${s}x${s}@2x.png" "$((s * 2))"
  done
  iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/nictalope.icns"

  cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>nictalope</string>
  <key>CFBundleDisplayName</key><string>nictalope</string>
  <key>CFBundleIdentifier</key><string>io.github.santiago1916.nictalope</string>
  <key>CFBundleExecutable</key><string>nictalope</string>
  <key>CFBundleIconFile</key><string>nictalope</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <!-- Sin App Nap: si macOS la duerme, deja de leer la salida de los agentes. -->
  <key>NSAppSleepDisabled</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>nictalope usa el micrófono para dictar prompts a tus agentes de IA.</string>
  <key>NSSpeechRecognitionUsageDescription</key><string>nictalope usa el reconocimiento de voz para transcribir lo que dictas.</string>
</dict>
</plist>
PLIST
  codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || echo "  (no se pudo firmar; la app funciona igual)"

  [[ "$NO_INSTALL" == "--no-install" ]] && { echo "✓ listo: $APP"; exit 0; }
  # /Applications si se puede escribir sin sudo (cuentas de administrador): Spotlight la indexa siempre.
  # Si no, ~/Applications. NICTALOPE_APP_DIR fuerza otra carpeta.
  if [[ -n "${NICTALOPE_APP_DIR:-}" ]]; then
    DEST_DIR="$NICTALOPE_APP_DIR"
  elif [[ -w /Applications ]]; then
    DEST_DIR=/Applications
  else
    DEST_DIR="$HOME/Applications"
  fi
  mkdir -p "$DEST_DIR"
  rm -rf "$DEST_DIR/nictalope.app"
  cp -R "$APP" "$DEST_DIR/"
  # Una copia vieja en la otra carpeta haría que Spotlight y el Dock abran la versión equivocada.
  for old in /Applications "$HOME/Applications"; do
    [[ "$old" != "$DEST_DIR" && -d "$old/nictalope.app" ]] && rm -rf "$old/nictalope.app" && echo "  (quité la copia vieja de $old)"
  done
  # Que aparezca ya en Spotlight y en Abrir con…, sin esperar a que macOS la descubra solo.
  LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
  [[ -x "$LSREGISTER" ]] && "$LSREGISTER" -f "$DEST_DIR/nictalope.app" >/dev/null 2>&1 || true
  mdimport "$DEST_DIR/nictalope.app" >/dev/null 2>&1 || true
  echo "✓ instalada en $DEST_DIR/nictalope.app"
  echo "  Ábrela desde Spotlight o Launchpad. Para el Dock: clic derecho en el ícono › Opciones › Mantener en el Dock."

elif [[ "$OS" == "Linux" ]]; then
  PKG=target/bundle/linux
  rm -rf "$PKG" && mkdir -p "$PKG"
  cp "$BIN" "$PKG/nictalope"
  "$BIN" --export-icon "$PKG/nictalope.png" 256
  cat > "$PKG/nictalope.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=nictalope
GenericName=Terminal
Comment=Terminal para trabajar con agentes de IA
Exec=nictalope
Icon=nictalope
Terminal=false
Categories=System;TerminalEmulator;Development;
StartupWMClass=nictalope
DESKTOP
  [[ "$NO_INSTALL" == "--no-install" ]] && { echo "✓ listo: $PKG"; exit 0; }
  mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications" "$HOME/.local/share/icons/hicolor/256x256/apps"
  install -m 755 "$PKG/nictalope" "$HOME/.local/bin/nictalope"
  install -m 644 "$PKG/nictalope.png" "$HOME/.local/share/icons/hicolor/256x256/apps/nictalope.png"
  sed "s|^Exec=nictalope|Exec=$HOME/.local/bin/nictalope|" "$PKG/nictalope.desktop" > "$HOME/.local/share/applications/nictalope.desktop"
  command -v update-desktop-database >/dev/null && update-desktop-database "$HOME/.local/share/applications" || true
  echo "✓ instalado en ~/.local/bin/nictalope y en el menú de aplicaciones"
  [[ ":$PATH:" == *":$HOME/.local/bin:"* ]] || echo "  Agrega ~/.local/bin a tu PATH para abrirlo desde la terminal."
else
  echo "Sistema no soportado por este script ($OS). En Windows usa scripts\\install.ps1." >&2
  exit 1
fi
