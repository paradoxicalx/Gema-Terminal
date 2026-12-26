#!/usr/bin/env bash
# Builds the installer and signs the update information for one release.
# Nothing is uploaded: the command to publish is printed at the end.
#
#   packaging/release/prepare-release.sh NOTES.txt [--deb FILE]
#
# --deb signs an already built package instead of building one.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
KEY="${GEMA_SIGNING_KEY:-$HOME/.config/gema-release/update-signing-key.pem}"
PUB="${GEMA_UPDATE_PUBKEY:-$ROOT_DIR/crates/gema-update/update-key.pub}"
OUT="${GEMA_RELEASE_OUT:-$ROOT_DIR/dist/release}"

fail() { echo "$*" >&2; exit 1; }

NOTES="${1:-}"
[ -f "$NOTES" ] || fail "Usage: $0 NOTES.txt [--deb FILE]"
DEB=""
if [ "${2:-}" = "--deb" ]; then DEB="${3:?--deb needs a file}"; fi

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

mkdir -p "$OUT"
rm -f -- "$OUT"/gema-terminal_*.deb "$OUT/update.json" "$OUT/update.json.sig" "$OUT/notes.txt"
cp -- "$DEB" "$OUT/"
cp -- "$NOTES" "$OUT/notes.txt"
DEB="$OUT/$(basename "$DEB")"

python3 -I - "$VERSION" "$PLATFORM" "$DEB" "$NOTES" > "$OUT/update.json" <<'PY'
import hashlib, json, os, sys
version, platform, deb, notes = sys.argv[1:]
data = open(deb, "rb").read()
json.dump({
    "version": version,
    "notes": open(notes, encoding="utf-8").read().strip(),
    "files": {platform: {
        "name": os.path.basename(deb),
        "size": len(data),
        "sha256": hashlib.sha256(data).hexdigest(),
    }},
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
echo "  gh release create v$VERSION --title \"Gema Terminal $VERSION\" --notes-file \"$OUT/notes.txt\" \"$DEB\" \"$OUT/update.json\" \"$OUT/update.json.sig\""
