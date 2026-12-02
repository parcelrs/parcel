#!/bin/sh
# Builds Parcel.app and installs it to ~/Applications (or $1).
# Usage: scripts/bundle-macos.sh [destination-dir] [--debug] [--no-build]
set -eu
export PATH="$HOME/.cargo/bin:$PATH"
cd "$(dirname "$0")/.."
DEST="${1:-$HOME/Applications}"
PROFILE=release
[ "${2:-}" = "--debug" ] && PROFILE=debug
if [ "${3:-}" != "--no-build" ]; then
  if [ "$PROFILE" = release ]; then cargo build --release; else cargo build; fi
fi
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP="$DEST/Parcel.app"
TMP="$DEST/.Parcel.app.tmp"
rm -rf "$TMP"; mkdir -p "$TMP/Contents/MacOS" "$TMP/Contents/Resources"
cp "target/$PROFILE/parcel" "$TMP/Contents/MacOS/Parcel"
[ -f assets/Parcel.icns ] && cp assets/Parcel.icns "$TMP/Contents/Resources/"
cat > "$TMP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Parcel</string>
  <key>CFBundleDisplayName</key><string>Parcel</string>
  <key>CFBundleIdentifier</key><string>com.insya.parcel</string>
  <key>CFBundleExecutable</key><string>Parcel</string>
  <key>CFBundleIconFile</key><string>Parcel</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>CFBundleDocumentTypes</key><array><dict>
    <key>CFBundleTypeName</key><string>Folder</string>
    <key>CFBundleTypeRole</key><string>Editor</string>
    <key>LSHandlerRank</key><string>Alternate</string>
    <key>LSItemContentTypes</key><array><string>public.folder</string><string>public.directory</string></array>
  </dict></array>
</dict></plist>
PLIST
# A real identity when there is one (PARCEL_SIGN_IDENTITY, else the first "Apple Development" certificate):
# macOS keeps notification permission and other grants for a stable signature, not for an ad-hoc one that
# changes with every build. Ad-hoc otherwise.
IDENTITY="${PARCEL_SIGN_IDENTITY:-$(security find-identity -v -p codesigning 2>/dev/null | sed -n 's/.*"\(Apple Development:[^"]*\)".*/\1/p' | head -1)}"
if [ -n "$IDENTITY" ] && codesign --force --sign "$IDENTITY" "$TMP" >/dev/null 2>&1; then :; else codesign --force --sign - "$TMP" >/dev/null 2>&1 || true; fi
rm -rf "$APP"; mv "$TMP" "$APP"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$APP" 2>/dev/null || true
echo "Installed $APP ($PROFILE)"
