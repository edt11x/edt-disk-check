#!/usr/bin/env bash
#
# Prepare dependencies and build release artifacts for edt-disk-check.
#
# Usage:
#   ./build.sh
#   ./build.sh -h|--help
#   ./build.sh -V|--version
#
# Debian/Ubuntu (ID debian|ubuntu, or ID_LIKE containing debian|ubuntu):
#   install missing build, runtime, and packaging packages with apt-get.
# Fedora (ID fedora, or ID_LIKE containing fedora, when dnf is available):
#   install the matching packages with dnf.
# Other distributions: print the required dependencies and continue only when
# the required tools are already present.
#
# Rust >= 1.92 is required (Slint 1.17 MSRV). When rustc is missing or older,
# stable is installed with rustup.
#
# The release build and packaging prep are packaging/make-dist.sh, which writes
# dist/ (release binary, .deb when dpkg-deb is present, portable tarball, and
# a git bundle).

set -euo pipefail

PKG="edt-disk-check"
# Slint 1.17.0 Minimum Supported Rust Version (edition 2024 crates).
MIN_RUST="1.92.0"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

VERSION="$(grep -m1 '^version' "${REPO_ROOT}/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')"
if [[ -z "${VERSION}" ]]; then
    echo "error: could not read the package version from ${REPO_ROOT}/Cargo.toml" >&2
    exit 1
fi

# Each entry is one requirement. The first token is the preferred package name;
# later tokens are accepted alternatives (Debian 12 vs Ubuntu package splits).
DEB_BUILD_SPECS=(
    "build-essential"
    "pkg-config"
    "curl"
    "ca-certificates"
    "libfontconfig1-dev libfontconfig-dev"
    "libxkbcommon-dev"
    "libxkbcommon-x11-dev"
    "libwayland-dev"
    "libegl1-mesa-dev libegl-dev"
    "libgl1-mesa-dev libgl-dev"
    "libx11-dev"
    "libxcb1-dev"
    "libxcb-render0-dev"
    "libxcb-shape0-dev"
    "libxcb-xfixes0-dev"
)
DEB_RUNTIME_SPECS=(
    "pkexec policykit-1"
    "util-linux"
    "coreutils"
    "e2fsprogs"
    "exfatprogs"
    "dosfstools"
    "ntfs-3g"
    "f3"
    "parted"
    "udisks2"
    "udev"
    "fonts-dejavu-core fonts-dejavu"
)
DEB_PACKAGING_SPECS=(
    "dpkg-dev"
    "git"
    "tar"
    "gzip"
)

FEDORA_BUILD_SPECS=(
    "gcc"
    "gcc-c++"
    "make"
    "pkgconf-pkg-config"
    "curl"
    "ca-certificates"
    "fontconfig-devel"
    "libxkbcommon-devel"
    "libxkbcommon-x11-devel"
    "wayland-devel"
    "mesa-libGL-devel"
    "mesa-libEGL-devel"
    "libX11-devel"
    "libxcb-devel"
)
FEDORA_RUNTIME_SPECS=(
    "polkit"
    "util-linux"
    "coreutils"
    "e2fsprogs"
    "exfatprogs"
    "dosfstools"
    "ntfs-3g"
    "f3"
    "parted"
    "udisks2"
    "systemd-udev"
    "dejavu-sans-fonts"
)
FEDORA_PACKAGING_SPECS=(
    "git"
    "tar"
    "gzip"
)

# Commands the packaged application invokes (see src/tools.rs). journalctl is
# optional when dmesg is present.
RUNTIME_CMDS=(
    pkexec lsblk findmnt umount udisksctl wipefs parted badblocks
    f3probe f3write f3read mkfs.exfat mkfs.vfat mkfs.ntfs
    fsck.exfat fsck.vfat ntfsfix sync udevadm partprobe date
)
BUILD_CMDS=(gcc g++ make pkg-config git tar gzip)

