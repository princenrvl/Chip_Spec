#!/bin/sh
# Builds dist/Chip_Spec.app (Apple silicon + Intel) and the zip the updater downloads.
set -eu
cd "$(dirname "$0")/.."

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# Keep the build machine's folder names out of the binary.
export RUSTFLAGS="--remap-path-prefix=$HOME=/build"
export MACOSX_DEPLOYMENT_TARGET=12.0
for target in aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build --release --locked --target "$target"
done

APP=dist/Chip_Spec.app
rm -rf dist
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create -output "$APP/Contents/MacOS/Chip_Spec" \
    target/aarch64-apple-darwin/release/Chip_Spec target/x86_64-apple-darwin/release/Chip_Spec
cp assets/icon.icns "$APP/Contents/Resources/"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Chip_Spec</string>
  <key>CFBundleDisplayName</key><string>Chip_Spec</string>
  <key>CFBundleIdentifier</key><string>com.nrvl.chipspec</string>
  <key>CFBundleExecutable</key><string>Chip_Spec</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>An NRVL Product. Created by NRVL in NRVL Labs.</string>
</dict></plist>
PLIST
codesign --force --sign - "$APP"
ditto -c -k --keepParent "$APP" dist/Chip_Spec-macos.zip
