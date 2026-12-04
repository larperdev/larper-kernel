#!/usr/bin/env bash
# Boot the test image in QEMU and verify the kernel's automated self-test.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

IMAGE="$ROOT/build/esp-test.img"
LOG="$ROOT/build/serial-test.log"
QEMU_IMAGE="${QEMU_IMAGE:-lnt-qemu:latest}"

rm -f "$IMAGE" "$LOG"
GRUB_CFG="$ROOT/boot/grub-test.cfg" IMAGE="$IMAGE" "$ROOT/scripts/build.sh"

status=0
if command -v qemu-system-x86_64 >/dev/null 2>&1 && [ -f /usr/share/OVMF/OVMF.fd ]; then
    timeout 60s qemu-system-x86_64 \
        -machine pc \
        -m 256M \
        -display vnc=127.0.0.1:1 \
        -serial "file:$LOG" \
        -bios /usr/share/OVMF/OVMF.fd \
        -drive "format=raw,file=$IMAGE,if=ide" \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
        -no-reboot || status=$?
else
    timeout 60s docker run --rm \
        -v "$ROOT:/work" -w /work --user "$(id -u):$(id -g)" \
        "$QEMU_IMAGE" \
        qemu-system-x86_64 \
        -machine pc \
        -m 256M \
        -display vnc=127.0.0.1:1 \
        -serial "file:/work/build/serial-test.log" \
        -bios /usr/share/OVMF/OVMF.fd \
        -drive "format=raw,file=build/esp-test.img,if=ide" \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
        -no-reboot || status=$?
fi

if [ ! -f "$LOG" ]; then
    echo "FAIL: QEMU produced no serial log" >&2
    exit 1
fi

cat "$LOG"

# isa-debug-exit turns a guest write of 1 into process exit status 3.  A
# timeout (124) means the kernel never reached its exit path.
if grep -q "SELFTEST: PASS" "$LOG" \
    && grep -q "display: .*framebuffer" "$LOG" \
    && [ "$status" -ne 124 ]; then
    echo
    echo "PASS: kernel booted and all self-tests passed (QEMU status $status)"
    exit 0
fi

echo
echo "FAIL: self-test did not pass (QEMU status $status)" >&2
exit 1
