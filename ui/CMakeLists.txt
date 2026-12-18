cmake_minimum_required(VERSION 3.21)

project(spatial_ui LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

# The visualizer itself only needs Core/Gui/Widgets. Direct USB HID access is
# implemented with Linux hidraw ioctls and has no extra dependencies. The
# daemon transport is optional: when Qt Grpc and Qt Protobuf are installed, the
# live client is compiled in; otherwise the UI runs in Demo or HID mode.
find_package(Qt6 REQUIRED COMPONENTS Core Gui Widgets)
find_package(Qt6 QUIET COMPONENTS Test)
find_package(Qt6 QUIET COMPONENTS Network Grpc Protobuf ProtobufWellKnownTypes)

qt_standard_project_setup()

set(SPATIAL_HAS_GRPC 0)
if(NOT (TARGET Qt6::Network
        AND TARGET Qt6::Grpc
        AND TARGET Qt6::Protobuf
        AND TARGET Qt6::ProtobufWellKnownTypes))
    message(STATUS
        "Qt Grpc/Protobuf not found: building the visualizer without the gRPC daemon transport")
elseif(Qt6_VERSION VERSION_LESS 6.10)
    message(STATUS
        "Qt ${Qt6_VERSION} is too old for the gRPC daemon transport: "
        "Qt >= 6.10 is required for unix-abstract sockets")
else()
    set(SPATIAL_HAS_GRPC 1)
endif()

if(SPATIAL_HAS_GRPC)
    set(SPATIAL_CONTRACTS_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../contracts")

    # Messages: daemon.qpb.h / daemon.qpb.cpp
    qt_add_protobuf(spatial_proto
        PROTO_FILES "${SPATIAL_CONTRACTS_DIR}/daemon.proto"
        PROTO_INCLUDES "${SPATIAL_CONTRACTS_DIR}"
    )

    target_link_libraries(spatial_proto PUBLIC
        Qt6::ProtobufWellKnownTypes
    )

    # Client stubs: daemon_client.grpc.qpb.h / daemon_client.grpc.qpb.cpp
    qt_add_grpc(spatial_grpc CLIENT
        PROTO_FILES "${SPATIAL_CONTRACTS_DIR}/daemon.proto"
        PROTO_INCLUDES "${SPATIAL_CONTRACTS_DIR}"
    )

    target_link_libraries(spatial_grpc PUBLIC
        spatial_proto
        Qt6::ProtobufWellKnownTypes
    )

    qt_add_library(spatial_client STATIC
        src/spatial_client.cpp
        src/spatial_client.h
    )

    target_include_directories(spatial_client PUBLIC
        "${CMAKE_CURRENT_SOURCE_DIR}/src"
    )

    target_link_libraries(spatial_client PUBLIC
        Qt6::Core
        Qt6::Grpc
        Qt6::Network
        Qt6::Protobuf
        Qt6::ProtobufWellKnownTypes
        spatial_proto
        spatial_grpc
    )
endif()

qt_add_executable(spatial-ui
    src/main.cpp
    src/main_window.cpp
    src/main_window.h
    src/device_view.cpp
    src/device_view.h
    src/health.cpp
    src/health.h
    src/hid_report.cpp
    src/hid_report.h
    src/hid_source.cpp
    src/hid_source.h
    src/rotation_integrator.cpp
    src/rotation_integrator.h
    src/sparkline.cpp
    src/sparkline.h
    src/simulated_source.cpp
    src/simulated_source.h
    src/telemetry.h
)

target_link_libraries(spatial-ui PRIVATE
    Qt6::Core
    Qt6::Gui
    Qt6::Widgets
)

target_compile_definitions(spatial-ui PRIVATE
    SPATIAL_HAS_GRPC=${SPATIAL_HAS_GRPC}
)

if(SPATIAL_HAS_GRPC)
    target_sources(spatial-ui PRIVATE
        src/grpc_source.cpp
        src/grpc_source.h
    )
    target_link_libraries(spatial-ui PRIVATE spatial_client)
endif()

include(CTest)
if(BUILD_TESTING AND TARGET Qt6::Test)
    add_subdirectory(tests)
endif()
