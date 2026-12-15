#!/bin/sh
# Build the viewer for macOS and wrap it as target/release/Annaiki.app, with
# MoltenVK inside it, so it runs on a Mac without Homebrew.
#
# Needs: Xcode's command line tools, Rust, and
#   brew install molten-vk shaderc
set -e
cd "$(dirname "$0")/.."
cargo build --release -p annaiki
app=target/release/Annaiki.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Frameworks"
cp target/release/annaiki "$app/Contents/MacOS/"
mvk="$(brew --prefix molten-vk 2>/dev/null || echo /opt/homebrew)/lib/libMoltenVK.dylib"
if [ -f "$mvk" ]; then
    cp "$mvk" "$app/Contents/Frameworks/"
else
    echo "MoltenVK not found ($mvk): the app will need a Vulkan loader installed" >&2
fi
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>annaiki</string>
    <key>CFBundleIdentifier</key><string>me.correspondwith.annaiki</string>
    <key>CFBundleName</key><string>annaiki</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
# Ad-hoc signed, as Apple silicon requires of anything it runs.
codesign --force --deep --sign - "$app" 2>/dev/null || true
echo "built $app"
echo "run:  open $app --args /path/to/map.akt [options]"
echo "  or: $app/Contents/MacOS/annaiki /path/to/map.akt [options]"
