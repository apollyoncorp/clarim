#!/bin/sh
# Signs an app for this Mac. Plain, macOS asks for the microphone again after each build. With `CLARIM_KEEP_KEY=1`, a key
# is made once and kept in a keychain of its own, apart from the person's, and the permission stays between builds. To go
# back: `security delete-keychain "$HOME/Library/Application Support/Clarim signing/clarim.keychain-db"`, and delete that
# folder. Neither is for publishing: that takes a Developer ID from Apple. Usage: sign.sh <app>
set -eu
home="$HOME/Library/Application Support/Clarim signing"
chain="$home/clarim.keychain-db"
if [ ! -f "$chain" ] && [ "${CLARIM_KEEP_KEY:-}" != 1 ]; then
  exec codesign --force --sign - "$1"
fi
if [ ! -f "$chain" ]; then
  mkdir -p "$home"
  chmod 700 "$home"
  umask 077
  work=$(mktemp -d)
  openssl rand -hex 24 > "$home/password"
  pass=$(cat "$home/password")
  /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=Clarim local" \
    -addext "keyUsage=critical,digitalSignature" -addext "extendedKeyUsage=critical,codeSigning" \
    -keyout "$work/key.pem" -out "$home/certificate.pem" 2>/dev/null
  /usr/bin/openssl pkcs12 -export -inkey "$work/key.pem" -in "$home/certificate.pem" -out "$work/key.p12" -passout "file:$home/password"
  security create-keychain -p "$pass" "$chain"
  security set-keychain-settings "$chain"
  security import "$work/key.p12" -k "$chain" -P "$pass" -T /usr/bin/codesign >/dev/null
  security set-key-partition-list -S apple-tool:,apple: -s -k "$pass" "$chain" >/dev/null
  rm -f "$work/key.pem" "$work/key.p12"
  rmdir "$work"
fi
security unlock-keychain -p "$(cat "$home/password")" "$chain"
id=$(/usr/bin/openssl x509 -in "$home/certificate.pem" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g')
codesign --force --sign "$id" --keychain "$chain" "$1"
