#!/usr/bin/env bash
# Set up a local Qt 6.12.1 prefix for building the UI.
#
# Some distributions ship qt6-grpc 6.12.1 together with qt6-base 6.12.0.
# QtGrpc 6.12.1 links against private QtCore symbols tagged with the exact
# patch version, so the system mix fails at link time. This script extracts
# the matching qt6-base package into a local prefix and reuses the separately
# installed QtGrpc/QtProtobuf CMake packages.
set -euo pipefail

PREFIX="${1:-/tmp/opencode/qt6121}"
VERSION="${QT6121_VERSION:-6.12.1-1}"
PACKAGE="qt6-base-${VERSION}-x86_64.pkg.tar.zst"
ARCHIVE="${QT6121_ARCHIVE:-/tmp/opencode/${PACKAGE}}"
URL="${QT6121_URL:-https://geo.mirror.pkgbuild.com/extra/os/x86_64/${PACKAGE}}"

if [[ -z "${PREFIX}" || "${PREFIX}" == "/" ]]; then
    echo "refusing to use unsafe prefix: '${PREFIX}'" >&2
    exit 1
fi

if [[ ! -f "${ARCHIVE}" ]]; then
    mkdir -p "$(dirname "${ARCHIVE}")"
    echo "Downloading ${URL}"
    curl -fL --retry 3 --connect-timeout 15 -o "${ARCHIVE}" "${URL}"
fi

rm -rf "${PREFIX}"
mkdir -p "${PREFIX}"
tar --zstd -xf "${ARCHIVE}" -C "${PREFIX}"

QT_CMAKE_DIR="${PREFIX}/usr/lib/cmake/Qt6"
SYSTEM_QT_CMAKE_DIR="/usr/lib/cmake/Qt6"

# Qt's base package does not install the Find*.cmake helpers that are also
# needed by QtGrpc's tools package. Copy the ones missing from the local
# prefix; the extracted 6.12.1 files take precedence.
for file in "${SYSTEM_QT_CMAKE_DIR}"/*; do
    name="$(basename "${file}")"
    if [[ ! -e "${QT_CMAKE_DIR}/${name}" ]]; then
        cp -a "${file}" "${QT_CMAKE_DIR}/${name}"
    fi
done

# QtGrpc and QtProtobuf are distributed separately from qt6-base.
for module in \
    Qt6Grpc Qt6GrpcPrivate Qt6GrpcTools \
    Qt6Protobuf Qt6ProtobufPrivate Qt6ProtobufTools \
    Qt6ProtobufWellKnownTypes Qt6ProtobufWellKnownTypesPrivate
do
    source_dir="/usr/lib/cmake/${module}"
    if [[ ! -d "${source_dir}" ]]; then
        echo "warning: ${source_dir} is missing; install the matching Qt module" >&2
        continue
    fi
    if [[ ! -e "${PREFIX}/usr/lib/cmake/${module}" ]]; then
        ln -s "${source_dir}" "${PREFIX}/usr/lib/cmake/${module}"
    fi
done

cat <<EOF
Qt 6.12.1 prefix ready: ${PREFIX}

Configure the UI with:
  cmake -S ui -B ui/build-qt6121 -G Ninja -DCMAKE_BUILD_TYPE=Debug \\
    -DCMAKE_PREFIX_PATH="${PREFIX}/usr;/usr" \\
    -DQt6_DIR="${PREFIX}/usr/lib/cmake/Qt6"

Run tests with:
  LD_LIBRARY_PATH="${PREFIX}/usr/lib" ctest --test-dir ui/build-qt6121 --output-on-failure
EOF
