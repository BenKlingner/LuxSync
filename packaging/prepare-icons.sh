#!/usr/bin/env bash
# Generate hicolor icon sizes from assets/icon.png for .deb / AppImage installs.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="${ROOT}/assets/icon.png"
OUT="${ROOT}/packaging/icons/hicolor"

if [[ ! -f "${SRC}" ]]; then
  echo "error: missing ${SRC}" >&2
  exit 1
fi

if ! command -v convert >/dev/null 2>&1; then
  echo "error: ImageMagick 'convert' is required to prepare icons" >&2
  exit 1
fi

sizes=(16 32 48 64 128 256 512)
for size in "${sizes[@]}"; do
  dir="${OUT}/${size}x${size}/apps"
  mkdir -p "${dir}"
  convert "${SRC}" -resize "${size}x${size}" "${dir}/luxsync.png"
done

# Keep a full-resolution copy for stores / AppImage tooling.
mkdir -p "${OUT}/1024x1024/apps"
cp "${SRC}" "${OUT}/1024x1024/apps/luxsync.png"

echo "Prepared icons under packaging/icons/hicolor"
