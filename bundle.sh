#!/bin/sh
# Builds Clarim.app, signed by sign.sh.
set -eu
cd "$(dirname "$0")"
PATH="/opt/homebrew/opt/rustup/bin:$PATH"
cargo build --release
app=target/Clarim.app/Contents
mkdir -p "$app/MacOS" "$app/Resources/licenses"
cp target/release/clarim target/release/clarim-hub "$app/MacOS/"
cp desktop/icons/icon.png "$app/Resources/"
cp LICENSE THIRD-PARTY.md "$app/Resources/"
cp licenses/*.txt "$app/Resources/licenses/"
python3 licenses/crates.py > "$app/Resources/licenses/Rust crates.txt"
sips -s format icns desktop/icons/icon.png --out "$app/Resources/icon.icns" >/dev/null
cat > "$app/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleDevelopmentRegion</key><string>en</string>
<key>CFBundleIdentifier</key><string>com.apollyoncorp.clarim</string>
<key>CFBundleName</key><string>Clarim</string>
<key>CFBundleExecutable</key><string>clarim</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>LSMinimumSystemVersion</key><string>13.4</string>
<key>LSUIElement</key><true/>
<key>NSMicrophoneUsageDescription</key><string>Clarim listens after you tap or hold the face or the key of an agent. If you turn on calling by name, it also listens without a tap.</string>
</dict></plist>
PLIST
mkdir -p "$app/Resources/en.lproj" "$app/Resources/pt-BR.lproj"
: > "$app/Resources/en.lproj/InfoPlist.strings"
cat > "$app/Resources/pt-BR.lproj/InfoPlist.strings" <<'TEXTS'
NSMicrophoneUsageDescription = "O Clarim ouve depois que você toca ou segura o rosto ou a tecla de um agente. Se você ligar a opção de chamar pelo nome, ouve também sem o toque.";
TEXTS
./sign.sh target/Clarim.app
echo "target/Clarim.app"
