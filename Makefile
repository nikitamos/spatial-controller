DEVICE_CARGO_ARGS=\
	--manifest-path=device/spatial/Cargo.toml \
	--target-dir=device/target/ \
	--target thumbv7em-none-eabihf \
	--config device/.cargo/config.toml

device-build:
	cargo build $(DEVICE_CARGO_ARGS)

device-run:
	cargo run $(DEVICE_CARGO_ARGS)

host-build:
	echo "not implemented"