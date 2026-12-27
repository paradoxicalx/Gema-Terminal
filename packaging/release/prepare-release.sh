#!/usr/bin/env bash
# Builds the Linux package and signs the update information for one release.
# Nothing is uploaded: the command to publish is printed at the end.
#
#   packaging/release/prepare-release.sh NOTES.txt [--deb FILE] [--windows FILE] [--macos FILE]
#
# --deb signs an already built package instead of building one. --windows and
# --macos add the packages of the same version that only GitHub Actions can build.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
KEY="${GEMA_SIGNING_KEY:-$HOME/.config/gema-release/update-signing-key.pem}"
PUB="${GEMA_UPDATE_PUBKEY:-$ROOT_DIR/crates/gema-update/update-key.pub}"
OUT="${GEMA_RELEASE_OUT:-$ROOT_DIR/dist/release}"

fail() { echo "$*" >&2; exit 1; }

NOTES="${1:-}"
[ -f "$NOTES" ] || fail "Usage: $0 NOTES.txt [--deb FILE] [--windows FILE] [--macos FILE]"
shift
DEB=""
SETUP=""
DMG=""
while [ $# -gt 0 ]; do
    case "$1" in
        --deb) DEB="${2:?--deb needs a file}" ;;
        --windows) SETUP="${2:?--windows needs a file}" ;;
        --macos) DMG="${2:?--macos needs a file}" ;;
        *) fail "Unknown option $1." ;;
    esac
    shift 2
done

[ -f "$KEY" ] || fail "No signing key at $KEY. Run packaging/release/create-signing-key.sh first."
PUBLIC="$(grep -v '^[[:space:]]*\(#\|$\)' "$PUB" | head -n 1 || true)"
[ -n "$PUBLIC" ] || fail "$PUB contains no public key."

if [ -z "$DEB" ]; then
    "$ROOT_DIR/packaging/linux/build-deb.sh"
    DEB="$(ls "$ROOT_DIR"/dist/gema-terminal_*.deb)"
fi
# Everything about the release comes from the package itself, so the signed
# version is always the version that gets installed.
VERSION="$(dpkg-deb -f "$DEB" Version)"
case "$(dpkg-deb -f "$DEB" Architecture)" in
    amd64) PLATFORM="linux-x86_64" ;;
    arm64) PLATFORM="linux-aarch64" ;;
    *) fail "Unsupported package architecture." ;;
esac
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "Version $VERSION is not major.minor.patch."
if [ -n "$SETUP" ] && [ "$(basename "$SETUP")" != "gema-terminal_${VERSION}_x64-setup.exe" ]; then
    fail "$(basename "$SETUP") is not the Windows setup of version $VERSION."
fi
if [ -n "$DMG" ] && [ "$(basename "$DMG")" != "gema-terminal_${VERSION}_universal.dmg" ]; then
    fail "$(basename "$DMG") is not the macOS disk image of version $VERSION."
fi

mkdir -p "$OUT"
rm -f -- "$OUT"/gema-terminal_*.deb "$OUT"/gema-terminal_*-setup.exe "$OUT"/gema-terminal_*.dmg "$OUT/update.json" "$OUT/update.json.sig" "$OUT/notes.txt"
cp -- "$DEB" "$OUT/"
cp -- "$NOTES" "$OUT/notes.txt"
DEB="$OUT/$(basename "$DEB")"
PACKAGES=("$PLATFORM" "$DEB")
if [ -n "$SETUP" ]; then
    cp -- "$SETUP" "$OUT/"
    PACKAGES+=("windows-x86_64" "$OUT/$(basename "$SETUP")")
fi
if [ -n "$DMG" ]; then
    cp -- "$DMG" "$OUT/"
    # One app for both processors.
    PACKAGES+=("macos-aarch64" "$OUT/$(basename "$DMG")" "macos-x86_64" "$OUT/$(basename "$DMG")")
fi

python3 -I - "$VERSION" "$NOTES" "${PACKAGES[@]}" > "$OUT/update.json" <<'PY'
import hashlib, json, os, sys
version, notes, *packages = sys.argv[1:]

def describe(path):
    data = open(path, "rb").read()
    return {
        "name": os.path.basename(path),
        "size": len(data),
        "sha256": hashlib.sha256(data).hexdigest(),
    }

json.dump({
    "version": version,
    "notes": open(notes, encoding="utf-8").read().strip(),
    "files": {system: describe(path) for system, path in zip(packages[::2], packages[1::2])},
}, sys.stdout, indent=2, ensure_ascii=False)
PY

WORK="$(mktemp -d)"
trap 'rm -rf -- "$WORK"' EXIT
openssl pkeyutl -sign -rawin -inkey "$KEY" -in "$OUT/update.json" -out "$WORK/sig"
base64 -w 0 "$WORK/sig" > "$OUT/update.json.sig"

# Check against the key inside the app, not the one that just signed.
{ printf '\x30\x2a\x30\x05\x06\x03\x2b\x65\x70\x03\x21\x00'; echo "$PUBLIC" | base64 -d; } > "$WORK/pub.der"
if ! openssl pkeyutl -verify -rawin -pubin -keyform DER -inkey "$WORK/pub.der" \
    -in "$OUT/update.json" -sigfile "$WORK/sig" >/dev/null 2>&1; then
    rm -f -- "$OUT/update.json.sig"
    fail "The signing key does not match the public key in the app. Nothing was signed."
fi

echo
echo "Release $VERSION is ready in $OUT"
echo "Commit and push the source first, then publish with:"
echo
echo "  gh release create v$VERSION --title \"Gema Terminal $VERSION\" --notes-file \"$OUT/notes.txt\" \"$OUT\"/gema-terminal_* \"$OUT/update.json\" \"$OUT/update.json.sig\""
