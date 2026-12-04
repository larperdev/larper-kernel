.PHONY: all build run test usb-image clean

all: build

build:
	./scripts/build.sh

run:
	./scripts/run.sh

test:
	./scripts/test.sh

usb-image:
	./scripts/build-usb.sh

clean:
	cargo clean
	rm -rf build
