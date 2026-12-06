#!/usr/bin/env bash
# Build 256 MiB NNUE images and gate both Stockfish checks:
#   - the standard 51-position bench must reproduce 59,450 nodes
#   - a depth-12 service search must run on the AP workers
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

NNUE="$ROOT/build/nnue.nnue"
QEMU_IMAGE="${QEMU_IMAGE:-lnt-qemu:latest}"
# Enough vCPUs to prove the pool is no longer capped at 16 helpers.
MULTICORE_SMP="${MULTICORE_SMP:-20}"

if [ ! -f "$NNUE" ]; then
    echo "error: $NNUE is missing; copy the Stockfish net there first" >&2
    exit 1
fi

build_image() {
    local grub="$1"
    local image="$2"
    rm -f "$image"
    GRUB_CFG="$grub" IMAGE="$image" IMAGE_SIZE_MB=256 "$ROOT/scripts/build.sh"
    if command -v mcopy >/dev/null 2>&1; then
        mcopy -i "$image" "$NNUE" ::/boot/nn-cffaa7088d7d.nnue
    else
        docker run --rm -v "$ROOT:/work" -w /work --user "$(id -u):$(id -g)" \
            --entrypoint sh "$QEMU_IMAGE" -c \
            "mcopy -i '${image#"$ROOT/"}' '${NNUE#"$ROOT/"}' ::/boot/nn-cffaa7088d7d.nnue"
    fi
}

run_qemu() {
    local image="$1"
    local log="$2"
    local smp="$3"
    local status=0
    rm -f "$log"
    if command -v qemu-system-x86_64 >/dev/null 2>&1 && [ -f /usr/share/OVMF/OVMF.fd ]; then
        timeout 900s qemu-system-x86_64 \
            -machine pc -smp "$smp" -m 2G -display none \
            -serial "file:$log" \
            -bios /usr/share/OVMF/OVMF.fd \
            -drive "format=raw,file=$image,if=virtio" \
            -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
            -no-reboot || status=$?
    else
        timeout 900s docker run --rm \
            -v "$ROOT:/work" -w /work --user "$(id -u):$(id -g)" \
            "$QEMU_IMAGE" \
            qemu-system-x86_64 \
            -machine pc -smp "$smp" -m 2G -display none \
            -serial "file:/work/${log#"$ROOT/"}" \
            -bios /usr/share/OVMF/OVMF.fd \
            -drive "format=raw,file=${image#"$ROOT/"},if=virtio" \
            -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
            -no-reboot || status=$?
    fi
    if [ "$status" -eq 124 ]; then
        echo "FAIL: QEMU timed out (status 124)" >&2
        exit 1
    fi
    if [ ! -f "$log" ]; then
        echo "FAIL: QEMU produced no serial log" >&2
        exit 1
    fi
}

BENCH_IMAGE="$ROOT/build/esp-sfbench.img"
BENCH_LOG="$ROOT/build/serial-sfbench.log"
build_image "$ROOT/boot/grub-sfbench.cfg" "$BENCH_IMAGE"
run_qemu "$BENCH_IMAGE" "$BENCH_LOG" 4
cat "$BENCH_LOG"

if ! grep -q "nnue loaded: 131 MiB" "$BENCH_LOG"; then
    echo "FAIL: NNUE did not load" >&2
    exit 1
fi
if ! grep -q "bench total nodes 59450 in 51 positions" "$BENCH_LOG"; then
    echo "FAIL: upstream bench total did not match 59450" >&2
    exit 1
fi
echo "PASS: Stockfish bench matched upstream (59450 nodes, 51 positions)"

MULTI_IMAGE="$ROOT/build/esp-sfmulticore.img"
MULTI_LOG="$ROOT/build/serial-sfmulticore.log"
build_image "$ROOT/boot/grub-sfmulticore.cfg" "$MULTI_IMAGE"
run_qemu "$MULTI_IMAGE" "$MULTI_LOG" "$MULTICORE_SMP"
cat "$MULTI_LOG"

if ! grep -q "engine: threads $MULTICORE_SMP of $MULTICORE_SMP online PASS" "$MULTI_LOG"; then
    echo "FAIL: engine did not use all $MULTICORE_SMP online CPUs" >&2
    exit 1
fi
if ! grep -q "engine: multicore PASS" "$MULTI_LOG"; then
    echo "FAIL: multicore self-test did not pass" >&2
    exit 1
fi
if ! grep -q "engine: time control PASS" "$MULTI_LOG"; then
    echo "FAIL: time-limited search did not pass" >&2
    exit 1
fi
if ! grep -q "engine: bestmove .* nodes " "$MULTI_LOG"; then
    echo "FAIL: multicore search returned no bestmove/nodes" >&2
    exit 1
fi
echo "PASS: multicore service search ran on the AP workers"
