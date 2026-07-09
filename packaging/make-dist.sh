#!/usr/bin/env bash
#
# Build all distributables for edt-disk-check into ./dist:
#   * <pkg>_<ver>_<arch>.deb                      (Debian/Ubuntu, apt resolves deps)
#   * <pkg>-<ver>-linux-<arch>.tar.gz             (portable bundle: binary + install.sh)
#   * <pkg>-<ver>.bundle                          (git bundle of this repository)
#
# Run this on a build host with the Rust toolchain (and dpkg-deb for the .deb).
# The git bundle requires a git checkout (not a plain source tarball).
#
# Usage: packaging/make-dist.sh
#
# Clone from the git bundle later with:
#   git clone edt-disk-check-<ver>.bundle edt-disk-check-linux

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

PKG="edt-disk-check"
VERSION="$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/')"
ARCH_UNAME="$(uname -m)"
TARGET_DIR="${CARGO_TARGET_DIR:-target}"
BIN="${TARGET_DIR}/release/${PKG}"
OUT_DIR="dist"

echo ">> Building release binary..."
cargo build --release

if [[ ! -x "$BIN" ]]; then
    echo "error: expected release binary at '$BIN' but it is missing." >&2
    exit 1
fi

mkdir -p "$OUT_DIR"
cp -f "$BIN" "${OUT_DIR}/${PKG}"

# --- Portable tarball bundle (works on any distro via install.sh) ---
echo ">> Creating portable tarball..."
BUNDLE="${PKG}-${VERSION}-linux-${ARCH_UNAME}"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "${STAGE}/${BUNDLE}"
install -m0755 "$BIN" "${STAGE}/${BUNDLE}/${PKG}"
install -m0755 "install.sh" "${STAGE}/${BUNDLE}/install.sh"
install -m0644 "packaging/${PKG}.desktop" "${STAGE}/${BUNDLE}/${PKG}.desktop"
install -m0644 "README.md" "${STAGE}/${BUNDLE}/README.md"
tar -C "$STAGE" -czf "${OUT_DIR}/${BUNDLE}.tar.gz" "$BUNDLE"
echo ">> Wrote ${OUT_DIR}/${BUNDLE}.tar.gz"

# --- Debian package (if tooling present) ---
if command -v dpkg-deb >/dev/null 2>&1; then
    echo ">> Building .deb..."
    packaging/build-deb.sh "$BIN"
else
    echo ">> dpkg-deb not found; skipping .deb (tarball still produced)."
fi

# --- Git bundle (full repo history for offline clone / archival) ---
GIT_BUNDLE="${OUT_DIR}/${PKG}-${VERSION}.bundle"
if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    echo ">> Creating git bundle..."
    # --all: every local branch + tags, so a clone can check out the same tips.
    git bundle create "${GIT_BUNDLE}" --all
    git bundle verify "${GIT_BUNDLE}"
    echo ">> Wrote ${GIT_BUNDLE}"
else
    echo ">> Not a git work tree; skipping git bundle."
fi

echo
echo ">> Done. Artifacts in ${OUT_DIR}/:"
ls -1 "${OUT_DIR}"
