#!/usr/bin/env bash
# Checks prepare-release.sh with a throwaway key and stand-ins for the packages.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf -- "$WORK"' EXIT
fail() { echo "FAILED: $*" >&2; exit 1; }

openssl genpkey -algorithm ed25519 -out "$WORK/key.pem"
openssl pkey -in "$WORK/key.pem" -pubout -outform DER > "$WORK/pub.der"
tail -c 32 "$WORK/pub.der" | base64 > "$WORK/key.pub"
export GEMA_SIGNING_KEY="$WORK/key.pem" GEMA_UPDATE_PUBKEY="$WORK/key.pub" GEMA_RELEASE_OUT="$WORK/out"

mkdir -p "$WORK/deb/DEBIAN"
chmod g-s "$WORK/deb/DEBIAN" # inherited when TMPDIR is a folder with the setgid bit
printf 'Package: gema-terminal\nVersion: 9.9.9\nArchitecture: amd64\nMaintainer: Test <test@example.com>\nDescription: Test\n' \
    > "$WORK/deb/DEBIAN/control"
DEB="$WORK/gema-terminal_9.9.9_amd64.deb"
dpkg-deb --build --root-owner-group "$WORK/deb" "$DEB" >/dev/null
SETUP="$WORK/gema-terminal_9.9.9_x64-setup.exe"
echo "setup" > "$SETUP"
DMG="$WORK/gema-terminal_9.9.9_universal.dmg"
echo "image" > "$DMG"
echo "- Test" > "$WORK/notes.txt"
prepare() { "$HERE/prepare-release.sh" "$WORK/notes.txt" --deb "$DEB" "$@" > "$WORK/log" 2>&1; }

check() { # system=file ...
    python3 -I - "$WORK/out" "$@" <<'PY' || fail "update.json is wrong"
import hashlib, json, os, sys
out, *expected = sys.argv[1:]
files = json.load(open(f"{out}/update.json"))["files"]
expected = dict(e.split("=", 1) for e in expected)
assert files.keys() == expected.keys(), files
for system, path in expected.items():
    data = open(path, "rb").read()
    name = os.path.basename(path)
    assert files[system] == {"name": name, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
    assert open(f"{out}/{name}", "rb").read() == data
PY
    base64 -d "$WORK/out/update.json.sig" > "$WORK/sig"
    openssl pkeyutl -verify -rawin -pubin -keyform DER -inkey "$WORK/pub.der" \
        -in "$WORK/out/update.json" -sigfile "$WORK/sig" >/dev/null || fail "the signature is wrong"
}

prepare --windows "$SETUP" --macos "$DMG" || { cat "$WORK/log"; fail "all packages"; }
check "linux-x86_64=$DEB" "windows-x86_64=$SETUP" "macos-aarch64=$DMG" "macos-x86_64=$DMG"

# The leftovers of the run before must not end up in this release.
prepare || { cat "$WORK/log"; fail "only Linux"; }
check "linux-x86_64=$DEB"
[ ! -e "$WORK/out/$(basename "$SETUP")" ] || fail "an old setup was kept"
[ ! -e "$WORK/out/$(basename "$DMG")" ] || fail "an old disk image was kept"

refuse() { # option file
    echo "wrong" > "$WORK/$2"
    rm -rf "$WORK/out"
    if prepare "$1" "$WORK/$2"; then fail "$2 was accepted as $1"; fi
    [ ! -e "$WORK/out/update.json.sig" ] || fail "$2 was signed"
}
refuse --windows gema-terminal_9.9.8_x64-setup.exe
refuse --windows setup.exe
refuse --macos gema-terminal_9.9.8_universal.dmg
refuse --macos gema.dmg
echo "Release scripts: ok"
