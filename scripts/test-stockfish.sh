#!/usr/bin/env bash
# Build a 256 MiB NNUE image, run the standard 51-position bench, and check
# that the kernel reproduces the upstream 59,450-node result.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

IMAGE="$ROOT/build/esp-sfbench.img"
LOG="$ROOT/build/serial-sfbench.log"
NNUE="$ROOT/build/nnue.nnue"
QEMU_IMAGE="${QEMU_IMAGE:-lnt-qemu:latest}"

if [ ! -f "$NNUE" ]; then
    echo "error: $NNUE is missing; copy the Stockfish net there first" >&2
    exit 1
fi

rm -f "$IMAGE" "$LOG"
GRUB_CFG="$ROOT/boot/grub-sfbench.cfg" IMAGE="$IMAGE" IMAGE_SIZE_MB=256 \
    "$ROOT/scripts/build.sh"

if command -v mcopy >/dev/null 2>&1; then
    mcopy -i "$IMAGE" "$NNUE" ::/boot/nn-cffaa7088d7d.nnue
else
    docker run --rm -v "$ROOT:/work" -w /work --user "$(id -u):$(id -g)" \
        --entrypoint sh "$QEMU_IMAGE" -c \
        "mcopy -i build/esp-sfbench.img build/nnue.nnue ::/boot/nn-cffaa7088d7d.nnue"
fi

status=0
if command -v qemu-system-x86_64 >/dev/null 2>&1 && [ -f /usr/share/OVMF/OVMF.fd ]; then
    timeout 240s qemu-system-x86_64 \
        -machine pc -smp 4 -m 2G -display none \
        -serial "file:$LOG" \
        -bios /usr/share/OVMF/OVMF.fd \
        -drive "format=raw,file=$IMAGE,if=virtio" \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
        -no-reboot || status=$?
else
    timeout 240s docker run --rm \
        -v "$ROOT:/work" -w /work --user "$(id -u):$(id -g)" \
        "$QEMU_IMAGE" \
        qemu-system-x86_64 \
        -machine pc -smp 4 -m 2G -display none \
        -serial "file:/work/build/serial-sfbench.log" \
        -bios /usr/share/OVMF/OVMF.fd \
        -drive "format=raw,file=build/esp-sfbench.img,if=virtio" \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
        -no-reboot || status=$?
fi

if [ ! -f "$LOG" ]; then
    echo "FAIL: QEMU produced no serial log" >&2
    exit 1
fi
cat "$LOG"

if [ "$status" -eq 124 ]; then
    echo "FAIL: bench timed out" >&2
    exit 1
fi
if ! grep -q "nnue loaded: 131 MiB" "$LOG"; then
    echo "FAIL: NNUE did not load" >&2
    exit 1
fi
if ! grep -q "bench total nodes 59450 in 51 positions" "$LOG"; then
    echo "FAIL: upstream bench total did not match 59450" >&2
    exit 1
fi

echo
echo "PASS: Stockfish bench matched upstream (59450 nodes, 51 positions)"
