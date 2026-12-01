DEVICE_CC ?= /usr/bin/clang
DEVICE_CFLAGS ?= -I/usr/arm-none-eabi/include/
DEVICE_FEATURES ?=
DEVICE_FEATURE_ARGS = $(if $(strip $(DEVICE_FEATURES)),--features $(strip $(DEVICE_FEATURES)))
DEVICE_CARGO_ARGS=\
	--manifest-path=device/spatial/Cargo.toml \
	--target-dir=device/target/ \
	--target thumbv7em-none-eabihf \
	--config device/.cargo/config.toml \
	$(DEVICE_FEATURE_ARGS)

device-build:
	CC=$(DEVICE_CC) CFLAGS="$(DEVICE_CFLAGS)" cargo build $(DEVICE_CARGO_ARGS)

# Build the firmware with defmt logs sent over USB CDC-ACM.
device-build-usb:
	$(MAKE) device-build DEVICE_FEATURES=usb-logging

device-run:
	CC=$(DEVICE_CC) CFLAGS="$(DEVICE_CFLAGS)" cargo run $(DEVICE_CARGO_ARGS)

HOST_ARGS ?= device/target/thumbv7em-none-eabihf/debug/spatial

host-build:
	cargo build -p client

host-run:
	cargo run -p client -- $(HOST_ARGS)
