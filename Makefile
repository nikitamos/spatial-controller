DEVICE_CC ?= /usr/bin/clang
# Prefer the include layout of the installed ARM toolchain. Override
# DEVICE_CFLAGS on the command line if the headers live elsewhere.
DEVICE_NEWLIB_CFLAGS := $(if $(wildcard /usr/include/newlib/math.h),-I/usr/include/newlib,)
DEVICE_ARM_CFLAGS := $(if $(wildcard /usr/lib/arm-none-eabi/include/math.h),-I/usr/lib/arm-none-eabi/include,$(if $(wildcard /usr/arm-none-eabi/include/math.h),-I/usr/arm-none-eabi/include,))
DEVICE_CFLAGS ?= $(DEVICE_NEWLIB_CFLAGS) $(DEVICE_ARM_CFLAGS)
DEVICE_FEATURES ?=
DEVICE_FEATURE_ARGS = $(if $(strip $(DEVICE_FEATURES)),--features $(strip $(DEVICE_FEATURES)))
DEVICE_CARGO_ARGS=\
	--manifest-path=device/spatial/Cargo.toml \
	--target-dir=device/target/ \
	--target thumbv7em-none-eabihf \
	--config device/.cargo/config.toml \
	$(DEVICE_FEATURE_ARGS)

device-build: ## Build device firmware
	CC=$(DEVICE_CC) CFLAGS="$(DEVICE_CFLAGS)" cargo build $(DEVICE_CARGO_ARGS)

device-build-usb: ## Build the device firmware with USB logging enabled
	$(MAKE) device-build DEVICE_FEATURES=usb-logging

device-run: ## Build device firmware and flush the device
	CC=$(DEVICE_CC) CFLAGS="$(DEVICE_CFLAGS)" cargo run $(DEVICE_CARGO_ARGS)

device-attach: ## Attach probe-rs to the connected device
	probe-rs attach device/target/thumbv7em-none-eabihf/debug/spatial --chip STM32F411CE

HOST_ARGS ?= device/target/thumbv7em-none-eabihf/debug/spatial
FIRMWARE_ELF ?= $(HOST_ARGS)

host-run:
	cargo run -p client -- $(HOST_ARGS)

# Host-side clients, mock daemon, and tests.
CARGO ?= cargo
CMAKE ?= cmake
CTEST ?= ctest
UV ?= uv

UI_BUILD_DIR ?= ui/build
UI_BUILD_TYPE ?= Debug
# Abstract Unix socket name shared by the daemon, mock daemon, and UI.
DAEMON_SOCKET ?= spatial-daemon

.PHONY: daemon daemon-run mock-daemon host-test python-protos python-test ui-configure ui-build ui-run ui-hid ui-test test compile_commands dashboard

daemon: ## Build the daemon
	$(CARGO) build -p client

daemon-run: ## Run the daemon
	SPATIAL_FIRMWARE_ELF=$(FIRMWARE_ELF) $(CARGO) run -p client --bin spatial-daemon -- $(DAEMON_SOCKET)

mock-daemon: ## Run the mock daemon
	$(CARGO) run -p client --bin mock_daemon -- $(DAEMON_SOCKET)

host-test: ## Run all tests for Rust client code
	$(CARGO) test --workspace

python-protos: ## Compile protobufs for Python module
	cd blender && $(UV) run python scripts/generate_protos.py

python-test: python-protos ## Run Python tests
	cd blender && $(UV) run pytest

ui-configure: ## Configure CMake build of the UI
	$(CMAKE) -S ui -B $(UI_BUILD_DIR) -G Ninja \
		-DCMAKE_BUILD_TYPE=$(UI_BUILD_TYPE) \
		-DCMAKE_EXPORT_COMPILE_COMMANDS=ON

ui-build: ui-configure ## Build UI (using CMake)
	$(CMAKE) --build $(UI_BUILD_DIR)

ui-run: ui-build ## Run the UI against the shared daemon socket
	$(UI_BUILD_DIR)/spatial-ui --socket $(DAEMON_SOCKET)

ui-hid: ui-build ## Run the UI with direct USB HID access
	$(UI_BUILD_DIR)/spatial-ui --hid

ui-test: ui-build ## Run UI tests
	$(CTEST) --test-dir $(UI_BUILD_DIR) --output-on-failure

test: host-test python-test ui-test ## Run all tests

compile_commands: ui-configure ## Symlinks compile_commands.json in the repository root
	rm -f compile_commands.json
	ln -s $(UI_BUILD_DIR)/compile_commands.json compile_commands.json

hid-descriptor: ## Rebuild HID descriptor for the device
	set -e
	git submodule update
	mkdir -p hid/build
	$(CMAKE) -S hid -B hid/build
	$(CMAKE) --build hid/build
	./hid/build/hid-writer > docking/src/descriptor.rs

help: ## Show this help message
	@grep -hE '^[a-zA-Z0-9_-]+:.*?## .*$$' $(MAKEFILE_LIST) | \
		awk 'BEGIN {FS = ":.*?## "}; {printf "\033[36m%-18s\033[0m %s\n", $$1, $$2}'

dashboard: ## Runs monitor of magnetic field and rotating cube demo
	cd blender && \
	$(UV) run --with matplotlib scripts/plot_field.py &
	cd blender && \
	$(UV) run --with matplotlib --with numpy scripts/demo_2dof.py & \
	wait