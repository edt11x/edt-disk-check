#!/usr/bin/env bash
#
# Build a .deb package for edt-disk-check from a prebuilt release binary.
#
# The package declares the native tools it shells out to as dependencies, so
# `apt install ./edt-disk-check_<ver>_<arch>.deb` pulls in everything needed
# (e2fsprogs/badblocks, exfatprogs, dosfstools, ntfs-3g, f3, parted, udisks2, pkexec, ...). Shared-library
# dependencies are derived automatically from the binary via ldd + dpkg -S.
#
# Usage:
#   packaging/build-deb.sh [path-to-binary]
#   BIN=/path/to/edt-disk-check packaging/build-deb.sh
#
# Requires a Debian-based build host (dpkg-deb, dpkg).

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

PKG="edt-disk-check"
VERSION="$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/')"
ARCH="$(dpkg --print-architecture)"
BIN="${1:-${BIN:-target/release/${PKG}}}"
OUT_DIR="dist"

if [[ ! -x "$BIN" ]]; then
    echo "error: release binary not found at '$BIN'." >&2
    echo "Build it first with: cargo build --release" >&2
    exit 1
fi

echo ">> Packaging $PKG $VERSION ($ARCH) from $BIN"

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
chmod 0755 "$STAGE"

install -Dm0755 "$BIN" "$STAGE/usr/bin/${PKG}"
install -Dm0644 "packaging/${PKG}.desktop" "$STAGE/usr/share/applications/${PKG}.desktop"
install -Dm0644 "README.md" "$STAGE/usr/share/doc/${PKG}/README.md"

# Derive shared-library package dependencies from the binary. Paths are
# canonicalised first because ldd reports usrmerge symlink paths (/lib/...)
# while dpkg indexes the real files (/usr/lib/...).
derive_lib_deps() {
    local so real pkg
    ldd "$BIN" 2>/dev/null \
        | awk '/=>/ {print $3} !/=>/ {print $1}' \
        | grep '^/' | sort -u \
        | while read -r so; do
            real="$(readlink -f "$so" 2>/dev/null || echo "$so")"
            pkg="$(dpkg -S "$real" 2>/dev/null | head -1 | cut -d: -f1)"
            [[ -z "$pkg" ]] && pkg="$(dpkg -S "$so" 2>/dev/null | head -1 | cut -d: -f1)"
            [[ -n "$pkg" ]] && echo "$pkg"
        done | sort -u
}

LIB_DEPS="$(derive_lib_deps | paste -sd, - | sed 's/,/, /g')"

# Native tools the application invokes at runtime.
# e2fsprogs provides /usr/sbin/badblocks (required for the read-only scan).
TOOL_DEPS="util-linux, coreutils, e2fsprogs, exfatprogs, dosfstools, ntfs-3g, f3, parted, udisks2, pkexec"

if [[ -n "$LIB_DEPS" ]]; then
    DEPENDS="${LIB_DEPS}, ${TOOL_DEPS}"
else
    DEPENDS="${TOOL_DEPS}"
fi

INSTALLED_SIZE="$(du -k -s "$STAGE/usr" | cut -f1)"

mkdir -p "$STAGE/DEBIAN"
cat > "$STAGE/DEBIAN/control" <<EOF
Package: ${PKG}
Version: ${VERSION}
Section: admin
Priority: optional
Architecture: ${ARCH}
Maintainer: STE Automation <ste-automation@vertiv.com>
Installed-Size: ${INSTALLED_SIZE}
Depends: ${DEPENDS}
Recommends: systemd, libgl1, libegl1, libwayland-client0, libxkbcommon0
Description: Graphical USB disk checker and rebuilder
 A Slint + Rust GUI that safely tests USB flash drives for errors (read-only)
 and, behind multiple confirmations, destructively rebuilds them as a clean
 exFAT, FAT32, or NTFS drive. Privileged operations run via pkexec; the app refuses to
 operate on system or non-USB disks.
EOF

mkdir -p "$OUT_DIR"
DEB_PATH="${OUT_DIR}/${PKG}_${VERSION}_${ARCH}.deb"
dpkg-deb --root-owner-group --build "$STAGE" "$DEB_PATH"

echo ">> Built $DEB_PATH"
echo ">> Dependencies: ${DEPENDS}"
