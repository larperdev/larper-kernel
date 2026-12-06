#!/usr/bin/env bash
# Build a 512 MiB MBR/FAT32 USB image that works with both UEFI firmware and
# the GRUB EFI binary produced by build.sh.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

IMAGE="${IMAGE:-$ROOT/build/larper-usb.img}"
IMAGE_SIZE_MB="${IMAGE_SIZE_MB:-512}"
IMAGE_REL="${IMAGE#"$ROOT/"}"
TOOLS_IMAGE="${TOOLS_IMAGE:-${QEMU_IMAGE:-lnt-qemu:latest}}"
NNUE_FILE="${NNUE_FILE:-$ROOT/build/nnue.nnue}"
NNUE_REL="${NNUE_FILE#"$ROOT/"}"
NNUE_NAME="nn-cffaa7088d7d.nnue"
case "${GRUB_CFG:-}" in
    *nnue*) INCLUDE_NNUE="${INCLUDE_NNUE:-1}" ;;
    *) INCLUDE_NNUE="${INCLUDE_NNUE:-0}" ;;
esac

"$ROOT/scripts/build.sh"

rm -f "$IMAGE"
truncate -s "${IMAGE_SIZE_MB}M" "$IMAGE"

parted -s "$IMAGE" mklabel msdos
parted -s "$IMAGE" mkpart primary fat32 1MiB 100%
parted -s "$IMAGE" set 1 boot on

populate_host() {
    mkfs.fat -F 32 --offset=2048 -n LARPER "$IMAGE" >/dev/null
    mmd -i "$IMAGE@@1M" ::/EFI ::/EFI/BOOT ::/boot
    mcopy -i "$IMAGE@@1M" build/BOOTX64.EFI ::/EFI/BOOT/BOOTX64.EFI
    mcopy -i "$IMAGE@@1M" build/kernel.elf ::/boot/kernel.elf
    if [ "$INCLUDE_NNUE" = 1 ] && [ -f "$NNUE_FILE" ]; then
        mcopy -i "$IMAGE@@1M" "$NNUE_FILE" "::/boot/$NNUE_NAME"
    fi
}

populate_docker() {
    docker run --rm -v "$ROOT:/work" -w /work --user "$(id -u):$(id -g)" \
        --entrypoint sh "$TOOLS_IMAGE" -c \
        "mkfs.fat -F 32 --offset=2048 -n LARPER '$IMAGE_REL' >/dev/null && \
         mmd -i '$IMAGE_REL@@1M' ::/EFI ::/EFI/BOOT ::/boot && \
         mcopy -i '$IMAGE_REL@@1M' build/BOOTX64.EFI ::/EFI/BOOT/BOOTX64.EFI && \
         mcopy -i '$IMAGE_REL@@1M' build/kernel.elf ::/boot/kernel.elf && \
         if [ '$INCLUDE_NNUE' = 1 ] && [ -f '$NNUE_REL' ]; then mcopy -i '$IMAGE_REL@@1M' '$NNUE_REL' ::/boot/$NNUE_NAME; fi"
}

if command -v mkfs.fat >/dev/null 2>&1 && command -v mmd >/dev/null 2>&1 && command -v mcopy >/dev/null 2>&1; then
    populate_host
elif command -v docker >/dev/null 2>&1; then
    populate_docker
else
    echo "error: install mtools + dosfstools, or Docker" >&2
    exit 1
fi

echo "USB image: $IMAGE"
if [ "$INCLUDE_NNUE" = 1 ] && [ -f "$NNUE_FILE" ]; then
    echo "NNUE net:  included as /boot/$NNUE_NAME"
elif [ "$INCLUDE_NNUE" = 1 ]; then
    echo "NNUE net:  not present ($NNUE_FILE); chess will use the built-in fallback"
else
    echo "NNUE net:  not included (use make usb-image-nnue)"
fi
parted -s "$IMAGE" unit s print
