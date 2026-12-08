cmake_minimum_required(VERSION 4.0)

project(spatial_ui LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(Qt6 REQUIRED COMPONENTS
    Core
    Grpc
    Network
    Protobuf
    ProtobufWellKnownTypes
    Test
)

qt_standard_project_setup()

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

qt_add_executable(spatial-ui
    src/main.cpp
)

target_link_libraries(spatial-ui PRIVATE
    spatial_client
)

include(CTest)
if(BUILD_TESTING)
    add_subdirectory(tests)
endif()
