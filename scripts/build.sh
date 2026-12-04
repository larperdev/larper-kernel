#!/usr/bin/env bash
# Build the kernel and a bootable UEFI disk image.
#
# Requirements:
#   - Rust (stable) with the x86_64-unknown-none target
#   - grub-mkstandalone (GRUB x86_64-efi modules)
#   - mtools + dosfstools (or Docker with mtools/mkfs.fat)
#
# The resulting image can be booted with OVMF:
#   qemu-system-x86_64 -bios /usr/share/OVMF/OVMF.fd \
#       -drive format=raw,file=build/esp.img -serial stdio
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

BUILD="$ROOT/build"
KERNEL="$BUILD/kernel.elf"
EFI="$BUILD/BOOTX64.EFI"
IMAGE="${IMAGE:-$BUILD/esp.img}"
IMAGE_REL="${IMAGE#"$ROOT/"}"
GRUB_CFG="${GRUB_CFG:-$ROOT/boot/grub.cfg}"
IMAGE_SIZE_MB="${IMAGE_SIZE_MB:-64}"
TOOLS_IMAGE="${TOOLS_IMAGE:-${QEMU_IMAGE:-lnt-qemu:latest}}"

mkdir -p "$BUILD"

echo "[1/4] Building kernel"
cargo build --release
cp "$ROOT/target/x86_64-unknown-none/release/larper-kernel" "$KERNEL"

if command -v grub-file >/dev/null 2>&1; then
    grub-file --is-x86-multiboot2 "$KERNEL" || {
        echo "error: kernel is missing a valid Multiboot2 header" >&2
        exit 1
    }
fi

echo "[2/4] Building GRUB EFI bootloader"
grub-mkstandalone \
    -O x86_64-efi \
    -o "$EFI" \
    --modules="multiboot2 normal fat part_gpt part_msdos search search_fs_file all_video efi_gop video_fb" \
    "boot/grub/grub.cfg=$GRUB_CFG"

echo "[3/4] Creating FAT32 EFI system image"
rm -f "$IMAGE"
truncate -s "${IMAGE_SIZE_MB}M" "$IMAGE"

populate_host() {
    mkfs.fat -F 32 -n LARPER "$IMAGE" >/dev/null
    mmd -i "$IMAGE" ::/EFI ::/EFI/BOOT ::/boot
    mcopy -i "$IMAGE" "$EFI" ::/EFI/BOOT/BOOTX64.EFI
    mcopy -i "$IMAGE" "$KERNEL" ::/boot/kernel.elf
}

populate_docker() {
    docker run --rm -v "$ROOT:/work" -w /work --user "$(id -u):$(id -g)" \
        --entrypoint sh "$TOOLS_IMAGE" -c \
        "mkfs.fat -F 32 -n LARPER '$IMAGE_REL' >/dev/null && \
         mmd -i '$IMAGE_REL' ::/EFI ::/EFI/BOOT ::/boot && \
         mcopy -i '$IMAGE_REL' build/BOOTX64.EFI ::/EFI/BOOT/BOOTX64.EFI && \
         mcopy -i '$IMAGE_REL' build/kernel.elf ::/boot/kernel.elf"
}

if command -v mkfs.fat >/dev/null 2>&1 && command -v mmd >/dev/null 2>&1 && command -v mcopy >/dev/null 2>&1; then
    populate_host
elif command -v docker >/dev/null 2>&1; then
    populate_docker
else
    echo "error: install mtools + dosfstools, or Docker" >&2
    exit 1
fi

echo "[4/4] Done"
echo "Kernel: $KERNEL"
echo "Image:  $IMAGE"
