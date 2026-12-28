#!/usr/bin/env bash
# Build a hybrid BIOS/UEFI bootable ISO with Limine.
set -euo pipefail

ISO_DIR="${1:-iso}"
ISO_NAME="${2:-MiniDesignOS.iso}"
LIMINE_BIN="${3:-.limine/limine-binary}"
KERNEL_ELF="${4:-target/x86_64-unknown-none/release/kernel}"
EXTRA_CMDLINE="${EXTRA_CMDLINE:-}"

command -v xorriso >/dev/null || { echo "error: xorriso is required" >&2; exit 1; }
[ -f "${KERNEL_ELF}" ] || { echo "error: kernel ELF not found: ${KERNEL_ELF}" >&2; exit 1; }
[ -f "${LIMINE_BIN}/limine-uefi-cd.bin" ] || { echo "error: Limine binaries not found" >&2; exit 1; }

rm -rf "${ISO_DIR}"
mkdir -p "${ISO_DIR}/EFI/BOOT" "${ISO_DIR}/boot"

cp "${KERNEL_ELF}"                       "${ISO_DIR}/boot/kernel.elf"
cp "${LIMINE_BIN}/limine-bios-cd.bin"    "${ISO_DIR}/boot/limine-bios-cd.bin"
cp "${LIMINE_BIN}/limine-uefi-cd.bin"    "${ISO_DIR}/boot/limine-uefi-cd.bin"
cp "${LIMINE_BIN}/limine-bios.sys"       "${ISO_DIR}/boot/limine-bios.sys"
cp "${LIMINE_BIN}/BOOTX64.EFI"           "${ISO_DIR}/EFI/BOOT/BOOTX64.EFI"
cp limine.conf                           "${ISO_DIR}/limine.conf"

if [ -n "${EXTRA_CMDLINE}" ]; then
    # Append extra boot arguments to every entry (used by CI / selftest).
    python3 - "${ISO_DIR}/limine.conf" "${EXTRA_CMDLINE}" <<'PY'
import sys
path, extra = sys.argv[1], sys.argv[2]
with open(path, "r", encoding="utf-8") as f:
    lines = f.readlines()
with open(path, "w", encoding="utf-8") as f:
    for line in lines:
        if line.strip().startswith("cmdline:"):
            line = line.rstrip("\n") + " " + extra + "\n"
        f.write(line)
PY
fi

xorriso -as mkisofs -R -r -J \
    -b boot/limine-bios-cd.bin \
    -no-emul-boot -boot-load-size 4 -boot-info-table \
    -hfsplus -apm-block-size 2048 \
    --efi-boot boot/limine-uefi-cd.bin \
    -efi-boot-part --efi-boot-image --protective-msdos-label \
    "${ISO_DIR}" -o "${ISO_NAME}" >/dev/null 2>&1

"${LIMINE_BIN}/limine" bios-install "${ISO_NAME}" --quiet
echo "Created ${ISO_NAME}"
