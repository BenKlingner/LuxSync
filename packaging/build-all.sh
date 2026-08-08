#!/usr/bin/env bash
# Build both release artifacts into dist/.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "${ROOT}"

mkdir -p "${ROOT}/dist"
"${ROOT}/packaging/build-deb.sh"
"${ROOT}/packaging/build-appimage.sh"

echo
echo "Release artifacts in dist/:"
ls -lh "${ROOT}/dist"
