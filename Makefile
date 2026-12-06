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

# Host-side clients, mock daemon, and tests.
CARGO ?= cargo
CMAKE ?= cmake
CTEST ?= ctest
UV ?= uv

QT6121_PREFIX ?= /tmp/opencode/qt6121
UI_BUILD_DIR ?= ui/build-qt6121
UI_BUILD_TYPE ?= Debug
UI_CMAKE_PREFIX_PATH ?= $(QT6121_PREFIX)/usr;/usr
UI_QT6_DIR ?= $(QT6121_PREFIX)/usr/lib/cmake/Qt6
UI_LD_LIBRARY_PATH ?= $(QT6121_PREFIX)/usr/lib
DAEMON_SOCKET ?= /tmp/spatial-daemon.sock

.PHONY: daemon daemon-run mock-daemon host-test python-protos python-test qt6121-setup ui-configure ui-build ui-test test

daemon:
	$(CARGO) build -p client --bin spatial-daemon

daemon-run:
	$(CARGO) run -p client --bin spatial-daemon -- $(DAEMON_SOCKET)

mock-daemon:
	$(CARGO) build -p client --bin mock_daemon

host-test:
	$(CARGO) test --workspace

python-protos:
	cd blender && $(UV) run python scripts/generate_protos.py

python-test: python-protos
	cd blender && $(UV) run pytest

qt6121-setup:
	ui/tools/setup-qt6121.sh "$(QT6121_PREFIX)"

ui-configure:
	@test -f "$(UI_QT6_DIR)/Qt6Config.cmake" || { \
		echo "Qt 6.12.1 prefix not found at $(QT6121_PREFIX)."; \
		echo "Run 'make qt6121-setup' first, or override UI_QT6_DIR."; \
		exit 1; \
	}
	$(CMAKE) -S ui -B $(UI_BUILD_DIR) -G Ninja \
		-DCMAKE_BUILD_TYPE=$(UI_BUILD_TYPE) \
		-DCMAKE_PREFIX_PATH="$(UI_CMAKE_PREFIX_PATH)" \
		-DQt6_DIR="$(UI_QT6_DIR)"

ui-build: ui-configure
	$(CMAKE) --build $(UI_BUILD_DIR)

ui-test: ui-build
	LD_LIBRARY_PATH="$(UI_LD_LIBRARY_PATH)" \
		$(CTEST) --test-dir $(UI_BUILD_DIR) --output-on-failure

test: host-test python-test ui-test