# pkg-config modules the default Slint 1.17 winit + femtovg + software
# renderers probe or dlopen (fontconfig, Wayland, EGL/GL, X11/xcb).
PC_MODULES=(
    fontconfig
    wayland-client
    wayland-cursor
    wayland-egl
    egl
    gl
    x11
    xkbcommon
    xkbcommon-x11
    xcb
    xcb-shape
    xcb-xfixes
    xcb-render
)

note() { printf '>> %s\n' "$*"; }
warn() { printf '!! %s\n' "$*" >&2; }
die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

usage() {
    cat <<EOF
${PKG} ${VERSION} — install dependencies and build release artifacts.

Usage:
  ./build.sh
  ./build.sh -h|--help
  ./build.sh -V|--version

The script resolves the repository root from its own path, detects the distro
from /etc/os-release (ID and ID_LIKE), and installs only packages that are
not already installed. Package installation uses sudo when the user is not
root. If sudo is missing, it exits with the package list.

  Debian / Ubuntu (ID debian or ubuntu, or ID_LIKE containing debian/ubuntu)
    Checks with dpkg-query and installs with:
      apt-get update && apt-get install -y
    Existing conffiles are kept (noninteractive; no dpkg prompt).
    Build: compiler toolchain, pkg-config, curl, and the Slint/winit/EGL/GL
    headers (fontconfig, xkbcommon, wayland, x11, xcb).
    Runtime: pkexec, util-linux, e2fsprogs, exfatprogs, dosfstools, ntfs-3g,
    f3, parted, udisks2, udev, fonts.
    Packaging: dpkg-dev (dpkg-deb), git, tar, gzip.
    pkexec's package is pkexec on Ubuntu and policykit-1 on Debian 12; either
    installed name satisfies the check.

  Fedora (ID fedora, or ID_LIKE containing fedora, and dnf is installed)
    Checks with rpm -q and installs with: dnf install -y
    The same roles, using Fedora -devel / polkit / systemd-udev names.
    The .deb step is skipped unless dpkg-deb is already on PATH (the portable
    tarball and git bundle are still produced).

  Other distributions
    Prints this dependency list and continues only when the build tools,
    runtime tools, and pkg-config modules below are already present.

Rust >= ${MIN_RUST} is required (Slint 1.17). A missing or older rustc is
replaced by rustup's stable toolchain (rustfmt and clippy included).

The script then runs packaging/make-dist.sh, which builds the release binary
and writes dist/:
  ${PKG}_<ver>_<arch>.deb
  ${PKG}-<ver>-linux-<arch>.tar.gz
  ${PKG}-<ver>.bundle

Debian/Ubuntu packages (preferred name, then alternatives):
EOF
    printf '  %s\n' "${DEB_BUILD_SPECS[@]}" "${DEB_RUNTIME_SPECS[@]}" "${DEB_PACKAGING_SPECS[@]}"
    cat <<EOF

Fedora packages (preferred name, then alternatives):
EOF
    printf '  %s\n' "${FEDORA_BUILD_SPECS[@]}" "${FEDORA_RUNTIME_SPECS[@]}" "${FEDORA_PACKAGING_SPECS[@]}"
    cat <<EOF

Build commands: ${BUILD_CMDS[*]}
Runtime commands: ${RUNTIME_CMDS[*]} (plus journalctl or dmesg)
pkg-config modules: ${PC_MODULES[*]}
EOF
}

version_ge() {
    # True when $1 >= $2 (GNU sort -V).
    printf '%s\n%s\n' "$2" "$1" | sort -V -C
}

# Classify a distro. Arguments: ID, ID_LIKE, has_dnf (1 or 0).
detect_family() {
    local id="${1:-}"
    local id_like="${2:-}"
    local has_dnf="${3:-0}"
    if [[ "$id" == "debian" || "$id" == "ubuntu" \
        || "$id_like" == *debian* || "$id_like" == *ubuntu* ]]; then
        printf '%s\n' debian
        return 0
    fi
    if [[ ( "$id" == "fedora" || "$id_like" == *fedora* ) && "$has_dnf" == "1" ]]; then
        printf '%s\n' fedora
        return 0
    fi
    printf '%s\n' unknown
}

