# Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
# SPDX-License-Identifier: Apache-2.0

# app.referenceAppRust: the reference application in Rust for the NUCLEO-G474RE on
# FreeRTOS. Cargo builds the crates of rust/ into one static library; the platform
# layer is linked as the C++ application links it: startup code and linker script,
# clock, UART, FDCAN and watchdog drivers, the FreeRTOS kernel with its Cortex-M4
# port and FreeRTOSConfig.h. The shim is the only source of its own.
#
# Added by executables/referenceApp/CMakeLists.txt when BUILD_RUST_REFERENCE_APP is on,
# which the configure preset nucleo-g474re-freertos-rust-gcc sets.

if (NOT BUILD_TARGET_PLATFORM STREQUAL "NUCLEO_G474RE"
    OR NOT BUILD_TARGET_RTOS STREQUAL "FREERTOS")
    message(
        FATAL_ERROR
            "app.referenceAppRust is ported for NUCLEO_G474RE with FREERTOS only")
endif ()

# The platform builds hard-float (-mfloat-abi=hard -mfpu=fpv4-sp-d16).
set(rust_target "thumbv7em-none-eabihf")
set(rust_target_dir "${CMAKE_CURRENT_BINARY_DIR}/target")
set(rust_library "${rust_target_dir}/${rust_target}/release/libreference_app.a")
# An output that is never created makes CMake run cargo on every build; cargo itself
# decides what is stale.
set(rust_always_run "${CMAKE_CURRENT_BINARY_DIR}/always-run-cargo")
add_custom_command(
    OUTPUT ${rust_always_run}
    BYPRODUCTS ${rust_library}
    USES_TERMINAL
    COMMAND
        cargo build --locked --release --package openbsw-reference-app --target
        ${rust_target} --target-dir ${rust_target_dir}
    WORKING_DIRECTORY ${CMAKE_CURRENT_SOURCE_DIR}/..
    COMMENT "Building the Rust reference application")
add_custom_target(referenceAppRustLibrary DEPENDS ${rust_always_run})

set(platform_main_dir
    "${OPENBSW_APP_DIR}/platforms/nucleo_g474re/main")

add_executable(
    app.referenceAppRust
    src/freertos_shim.cpp
    # The platform's interrupt vectors and static BSP, as they are.
    ${platform_main_dir}/src/os/isr/isr_can.cpp
    ${platform_main_dir}/src/os/isr/isr_sys.cpp
    ${platform_main_dir}/src/lifecycle/StaticBsp.cpp)

set_target_properties(app.referenceAppRust PROPERTIES SUFFIX ".elf")
add_dependencies(app.referenceAppRust referenceAppRustLibrary)

target_include_directories(app.referenceAppRust
                           PRIVATE ${platform_main_dir}/include)

get_target_property(LINKER_SCRIPT startUp PROP_LINKER_SCRIPT)
target_link_options(app.referenceAppRust PRIVATE -T ${LINKER_SCRIPT})
set_target_properties(app.referenceAppRust PROPERTIES LINK_DEPENDS
                                                      ${LINKER_SCRIPT})

target_link_libraries(
    app.referenceAppRust
    PRIVATE bspCan
            bspClock
            bspConfiguration
            bspMcu
            bspTimer
            bspUart
            freeRtos
            freeRtosCm4SysTick
            safeBspMcuWatchdog
            socBsp
            startUp
            ${rust_library})
