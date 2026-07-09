#!/usr/bin/env bash
#
# Universal installer for edt-disk-check (USB Disk Checker).
#
# Installs a prebuilt binary plus the desktop launcher, and installs the native
# tool dependencies using whichever package manager the system provides
# (apt / dnf / pacman / zypper).
#
# Usage:
#   sudo ./install.sh                 # install
#   sudo ./install.sh --uninstall     # remove
#   sudo ./install.sh --skip-deps     # install app only, don't touch packages
#
# The script expects the prebuilt `edt-disk-check` binary next to it (as shipped
# in the release tarball); it also falls back to ./dist or ./target/release.

set -euo pipefail

PKG="edt-disk-check"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DEST="/usr/local/bin/${PKG}"
DESKTOP_DEST="/usr/share/applications/${PKG}.desktop"

SKIP_DEPS=0
ACTION="install"
for arg in "$@"; do
    case "$arg" in
        --uninstall) ACTION="uninstall" ;;
        --skip-deps) SKIP_DEPS=1 ;;
        -h|--help)
            sed -n '3,12p' "$0" | sed 's/^# \{0,1\}//'
            exit 0 ;;
        *) echo "Unknown argument: $arg" >&2; exit 2 ;;
    esac
done

# Re-run as root if needed.
if [[ ${EUID:-$(id -u)} -ne 0 ]]; then
    echo ">> Elevating privileges with sudo..."
    exec sudo -E bash "$0" "$@"
fi

# ---------------------------------------------------------------------------

refresh_desktop_db() {
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database -q || true
    fi
}

uninstall() {
    echo ">> Removing ${BIN_DEST} and ${DESKTOP_DEST}"
    rm -f "$BIN_DEST" "$DESKTOP_DEST"
    refresh_desktop_db
    echo ">> Uninstalled. (Dependency packages were left installed.)"
}

find_binary() {
    local candidates=(
        "${SCRIPT_DIR}/${PKG}"
        "${SCRIPT_DIR}/dist/${PKG}"
        "${SCRIPT_DIR}/target/release/${PKG}"
    )
    for c in "${candidates[@]}"; do
        if [[ -x "$c" ]]; then
            echo "$c"
            return 0
        fi
    done
    return 1
}

find_desktop() {
    local candidates=(
        "${SCRIPT_DIR}/${PKG}.desktop"
        "${SCRIPT_DIR}/packaging/${PKG}.desktop"
    )
    for c in "${candidates[@]}"; do
        if [[ -f "$c" ]]; then
            echo "$c"
            return 0
        fi
    done
    return 1
}

install_deps() {
    # Package names are identical across distros except pkexec, which lives in
    # the `polkit` package everywhere but Debian/Ubuntu (`pkexec`).
    local common=(util-linux coreutils e2fsprogs exfatprogs dosfstools ntfs-3g f3 parted udisks2)
    if command -v apt-get >/dev/null 2>&1; then
        echo ">> Installing dependencies with apt..."
        apt-get update
        apt-get install -y "${common[@]}" pkexec
    elif command -v dnf >/dev/null 2>&1; then
        echo ">> Installing dependencies with dnf..."
        dnf install -y "${common[@]}" polkit
    elif command -v pacman >/dev/null 2>&1; then
        echo ">> Installing dependencies with pacman..."
        pacman -Sy --needed --noconfirm "${common[@]}" polkit
    elif command -v zypper >/dev/null 2>&1; then
        echo ">> Installing dependencies with zypper..."
        zypper --non-interactive install "${common[@]}" polkit
    else
        echo "!! No supported package manager found (apt/dnf/pacman/zypper)." >&2
        echo "!! Please install these manually: ${common[*]} pkexec/polkit" >&2
        return 1
    fi
}

install_app() {
    local bin desktop
    if ! bin="$(find_binary)"; then
        echo "!! Prebuilt binary not found next to this script." >&2
        echo "!! Expected ${SCRIPT_DIR}/${PKG} (or ./dist or ./target/release)." >&2
        echo "!! Build it with: cargo build --release" >&2
        exit 1
    fi
    echo ">> Installing binary: $bin -> $BIN_DEST"
    install -Dm0755 "$bin" "$BIN_DEST"

    if desktop="$(find_desktop)"; then
        echo ">> Installing desktop entry -> $DESKTOP_DEST"
        install -Dm0644 "$desktop" "$DESKTOP_DEST"
        refresh_desktop_db
    else
        echo ">> (No desktop file found; skipping launcher.)"
    fi
}

if [[ "$ACTION" == "uninstall" ]]; then
    uninstall
    exit 0
fi

if [[ "$SKIP_DEPS" -eq 0 ]]; then
    install_deps
else
    echo ">> Skipping dependency installation (--skip-deps)."
fi

install_app

echo
echo ">> Installed ${PKG}. Launch it from your application menu or run: ${PKG}"
echo ">> Run it as your normal user; privileged steps will prompt via pkexec."
