#!/usr/bin/env bash
# Download a pinned, prebuilt Limine release (UEFI + BIOS + host `limine` tool).
set -euo pipefail

VERSION="${1:-12.12.0}"
DEST="${2:-.limine}"
ARCHIVE="limine-binary.tar.xz"
URL="https://github.com/Limine-Bootloader/Limine/releases/download/v${VERSION}/${ARCHIVE}"

if [ -x "${DEST}/limine-binary/limine" ] && [ -f "${DEST}/limine-binary/limine-uefi-cd.bin" ]; then
    echo "Limine v${VERSION} already present in ${DEST}"
    exit 0
fi

mkdir -p "${DEST}"
TMP="$(mktemp -d)"
trap 'rm -rf "${TMP}"' EXIT

echo "Downloading Limine v${VERSION}..."
curl -fsSL --retry 3 -o "${TMP}/${ARCHIVE}" "${URL}"
tar -xJf "${TMP}/${ARCHIVE}" -C "${DEST}"
(cd "${DEST}/limine-binary" && make limine)
echo "Limine v${VERSION} ready."
