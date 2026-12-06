# Path to the Rust mock daemon built from the repository root.
set(SPATIAL_MOCK_DAEMON "${CMAKE_CURRENT_SOURCE_DIR}/../../target/debug/mock_daemon")

add_custom_target(spatial_mock_daemon
    COMMAND cargo build --quiet -p client --bin mock_daemon
    WORKING_DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}/../.."
    COMMENT "Building the Rust mock daemon for integration tests"
    VERBATIM
)

qt_add_executable(tst_spatial_client
    tst_spatial_client.cpp
)

target_compile_definitions(tst_spatial_client PRIVATE
    SPATIAL_MOCK_DAEMON="${SPATIAL_MOCK_DAEMON}"
)

target_link_libraries(tst_spatial_client PRIVATE
    Qt6::Test
    spatial_client
)

add_dependencies(tst_spatial_client spatial_mock_daemon)

add_test(NAME spatial_client COMMAND tst_spatial_client)
set_tests_properties(spatial_client PROPERTIES TIMEOUT 60)
