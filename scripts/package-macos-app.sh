#!/bin/bash
# Builds Catalyst.app and a drag-to-Applications disk image for one Mac architecture.
#
#   scripts/package-macos-app.sh <version> <binary> <darwin-arm64|darwin-x64> <outdir>
#
# Writes <outdir>/Catalyst-<version>-<platform>.dmg. The app is ad-hoc signed so Apple
# silicon will launch it; it is not notarized.

set -euo pipefail

if [ "$#" -ne 4 ]; then
  echo "Usage: scripts/package-macos-app.sh <version> <binary> <darwin-arm64|darwin-x64> <outdir>" >&2
  exit 1
fi

version=$1
binary=$2
platform=$3
outdir=$4

case "$platform" in
  darwin-arm64 | darwin-x64) ;;
  *)
    echo "Catalyst has no macOS desktop build for $platform." >&2
    exit 1
    ;;
esac

if [ ! -f "$binary" ]; then
  echo "Missing Catalyst executable: $binary" >&2
  exit 1
fi

root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
icon_src="$root/resources/icon.png"
if [ ! -f "$icon_src" ]; then
  echo "Missing resources/icon.png." >&2
  exit 1
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

app="$work/Catalyst.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 "$binary" "$app/Contents/MacOS/catalyst"

iconset="$work/Catalyst.iconset"
mkdir -p "$iconset"
make_icon() {
  sips -z "$2" "$2" "$icon_src" --out "$iconset/$1" >/dev/null
}
make_icon icon_16x16.png 16
make_icon icon_16x16@2x.png 32
make_icon icon_32x32.png 32
make_icon icon_32x32@2x.png 64
make_icon icon_128x128.png 128
make_icon icon_128x128@2x.png 256
make_icon icon_256x256.png 256
make_icon icon_256x256@2x.png 512
make_icon icon_512x512.png 512
iconutil -c icns "$iconset" -o "$app/Contents/Resources/Catalyst.icns"

cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>Catalyst</string>
  <key>CFBundleExecutable</key>
  <string>catalyst</string>
  <key>CFBundleIconFile</key>
  <string>Catalyst</string>
  <key>CFBundleIdentifier</key>
  <string>com.leifiyoo.catalyst</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Catalyst</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>$version</string>
  <key>CFBundleVersion</key>
  <string>$version</string>
  <key>LSMinimumSystemVersion</key>
  <string>12.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
EOF

# Apple silicon refuses unsigned arm64 binaries. Ad-hoc signing is enough to launch;
# Gatekeeper still asks the user to confirm a download that Apple has not notarized.
codesign --force --deep --sign - "$app"

reported=$("$app/Contents/MacOS/catalyst" --version)
if [ "$reported" != "Catalyst $version" ]; then
  echo "The packaged app reported '$reported', expected 'Catalyst $version'." >&2
  exit 1
fi

stage="$work/dmg"
mkdir -p "$stage"
cp -R "$app" "$stage/Catalyst.app"
ln -s /Applications "$stage/Applications"

mkdir -p "$outdir"
dmg="$outdir/Catalyst-$version-$platform.dmg"
rm -f "$dmg"
hdiutil create -volname "Catalyst" -srcfolder "$stage" -ov -format UDZO "$dmg" >/dev/null
echo "Wrote $dmg"