parse_args() {
    local arg
    for arg in "$@"; do
        case "$arg" in
            -h|--help)
                usage
                exit 0
                ;;
            -V|--version)
                printf '%s %s\n' "$PKG" "$VERSION"
                exit 0
                ;;
            *)
                printf 'Unknown argument: %s\n' "$arg" >&2
                printf 'Try "./build.sh --help" for usage.\n' >&2
                exit 2
                ;;
        esac
    done
}

have_privilege() {
    [[ "$(id -u)" -eq 0 ]] || command -v sudo >/dev/null 2>&1
}

deb_installed() {
    local status
    status="$(dpkg-query -W -f '${Status}' "$1" 2>/dev/null || true)"
    [[ "$status" == "install ok installed" ]]
}

deb_known() {
    # Do not pipe into grep -q: apt-cache keeps writing after the first match,
    # grep closes the pipe, and pipefail turns the resulting SIGPIPE into failure.
    apt-cache show "$1" >/dev/null 2>&1
}

rpm_installed() {
    rpm -q "$1" >/dev/null 2>&1
}

command_present() {
    local dir
    if command -v "$1" >/dev/null 2>&1; then
        return 0
    fi
    for dir in /usr/local/sbin /usr/sbin /sbin; do
        if [[ -x "${dir}/$1" ]]; then
            return 0
        fi
    done
    return 1
}

choose_spec() {
    # Kind is deb or rpm. Spec is a space-separated alternative list.
    # On success, either an alternative is already installed or MISSING gains
    # the preferred installable name.
    local kind="$1"
    local spec="$2"
    local -a alts=()
    local name
    read -r -a alts <<< "$spec"
    for name in "${alts[@]}"; do
        if [[ "$kind" == deb ]]; then
            if deb_installed "$name"; then
                return 0
            fi
        elif rpm_installed "$name"; then
            return 0
        fi
    done
    if [[ "$kind" == deb ]]; then
        for name in "${alts[@]}"; do
            if deb_known "$name"; then
                MISSING+=("$name")
                return 0
            fi
        done
        return 1
    fi
    MISSING+=("${alts[0]}")
}

gather_missing() {
    local kind="$1"
    shift
    local spec
    MISSING=()
    local failed=0
    for spec in "$@"; do
        if ! choose_spec "$kind" "$spec"; then
            warn "No installable package for: ${spec}"
            failed=1
        fi
    done
    return "$failed"
}

apt_update() {
    if [[ "$(id -u)" -eq 0 ]]; then
        apt-get update
    else
        sudo apt-get update
    fi
}

apt_install() {
    # noninteractive: keep locally modified conffiles instead of prompting.
    local -a opts=(
        -y
        -o Dpkg::Options::=--force-confdef
        -o Dpkg::Options::=--force-confold
    )
    if [[ "$(id -u)" -eq 0 ]]; then
        DEBIAN_FRONTEND=noninteractive NEEDRESTART_MODE=a apt-get install "${opts[@]}" "$@"
    else
        sudo DEBIAN_FRONTEND=noninteractive NEEDRESTART_MODE=a apt-get install "${opts[@]}" "$@"
    fi
}

dnf_install() {
    if [[ "$(id -u)" -eq 0 ]]; then
        dnf install -y "$@"
    else
        sudo dnf install -y "$@"
    fi
}

require_privilege() {
    if have_privilege; then
        return 0
    fi
    warn "sudo is not available and the current user is not root."
    warn "Install these packages manually, then re-run ./build.sh:"
    printf '  %s\n' "$@" >&2
    exit 1
}

