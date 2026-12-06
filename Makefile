.PHONY: all build run test test-stockfish usb-image usb-image-nnue clean

all: build

build:
	./scripts/build.sh

run:
	./scripts/run.sh

test:
	./scripts/test.sh

test-stockfish:
	./scripts/test-stockfish.sh

usb-image:
	./scripts/build-usb.sh

usb-image-nnue:
	GRUB_CFG="$(CURDIR)/boot/grub-nnue.cfg" ./scripts/build-usb.sh

clean:
	cargo clean
	rm -rf build
