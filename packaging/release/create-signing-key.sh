#!/usr/bin/env bash
# Creates the Ed25519 key that signs updates. Run once, by the owner.
#
# The private key stays on this computer, outside the repository, protected by a
# passphrase. Back it up: without it, installed apps never accept another update.
# The public key is written into the app and is meant to be committed.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
KEY="${GEMA_SIGNING_KEY:-$HOME/.config/gema-release/update-signing-key.pem}"
PUB="${GEMA_UPDATE_PUBKEY:-$ROOT_DIR/crates/gema-update/update-key.pub}"

if [ -e "$KEY" ]; then
    echo "A signing key already exists at $KEY; it was not changed." >&2
    exit 1
fi
if grep -qv '^[[:space:]]*\(#\|$\)' "$PUB"; then
    echo "$PUB already contains a public key." >&2
    echo "Replacing it would cut off every installed app from updates. Restore the matching private key instead." >&2
    exit 1
fi

umask 077
mkdir -p "$(dirname "$KEY")"
trap 'rm -f -- "$KEY.new"' EXIT
CIPHER=(-aes-256-cbc)
if [ "${1:-}" = "--no-passphrase" ]; then CIPHER=(); fi
# Reading the public key back also proves that the passphrase was typed correctly.
openssl genpkey -algorithm ed25519 "${CIPHER[@]}" -out "$KEY.new"
echo "Enter the passphrase again to read the public key."
PUBLIC="$(openssl pkey -in "$KEY.new" -pubout -outform DER | tail -c 32 | base64)"
[ "${#PUBLIC}" -eq 44 ] || { echo "Could not read the public key." >&2; exit 1; }

mv -n -- "$KEY.new" "$KEY"
umask 022
{ grep '^#' "$PUB" || true; echo "$PUBLIC"; } > "$PUB.new"
mv -- "$PUB.new" "$PUB"

echo
echo "Private key: $KEY"
echo "  Back up this file and its passphrase somewhere safe. Never commit or share it."
echo "Public key:  $PUB"
echo "  Commit this file. Builds made from now on accept updates signed with this key."