install_deb() {
    local updated=0
    if ! gather_missing deb "$@"; then
        note "Refreshing the apt package index to resolve package names..."
        require_privilege "${DEB_BUILD_SPECS[@]}" "${DEB_RUNTIME_SPECS[@]}" "${DEB_PACKAGING_SPECS[@]}"
        apt_update
        updated=1
        gather_missing deb "$@" || die "could not resolve required Debian/Ubuntu package names"
    fi
    if [[ ${#MISSING[@]} -eq 0 ]]; then
        note "Debian/Ubuntu build, runtime, and packaging packages are already installed."
        return 0
    fi
    note "Missing Debian/Ubuntu packages: ${MISSING[*]}"
    require_privilege "${MISSING[@]}"
    if [[ "$updated" -eq 0 ]]; then
        apt_update
    fi
    apt_install "${MISSING[@]}"
}

install_fedora() {
    gather_missing rpm "$@"
    if [[ ${#MISSING[@]} -eq 0 ]]; then
        note "Fedora build, runtime, and packaging packages are already installed."
        return 0
    fi
    note "Missing Fedora packages: ${MISSING[*]}"
    require_privilege "${MISSING[@]}"
    dnf_install "${MISSING[@]}"
}

print_unknown_notice() {
    warn "Unrecognized Linux distribution (ID='${ID:-}', ID_LIKE='${ID_LIKE:-}')."
    warn "Automatic installation supports Debian/Ubuntu (apt) and Fedora (dnf)."
    warn "Install the equivalent of the packages below. The build continues only when the required tools are already present."
    printf '\nDebian/Ubuntu packages (preferred name, then alternatives):\n' >&2
    printf '  %s\n' "${DEB_BUILD_SPECS[@]}" "${DEB_RUNTIME_SPECS[@]}" "${DEB_PACKAGING_SPECS[@]}" >&2
    printf '\nFedora packages (preferred name, then alternatives):\n' >&2
    printf '  %s\n' "${FEDORA_BUILD_SPECS[@]}" "${FEDORA_RUNTIME_SPECS[@]}" "${FEDORA_PACKAGING_SPECS[@]}" >&2
    printf '\nRequired build commands: %s\n' "${BUILD_CMDS[*]}" >&2
    printf 'Required runtime commands: %s\n' "${RUNTIME_CMDS[*]}" >&2
    printf 'Also required: journalctl or dmesg\n' >&2
    printf 'Required pkg-config modules: %s\n' "${PC_MODULES[*]}" >&2
    printf 'Required Rust: rustc and cargo >= %s\n\n' "$MIN_RUST" >&2
}

missing_commands() {
    local cmd
    local -a absent=()
    for cmd in "$@"; do
        if ! command_present "$cmd"; then
            absent+=("$cmd")
        fi
    done
    if [[ ${#absent[@]} -gt 0 ]]; then
        printf '%s\n' "${absent[*]}"
        return 1
    fi
    return 0
}

ensure_unknown_tools() {
    local missing_list=""
    local runtime=""
    if ! missing_list="$(missing_commands "${BUILD_CMDS[@]}")"; then
        die "missing build tools: ${missing_list}. Install them and re-run ./build.sh."
    fi
    if ! runtime="$(missing_commands "${RUNTIME_CMDS[@]}")"; then
        die "missing runtime tools: ${runtime}. Install them and re-run ./build.sh."
    fi
    if ! command_present journalctl && ! command_present dmesg; then
        die "missing kernel-log tool: install journalctl (systemd) or dmesg (util-linux)."
    fi
    note "Required build and runtime tools are already present; continuing."
}

rust_ok() {
    local ver
    command_present rustc || return 1
    command_present cargo || return 1
    ver="$(rustc --version | awk '{print $2}')"
    version_ge "$ver" "$MIN_RUST"
}

ensure_rust() {
    local cargo_home="${CARGO_HOME:-${HOME}/.cargo}"
    export PATH="${cargo_home}/bin:${PATH}"
    if rust_ok; then
        note "Rust $(rustc --version | awk '{print $2}') meets the ${MIN_RUST} minimum (Slint 1.17)."
        return 0
    fi
    note "Rust >= ${MIN_RUST} is required (Slint 1.17 MSRV). Current: $(rustc --version 2>/dev/null || echo 'not installed')."
    if ! command_present rustup; then
        if ! command_present curl; then
            die "curl is required to install rustup, and rustc >= ${MIN_RUST} is not available."
        fi
        note "Installing rustup (stable toolchain)..."
        curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs \
            | sh -s -- -y --default-toolchain stable
        if [[ -f "${cargo_home}/env" ]]; then
            # shellcheck disable=SC1091
            source "${cargo_home}/env"
        fi
        export PATH="${cargo_home}/bin:${PATH}"
    fi
    if ! command_present rustup; then
        die "rustup is not on PATH after installation."
    fi
    note "Installing the stable Rust toolchain (includes rustfmt and clippy)..."
    rustup toolchain install stable
    rustup component add rustfmt clippy
    rustup default stable
    hash -r
    export PATH="${cargo_home}/bin:${PATH}"
    if ! rust_ok; then
        die "rustc $(rustc --version 2>/dev/null || echo missing) is still older than ${MIN_RUST}."
    fi
    note "Using $(rustc --version)"
}

verify_libraries() {
    local mod
    local -a absent=()
    if ! command_present pkg-config; then
        die "pkg-config is required to build the Slint UI."
    fi
    for mod in "${PC_MODULES[@]}"; do
        if ! pkg-config --exists "$mod"; then
            absent+=("$mod")
        fi
    done
    if [[ ${#absent[@]} -gt 0 ]]; then
        die "missing pkg-config modules: ${absent[*]}. Install the matching -dev/-devel packages and re-run ./build.sh."
    fi
    note "pkg-config modules for the Slint UI are present."
}

verify_runtime_tools() {
    local runtime=""
    if ! runtime="$(missing_commands "${RUNTIME_CMDS[@]}")"; then
        die "missing runtime tools: ${runtime}"
    fi
    if ! command_present journalctl && ! command_present dmesg; then
        die "missing kernel-log tool: install journalctl (systemd) or dmesg (util-linux)."
    fi
    note "Runtime tools used by ${PKG} are present."
}

install_dependencies() {
    local id="" id_like="" has_dnf=0 family
    if [[ -r /etc/os-release ]]; then
        # shellcheck disable=SC1091
        source /etc/os-release
        id="${ID:-}"
        id_like="${ID_LIKE:-}"
    else
        warn "/etc/os-release is not readable; treating the distro as unrecognized."
    fi
    if command_present dnf; then
        has_dnf=1
    fi
    family="$(detect_family "$id" "$id_like" "$has_dnf")"
    # Exposed for the unknown-distro notice.
    ID="$id"
    ID_LIKE="$id_like"
    case "$family" in
        debian)
            note "Detected Debian/Ubuntu-like distribution (ID=${id}, ID_LIKE=${id_like})."
            install_deb \
                "${DEB_BUILD_SPECS[@]}" \
                "${DEB_RUNTIME_SPECS[@]}" \
                "${DEB_PACKAGING_SPECS[@]}"
            ;;
        fedora)
            note "Detected Fedora-like distribution (ID=${id}, ID_LIKE=${id_like})."
            install_fedora \
                "${FEDORA_BUILD_SPECS[@]}" \
                "${FEDORA_RUNTIME_SPECS[@]}" \
                "${FEDORA_PACKAGING_SPECS[@]}"
            ;;
        *)
            print_unknown_notice
            ensure_unknown_tools
            ;;
    esac
}

main() {
    parse_args "$@"
    cd "$REPO_ROOT"
    install_dependencies
    ensure_rust
    verify_libraries
    verify_runtime_tools
    if ! command_present dpkg-deb; then
        note "dpkg-deb is not installed; packaging/make-dist.sh will skip the .deb and still write the tarball and git bundle."
    fi
    note "Building the release binary and packaging artifacts (packaging/make-dist.sh)..."
    packaging/make-dist.sh
    note "build.sh finished. Release artifacts are in ${REPO_ROOT}/dist."
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    main "$@"
fi
