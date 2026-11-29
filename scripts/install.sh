#!/usr/bin/env bash
# Compila nictalope, arma nictalope.app (ícono + Info.plist), la firma ad-hoc y la instala en ~/Applications.
# Uso: ./scripts/install.sh            (instala)
#      ./scripts/install.sh --no-install (solo arma target/bundle/nictalope.app)
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
APP=target/bundle/nictalope.app
DEST="$HOME/Applications"

echo "› compilando nictalope $VERSION"
cargo build --release

echo "› armando $APP"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/nictalope "$APP/Contents/MacOS/nictalope"

ICONSET=target/bundle/nictalope.iconset
rm -rf "$ICONSET" && mkdir -p "$ICONSET"
./target/release/nictalope --export-icon target/bundle/icon.bmp 1024
sips -s format png target/bundle/icon.bmp --out target/bundle/icon.png >/dev/null
for s in 16 32 128 256 512; do
  sips -z $s $s target/bundle/icon.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  sips -z $d $d target/bundle/icon.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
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
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <!-- Sin App Nap: si macOS la duerme, deja de leer la salida de los agentes. -->
  <key>NSAppSleepDisabled</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
PLIST

codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || echo "  (no se pudo firmar; la app funciona igual)"

if [[ "${1:-}" == "--no-install" ]]; then
  echo "✓ listo: $APP"
  exit 0
fi

mkdir -p "$DEST"
rm -rf "$DEST/nictalope.app"
cp -R "$APP" "$DEST/"
echo "✓ instalada en $DEST/nictalope.app"
echo "  Ábrela desde Launchpad o Spotlight. Para dejarla en el Dock: clic derecho en su ícono › Opciones › Mantener en el Dock."
