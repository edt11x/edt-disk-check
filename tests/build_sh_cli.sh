#!/usr/bin/env bash
# CLI, version, and distro-detection checks for ../build.sh.
# Does not install packages or compile.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

# shellcheck disable=SC1091
source "${ROOT}/build.sh"

expected="$(grep -m1 '^version' "${ROOT}/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')"
[[ "$VERSION" == "$expected" ]]
[[ -n "$VERSION" ]]

[[ "$(detect_family debian '' 0)" == debian ]]
[[ "$(detect_family ubuntu debian 0)" == debian ]]
[[ "$(detect_family linuxmint 'ubuntu debian' 1)" == debian ]]
[[ "$(detect_family pop 'ubuntu debian' 0)" == debian ]]
[[ "$(detect_family fedora '' 1)" == fedora ]]
[[ "$(detect_family rhel fedora 1)" == fedora ]]
[[ "$(detect_family nobara fedora 1)" == fedora ]]
[[ "$(detect_family rhel fedora 0)" == unknown ]]
[[ "$(detect_family fedora '' 0)" == unknown ]]
[[ "$(detect_family arch '' 0)" == unknown ]]
[[ "$(detect_family arch '' 1)" == unknown ]]

version_ge "1.92.0" "1.92.0"
version_ge "1.93.1" "1.92.0"
version_ge "1.92.0" "1.83.0"
if version_ge "1.83.0" "1.92.0"; then
    echo "expected 1.83.0 < 1.92.0" >&2
    exit 1
fi
if version_ge "1.91.9" "1.92.0"; then
    echo "expected 1.91.9 < 1.92.0" >&2
    exit 1
fi

help_out="$(bash "${ROOT}/build.sh" --help)"
[[ "$help_out" == *"Usage:"* ]]
[[ "$help_out" == *"edt-disk-check ${expected}"* ]]
[[ "$help_out" == *"apt-get"* ]]
[[ "$help_out" == *"dnf install"* ]]
[[ "$help_out" == *"1.92.0"* ]]
[[ "$help_out" == *"make-dist.sh"* ]]
[[ "$help_out" == *"pkexec"* ]]
bash "${ROOT}/build.sh" -h >/dev/null

ver_out="$(bash "${ROOT}/build.sh" --version)"
[[ "$ver_out" == "edt-disk-check ${expected}" ]]
ver_short="$(bash "${ROOT}/build.sh" -V)"
[[ "$ver_short" == "edt-disk-check ${expected}" ]]

# Repo root follows the script path, not the caller's cwd.
( cd /tmp && [[ "$(bash "${ROOT}/build.sh" --version)" == "edt-disk-check ${expected}" ]] )

set +e
bash "${ROOT}/build.sh" --no-such-flag >/dev/null 2>&1
rc=$?
set -e
[[ "$rc" -eq 2 ]]

echo "build.sh CLI checks passed (${expected})"
