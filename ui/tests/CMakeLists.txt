# The simulator test only needs Qt Core, so it is available even when the
# Grpc/Protobuf modules are missing.
if(TARGET Qt6::Test)
    qt_add_executable(tst_simulated_source
        tst_simulated_source.cpp
        ../src/simulated_source.cpp
        ../src/simulated_source.h
        ../src/telemetry.h
    )

    target_include_directories(tst_simulated_source PRIVATE
        "${CMAKE_CURRENT_SOURCE_DIR}/../src"
    )

    target_link_libraries(tst_simulated_source PRIVATE
        Qt6::Core
        Qt6::Test
    )

    add_test(NAME simulated_source COMMAND tst_simulated_source)
    set_tests_properties(simulated_source PROPERTIES TIMEOUT 30)

    # The report parser is platform-independent and does not need hardware.
    qt_add_executable(tst_hid_report
        tst_hid_report.cpp
        ../src/hid_report.cpp
        ../src/hid_report.h
    )

    target_include_directories(tst_hid_report PRIVATE
        "${CMAKE_CURRENT_SOURCE_DIR}/../src"
    )

    target_link_libraries(tst_hid_report PRIVATE
        Qt6::Core
        Qt6::Test
    )

    add_test(NAME hid_report COMMAND tst_hid_report)
    set_tests_properties(hid_report PROPERTIES TIMEOUT 30)

    # Rotation integration and health formatting are pure UI logic.
    qt_add_executable(tst_telemetry_logic
        tst_telemetry_logic.cpp
        ../src/health.cpp
        ../src/health.h
        ../src/rotation_integrator.cpp
        ../src/rotation_integrator.h
        ../src/telemetry.h
    )

    target_include_directories(tst_telemetry_logic PRIVATE
        "${CMAKE_CURRENT_SOURCE_DIR}/../src"
    )

    target_link_libraries(tst_telemetry_logic PRIVATE
        Qt6::Core
        Qt6::Test
    )

    add_test(NAME telemetry_logic COMMAND tst_telemetry_logic)
    set_tests_properties(telemetry_logic PROPERTIES TIMEOUT 30)
endif()

if(SPATIAL_HAS_GRPC AND TARGET Qt6::Test)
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

    qt_add_executable(tst_grpc_source
        tst_grpc_source.cpp
        ../src/grpc_source.cpp
        ../src/grpc_source.h
        ../src/rotation_integrator.cpp
        ../src/rotation_integrator.h
        ../src/telemetry.h
    )

    target_compile_definitions(tst_grpc_source PRIVATE
        SPATIAL_MOCK_DAEMON="${SPATIAL_MOCK_DAEMON}"
    )

    target_include_directories(tst_grpc_source PRIVATE
        "${CMAKE_CURRENT_SOURCE_DIR}/../src"
    )

    target_link_libraries(tst_grpc_source PRIVATE
        Qt6::Test
        spatial_client
    )

    add_dependencies(tst_grpc_source spatial_mock_daemon)

    add_test(NAME grpc_source COMMAND tst_grpc_source)
    set_tests_properties(grpc_source PROPERTIES TIMEOUT 60)
endif()
