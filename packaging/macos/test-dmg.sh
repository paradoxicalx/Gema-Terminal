#!/usr/bin/env bash
# Installs, starts, updates and removes Gema for real. Only for a computer that is
# thrown away afterwards: it replaces /Applications/Gema Terminal.app and ends
# every running Gema.
#
#   packaging/macos/test-dmg.sh NEW.dmg OLD.dmg VERSION
#
# UPDATE_TEST is the test program of gema-update, which does the update.
set -euo pipefail

NEW="$1"
OLD="$2"
VERSION="$3"
PICTURES="${PICTURES:-pictures}"
APP="/Applications/Gema Terminal.app"
PROGRAM="$APP/Contents/MacOS/gema-terminal"
VAULT="$HOME/Library/Application Support/gema-terminal/vault.db"
IMAGE="$(mktemp -d)"
mkdir -p "$PICTURES"

picture() { screencapture -x "$PICTURES/$1.png" || echo "::warning::No picture $1"; }
check() {
    local what="$1"
    shift
    "$@" || { picture failed; echo "FAILED: $what"; exit 1; }
    echo "ok: $what"
}
version() { /usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist"; }
has_version() { [ "$(version)" = "$1" ]; }
gema_pid() { pgrep -f "^$PROGRAM" | head -n 1; }
is_running() { [ -n "$(gema_pid)" ]; }
stop_gema() { pkill -f "^$PROGRAM" || true; sleep 2; }
wait_until() {
    for _ in $(seq 1 40); do
        if "$@"; then return 0; fi
        sleep 0.5
    done
    return 1
}
install_from() {
    # macOS is sometimes busy for a moment.
    for ATTEMPT in 1 2 3 4 5; do
        hdiutil attach -quiet -readonly -nobrowse -mountpoint "$IMAGE" "$1" && break
        [ "$ATTEMPT" -lt 5 ] || exit 1
        sleep "$ATTEMPT"
    done
    check "the image shows the Applications folder" [ "$(readlink "$IMAGE/Applications")" = /Applications ]
    rm -rf "$APP"
    ditto "$IMAGE/Gema Terminal.app" "$APP"
    hdiutil detach -quiet "$IMAGE" || hdiutil detach -quiet -force "$IMAGE"
}

install_from "$OLD"
check "the older version is installed" has_version 0.0.1
check "the signature is intact" codesign --verify --deep --strict "$APP"
check "it runs on both processors" lipo "$PROGRAM" -verify_arch arm64 x86_64
for FILE in LICENSE THIRD-PARTY-LICENSES.txt OpenSans-OFL.txt NotoSansMono-OFL.txt; do
    check "$FILE is installed" [ -s "$APP/Contents/Resources/licenses/$FILE" ]
done
check "the icon is valid" iconutil -c iconset -o "$IMAGE.iconset" "$APP/Contents/Resources/gema-terminal.icns"

# "open" hands its own settings to the app, a click in Finder has none to give.
open_like_finder() { env -i HOME="$HOME" USER="$USER" /usr/bin/open -n "$APP"; }
open_like_finder
check "Gema starts" wait_until is_running
sleep 8
check "and keeps running" is_running
check "the vault exists" [ -f "$VAULT" ]
PID="$(gema_pid)"
SETTINGS="$(ps eww -o command= -p "$PID" | tr ' ' '\n' | grep -E '^(PATH|LANG|LC_CTYPE|SHELL)=' || true)"
echo "$SETTINGS"
check "Gema finds the programs of Homebrew" grep -q '^PATH=/opt/homebrew/bin:/usr/local/bin:' <<< "$SETTINGS"
check "Gema knows the text encoding" grep -qx 'LC_CTYPE=UTF-8' <<< "$SETTINGS"
picture running

export GEMA_TEST_DMG="$NEW" GEMA_TEST_APP="$APP" GEMA_TEST_VERSION="$VERSION"
check "the update works while Gema runs" "$UPDATE_TEST" --ignored --exact install::macos::tests::replaces_a_real_app
check "the new version is installed" has_version "$VERSION"
check "its signature is intact" codesign --verify --deep --strict "$APP"
check "the running Gema continues" [ "$(gema_pid)" = "$PID" ]
check "nothing is left behind" [ -z "$(find /Applications -maxdepth 1 -name '.gema-terminal-update-*')" ]
stop_gema
open_like_finder
check "the new version starts" wait_until is_running
sleep 8
check "and keeps running, too" is_running
stop_gema

if arch -x86_64 /usr/bin/true 2>/dev/null; then
    arch -x86_64 "$PROGRAM" > /dev/null 2>&1 &
    INTEL=$!
    sleep 10
    check "the Intel program runs" kill -0 "$INTEL"
    kill "$INTEL"
else
    echo "::warning::This Mac cannot translate Intel programs, so that half was only compiled"
fi

rm -rf "$APP"
check "the vault stays after removing the app" [ -f "$VAULT" ]
echo "ALL CHECKS PASSED"
