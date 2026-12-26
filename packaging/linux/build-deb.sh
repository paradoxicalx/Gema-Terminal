#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export PATH="$CARGO_HOME/bin:$PATH"

PKG_NAME="gema-terminal"
VERSION="$(awk '/^\[workspace\.package\]/{in_sec=1;next} /^\[/{in_sec=0} in_sec && /^version[[:space:]]*=/{gsub(/"/,"",$3); print $3; exit}' "$ROOT_DIR/Cargo.toml")"
if [ -z "$VERSION" ]; then
    echo "Failed to read workspace version from Cargo.toml" >&2
    exit 1
fi
ARCH="$(dpkg --print-architecture 2>/dev/null || echo amd64)"
DEB_ROOT="$ROOT_DIR/dist/deb-root"
DEB_OUT="$ROOT_DIR/dist/${PKG_NAME}_${VERSION}_${ARCH}.deb"

echo "==> Building release binary (gema-app)..."
cargo build --release --locked -p gema-app

BIN_SRC="$ROOT_DIR/target/release/gema-app"
if [ ! -x "$BIN_SRC" ]; then
    echo "Release binary missing at $BIN_SRC" >&2
    exit 1
fi

rm -rf "$DEB_ROOT"
rm -f "$ROOT_DIR"/dist/${PKG_NAME}_*_${ARCH}.deb
mkdir -p \
    "$DEB_ROOT/DEBIAN" \
    "$DEB_ROOT/usr/bin" \
    "$DEB_ROOT/usr/share/applications" \
    "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps"

install -m 0755 "$BIN_SRC" "$DEB_ROOT/usr/bin/$PKG_NAME"
# The licenses of the fonts inside the program require a copy of their text.
install -D -m 0644 -t "$DEB_ROOT/usr/share/doc/$PKG_NAME" "$ROOT_DIR"/crates/gema-app/assets/fonts/*-OFL.txt

cat > "$DEB_ROOT/usr/share/applications/${PKG_NAME}.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Gema Terminal
Comment=Native Rust SSH, SFTP, Mosh, Telnet, Serial, Browser, and AI terminal client
Exec=/usr/bin/gema-terminal
Icon=gema-terminal
Terminal=false
StartupNotify=true
Categories=System;TerminalEmulator;Network;
Keywords=ssh;sftp;terminal;mosh;telnet;serial;browser;ai;
StartupWMClass=gema-terminal
EOF
chmod 0644 "$DEB_ROOT/usr/share/applications/${PKG_NAME}.desktop"

cat > "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps/${PKG_NAME}.svg" <<'EOF'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64">
  <rect x="4" y="6" width="56" height="52" rx="12" fill="#131622" stroke="#1b68ff" stroke-width="3"/>
  <polyline points="17,23 29,32 17,41" fill="none" stroke="#1b68ff" stroke-width="4.5" stroke-linecap="round" stroke-linejoin="round"/>
  <line x1="33" y1="41" x2="47" y2="41" stroke="#e2e8f0" stroke-width="4.5" stroke-linecap="round"/>
</svg>
EOF
chmod 0644 "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps/${PKG_NAME}.svg"

if ! command -v rsvg-convert >/dev/null 2>&1; then
    echo "rsvg-convert is required to render multi-resolution hicolor PNG icons" >&2
    exit 1
fi
for sz in 48 64 128 256 512; do
    ICON_DIR="$DEB_ROOT/usr/share/icons/hicolor/${sz}x${sz}/apps"
    mkdir -p "$ICON_DIR"
    rsvg-convert -w "$sz" -h "$sz" "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps/${PKG_NAME}.svg" -o "$ICON_DIR/${PKG_NAME}.png"
    chmod 0644 "$ICON_DIR/${PKG_NAME}.png"
done

cat > "$DEB_ROOT/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
exit 0
EOF
chmod 0755 "$DEB_ROOT/DEBIAN/postinst"

cp "$DEB_ROOT/DEBIAN/postinst" "$DEB_ROOT/DEBIAN/postrm"
chmod 0755 "$DEB_ROOT/DEBIAN/postrm"

INSTALLED_KB="$(du -sk "$DEB_ROOT/usr" | awk '{print $1}')"
cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: $PKG_NAME
Version: $VERSION
Section: utils
Priority: optional
Architecture: $ARCH
Installed-Size: $INSTALLED_KB
Depends: libc6, libgcc-s1, libx11-6, libwayland-client0, libvulkan1 | libgl1, libdbus-1-3
Maintainer: Gema Terminal Maintainers <ops@gema-terminal.local>
Description: Native Rust SSH and multi-protocol terminal client
 Native desktop SSH, SFTP, Mosh, Telnet, Serial, built-in Chromium browser,
 AI assistant, live terminal sharing, and Zero-Knowledge E2EE Team Sync
 terminal client built with Iced and wgpu.
EOF
chmod 0644 "$DEB_ROOT/DEBIAN/control"

if dpkg-deb --help 2>&1 | grep -q -- '--root-owner-group'; then
    chmod -R g-s "$DEB_ROOT"
    chmod 0755 "$DEB_ROOT" "$DEB_ROOT/DEBIAN"
    dpkg-deb --build --root-owner-group "$DEB_ROOT" "$DEB_OUT"
else
    chmod -R g-s "$DEB_ROOT"
    chmod 0755 "$DEB_ROOT" "$DEB_ROOT/DEBIAN"
    dpkg-deb --build "$DEB_ROOT" "$DEB_OUT"
fi

echo "==> Built: $DEB_OUT"
ls -lh "$BIN_SRC" "$DEB_OUT"
