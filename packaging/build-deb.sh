#!/usr/bin/env bash
# Build a .deb into dist/ using cargo-deb.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "${ROOT}"

TARGET_DIR="${CARGO_TARGET_DIR:-${ROOT}/target}"

"${ROOT}/packaging/prepare-icons.sh"

if ! command -v cargo-deb >/dev/null 2>&1; then
  echo "error: cargo-deb not found. Install with: cargo install cargo-deb" >&2
  exit 1
fi

cargo deb

mkdir -p "${ROOT}/dist"
shopt -s nullglob
debs=( "${TARGET_DIR}"/debian/*.deb )
if (( ${#debs[@]} == 0 )); then
  echo "error: no .deb produced under ${TARGET_DIR}/debian/" >&2
  exit 1
fi

cp -f "${debs[@]}" "${ROOT}/dist/"
echo "Debian package(s) copied to dist/:"
ls -1 "${ROOT}/dist"/*.deb
