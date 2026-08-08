#!/usr/bin/env bash
# Build a LuxSync AppImage into dist/ using linuxdeploy.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "${ROOT}"

ARCH="$(uname -m)"
case "${ARCH}" in
  x86_64|amd64) APPIMAGE_ARCH="x86_64" ;;
  aarch64|arm64) APPIMAGE_ARCH="aarch64" ;;
  *)
    echo "error: unsupported architecture: ${ARCH}" >&2
    exit 1
    ;;
esac

VERSION="$(sed -n 's/^version *= *"\([^"]*\)"/\1/p' Cargo.toml | head -n1)"
TARGET_DIR="${CARGO_TARGET_DIR:-${ROOT}/target}"
APPDIR="${ROOT}/packaging/AppDir"
DIST="${ROOT}/dist"
TOOLS="${ROOT}/packaging/.cache"
OUT_NAME="LuxSync-${VERSION}-${APPIMAGE_ARCH}.AppImage"

"${ROOT}/packaging/prepare-icons.sh"
cargo build --release

rm -rf "${APPDIR}"
mkdir -p \
  "${APPDIR}/usr/bin" \
  "${APPDIR}/usr/share/applications" \
  "${APPDIR}/usr/share/icons/hicolor" \
  "${DIST}" \
  "${TOOLS}"

install -m 755 "${TARGET_DIR}/release/luxsync" "${APPDIR}/usr/bin/luxsync"
install -m 644 "${ROOT}/packaging/luxsync.desktop" "${APPDIR}/usr/share/applications/luxsync.desktop"
cp -a "${ROOT}/packaging/icons/hicolor/." "${APPDIR}/usr/share/icons/hicolor/"

# AppImage tooling also looks for a top-level icon matching Icon=.
cp "${ROOT}/packaging/icons/hicolor/256x256/apps/luxsync.png" "${APPDIR}/luxsync.png"

download() {
  local url="$1"
  local dest="$2"
  if [[ -f "${dest}" ]]; then
    return 0
  fi
  echo "Downloading $(basename "${dest}")..."
  curl -fsSL -o "${dest}" "${url}"
  chmod +x "${dest}"
}

LINUXDEPLOY="${TOOLS}/linuxdeploy-${APPIMAGE_ARCH}.AppImage"
download \
  "https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-${APPIMAGE_ARCH}.AppImage" \
  "${LINUXDEPLOY}"

# CI / containers often lack FUSE; extract-and-run avoids that requirement.
export APPIMAGE_EXTRACT_AND_RUN=1

# Bundle library deps discovered from the binary. Host package managers stay on the host.
"${LINUXDEPLOY}" \
  --appdir "${APPDIR}" \
  --executable "${APPDIR}/usr/bin/luxsync" \
  --desktop-file "${APPDIR}/usr/share/applications/luxsync.desktop" \
  --icon-file "${APPDIR}/luxsync.png" \
  --output appimage

# linuxdeploy names output from the desktop Name= field in the current directory.
shopt -s nullglob
candidates=( "${ROOT}"/LuxSync*.AppImage "${ROOT}"/luxsync*.AppImage )
found=""
for candidate in "${candidates[@]}"; do
  # Skip the cached linuxdeploy tool itself.
  if [[ "$(basename "${candidate}")" == linuxdeploy* ]]; then
    continue
  fi
  found="${candidate}"
  break
done

if [[ -z "${found}" || ! -f "${found}" ]]; then
  echo "error: linuxdeploy did not produce an AppImage in ${ROOT}" >&2
  exit 1
fi

mv -f "${found}" "${DIST}/${OUT_NAME}"
chmod +x "${DIST}/${OUT_NAME}"
echo "AppImage written to dist/${OUT_NAME}"
