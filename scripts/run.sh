#!/usr/bin/env bash
# Build the normal image and boot it interactively on the serial console.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

QEMU_IMAGE="${QEMU_IMAGE:-lnt-qemu:latest}"
IMAGE="$ROOT/build/esp.img"

if [ ! -f "$IMAGE" ] || find "$ROOT/src" "$ROOT/boot" "$ROOT/Cargo.toml" \
    "$ROOT/linker.ld" "$ROOT/build.rs" -newer "$IMAGE" -print -quit 2>/dev/null | grep -q .; then
    "$ROOT/scripts/build.sh"
fi

if command -v qemu-system-x86_64 >/dev/null 2>&1 && [ -f /usr/share/OVMF/OVMF.fd ]; then
    exec qemu-system-x86_64 \
        -machine pc \
        -m 256M \
        -display none \
        -serial mon:stdio \
        -bios /usr/share/OVMF/OVMF.fd \
        -drive "format=raw,file=$IMAGE,if=ide" \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04
else
    exec docker run --rm -it \
        -v "$ROOT:/work" -w /work --user "$(id -u):$(id -g)" \
        "$QEMU_IMAGE" \
        qemu-system-x86_64 \
        -machine pc \
        -m 256M \
        -display none \
        -serial mon:stdio \
        -bios /usr/share/OVMF/OVMF.fd \
        -drive "format=raw,file=build/esp.img,if=ide" \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04
fi
