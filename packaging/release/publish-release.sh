#!/usr/bin/env bash
# Signs and publishes a release that GitHub Actions built from a version tag.
# Nothing is compiled here; only the finished packages are downloaded.
#
#   packaging/release/publish-release.sh 1.2.0
set -euo pipefail

REPO="paradoxicalx/Gema-Terminal"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

fail() { echo "$*" >&2; exit 1; }

VERSION="${1:-}"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "Usage: $0 VERSION (for example 1.2.0)"
TAG="v$VERSION"

# The tag in this repository says which source was meant to be released.
COMMIT="$(git rev-parse --verify --quiet "refs/tags/$TAG^{commit}")" \
    || fail "There is no tag $TAG in this repository."
git merge-base --is-ancestor "$COMMIT" HEAD || fail "Tag $TAG is not part of the current branch."

DRAFT="$(gh release view "$TAG" --repo "$REPO" --json isDraft --jq .isDraft 2>/dev/null)" \
    || fail "There is no draft for $TAG yet. See https://github.com/$REPO/actions"
[ "$DRAFT" = "true" ] || fail "$TAG is already published."

WORK="$(mktemp -d)"
trap 'rm -rf -- "$WORK"' EXIT
echo "==> Downloading the packages"
gh release download "$TAG" --repo "$REPO" --pattern 'gema-terminal_*' --dir "$WORK/draft"
DEB="$WORK/draft/gema-terminal_${VERSION}_amd64.deb"
SETUP="$WORK/draft/gema-terminal_${VERSION}_x64-setup.exe"
DMG="$WORK/draft/gema-terminal_${VERSION}_universal.dmg"
for FILE in "$DEB" "$SETUP" "$DMG"; do
    [ -f "$FILE" ] || fail "The draft does not contain $(basename "$FILE")."
done
[ "$(dpkg-deb -f "$DEB" Version)" = "$VERSION" ] || fail "The package has a different version."

echo "==> Checking that GitHub built them from commit ${COMMIT:0:12}"
for FILE in "$DEB" "$SETUP" "$DMG"; do
    gh attestation verify "$FILE" --repo "$REPO" \
        --signer-workflow "$REPO/.github/workflows/release.yml" \
        --source-digest "$COMMIT" --source-ref "refs/tags/$TAG" \
        --deny-self-hosted-runners >/dev/null \
        || fail "$(basename "$FILE") was not built by the release workflow from this commit. Nothing was signed."
done

git show "$COMMIT:packaging/release/notes-$VERSION.txt" > "$WORK/notes.txt"
echo "==> Signing (enter the passphrase of your signing key)"
GEMA_RELEASE_OUT="$WORK/out" "$ROOT_DIR/packaging/release/prepare-release.sh" \
    "$WORK/notes.txt" --deb "$DEB" --windows "$SETUP" --macos "$DMG" >/dev/null

echo
echo "Gema Terminal $VERSION is signed. These notes are shown to everyone:"
sed 's/^/    /' "$WORK/notes.txt"
read -r -p "Publish it now? [y/N] " ANSWER
case "$ANSWER" in y|Y|yes) ;; *) fail "Not published. The draft was not changed." ;; esac

gh release upload "$TAG" --repo "$REPO" --clobber "$WORK/out/update.json" "$WORK/out/update.json.sig"
gh release edit "$TAG" --repo "$REPO" --draft=false --latest >/dev/null
echo "Published: https://github.com/$REPO/releases/tag/$TAG"
