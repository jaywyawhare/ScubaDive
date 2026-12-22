#!/bin/sh
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n 1)
app="$2/ScubaDive.app"
icons=$(mktemp -d)/icon.iconset
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$icons"
cp "$1" "$app/Contents/MacOS/scubadive"
for size in 16 32 128 256 512; do
  sips -z $size $size "$root/assets/icon.png" --out "$icons/icon_${size}x$size.png" >/dev/null
  double=$((size * 2))
  sips -z $double $double "$root/assets/icon.png" --out "$icons/icon_${size}x$size@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/icon.icns"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>scubadive</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundleIdentifier</key><string>app.scubadive</string>
  <key>CFBundleName</key><string>ScubaDive</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>LSUIElement</key><true/>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>To hear a task while you hold the key.</string>
  <key>NSSpeechRecognitionUsageDescription</key><string>To turn what you say into a task, on this Mac.</string>
</dict>
</plist>
PLIST
identity=${CODESIGN_IDENTITY:-$(security find-identity -v -p codesigning |
  sed -nE 's/.*"((Developer ID Application|Apple Development).*)"/\1/p' | head -n 1)}
if [ -z "$identity" ]; then
  echo "No signing certificate: macOS will ask for permissions again after each build." >&2
  identity=-
fi
codesign --force --sign "$identity" "$app"
