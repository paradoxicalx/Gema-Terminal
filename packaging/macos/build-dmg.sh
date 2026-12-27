#!/usr/bin/env bash
# Builds Gema for Apple and Intel processors and packs it into
# dist/gema-terminal_VERSION_universal.dmg. Needs a Mac with Rust and Xcode's
# command line tools. CI and releases use this script too.
#
#   packaging/macos/build-dmg.sh [--skip-build] [--version X.Y.Z]
#
# --skip-build packs the programs that were built before. --version labels such a
# package differently, which the test uses to have something older to update.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

VERSION="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' Cargo.toml)"
BUILD=yes
while [ $# -gt 0 ]; do
    case "$1" in
        --skip-build) BUILD=no; shift ;;
        --version) VERSION="${2:?--version needs a number}"; shift 2 ;;
        *) echo "Unknown option $1." >&2; exit 1 ;;
    esac
done
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Version $VERSION is not major.minor.patch." >&2; exit 1; }

TARGETS=(aarch64-apple-darwin x86_64-apple-darwin)
if [ "$BUILD" = yes ]; then
    rustup target add "${TARGETS[@]}"
    # The same as LSMinimumSystemVersion in Info.plist.
    export MACOSX_DEPLOYMENT_TARGET=11.0
    for TARGET in "${TARGETS[@]}"; do
        cargo build --release --locked -p gema-app --target "$TARGET"
    done
fi

CONTENT=dist/macos
APP="$CONTENT/Gema Terminal.app"
DMG="dist/gema-terminal_${VERSION}_universal.dmg"
rm -rf "$CONTENT" "$DMG"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/licenses"
lipo -create -output "$APP/Contents/MacOS/gema-terminal" \
    target/aarch64-apple-darwin/release/gema-app target/x86_64-apple-darwin/release/gema-app
sed "s/@VERSION@/$VERSION/" packaging/macos/Info.plist > "$APP/Contents/Info.plist"
cp packaging/macos/gema-terminal.icns "$APP/Contents/Resources/"
cp LICENSE THIRD-PARTY-LICENSES.txt crates/gema-app/assets/fonts/*-OFL.txt "$APP/Contents/Resources/licenses/"

# Without any signature Apple processors refuse to run a program. This one ("-")
# only shows changes; it does not say who made the app.
codesign --force --sign - "$APP"
codesign --verify --deep --strict "$APP"

ln -s /Applications "$CONTENT/Applications"
# Other programs on the computer sometimes hold on to a new image for a moment.
for ATTEMPT in 1 2 3; do
    hdiutil create -quiet -volname "Gema Terminal" -srcfolder "$CONTENT" -fs HFS+ -format UDZO "$DMG" && break
    [ "$ATTEMPT" -lt 3 ] || exit 1
    rm -f "$DMG"
    sleep 5
done
rm -rf "$CONTENT"
echo "Built $DMG"
