# Copyright 2026 Mist Tecnologia LTDA. All rights reserved.

# CHERIoT clang, purecap: every pointer is a 64-bit capability with bounds and
# permissions. The flags are those CHERIoT RTOS's xmake toolchain gives a
# compartment (sdk/xmake.lua, toolchain "cheriot-clang"), so code compiled here
# links into a CHERIoT RTOS image, plus the CHERI warnings: they name the code
# that loses a pointer's provenance or assumes its size.
#
# CHERIOT_TOOLS: the unpacked CHERIoT toolchain (/cheriot-tools in its dev
# container). CHERIOT_RTOS_SDK: the RTOS's sdk/ directory, for its freestanding
# C and C++ headers. CHERIOT_COMPARTMENT: the compartment this code belongs to.
# platforms/cheriot/libc/include, ahead of the RTOS's headers, fills gaps in its
# freestanding C and C++ library. CHERIOT_BOARD_INCLUDES: the board's driver
# headers, as its board JSON lists them (the Sail simulator's by default).

include_guard(GLOBAL)

set(CMAKE_SYSTEM_NAME Generic)
set(CMAKE_SYSTEM_PROCESSOR riscv32)
set(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)

foreach (var CHERIOT_TOOLS CHERIOT_RTOS_SDK)
    if (NOT DEFINED ${var} AND DEFINED ENV{${var}})
        set(${var} "$ENV{${var}}")
    endif ()
    if (NOT DEFINED ${var})
        message(FATAL_ERROR "Set ${var} (see cmake/toolchains/Cheriot.cmake)")
    endif ()
endforeach ()
list(APPEND CMAKE_TRY_COMPILE_PLATFORM_VARIABLES CHERIOT_TOOLS CHERIOT_RTOS_SDK)
if (NOT DEFINED CHERIOT_BOARD_INCLUDES)
    set(CHERIOT_BOARD_INCLUDES "-I${CHERIOT_RTOS_SDK}/include/platform/sail \
        -I${CHERIOT_RTOS_SDK}/include/platform/generic-riscv")
endif ()
if (NOT DEFINED CHERIOT_COMPARTMENT)
    set(CHERIOT_COMPARTMENT openbsw)
endif ()

set(CMAKE_C_COMPILER "${CHERIOT_TOOLS}/bin/clang")
set(CMAKE_CXX_COMPILER "${CHERIOT_TOOLS}/bin/clang++")
set(CMAKE_ASM_COMPILER "${CHERIOT_TOOLS}/bin/clang")
# The toolchain has no archiver (CHERIoT RTOS links with ld.lld -r): CMake uses
# the host's, which only needs to collect objects.

set(_CHERIOT_FLAGS
    "-target riscv32-unknown-cheriotrtos -mcpu=cheriot -mabi=cheriot \
    -mxcheri-rvc -mrelax -fshort-wchar -ffunction-sections -fdata-sections \
    -fomit-frame-pointer -fno-builtin-setjmp -fno-builtin-longjmp \
    -fno-builtin-printf -fno-exceptions -fno-asynchronous-unwind-tables \
    -fno-c++-static-destructors -fno-rtti -nostdinc \
    -I${CMAKE_CURRENT_LIST_DIR}/../../platforms/cheriot/libc/include \
    -I${CHERIOT_RTOS_SDK}/include/c++-config \
    -I${CHERIOT_RTOS_SDK}/include/libc++ -I${CHERIOT_RTOS_SDK}/include \
    ${CHERIOT_BOARD_INCLUDES} \
    -cheri-compartment=${CHERIOT_COMPARTMENT} \
    -Wcheri -Wcheri-pedantic -Wcheri-bitwise-operations")

set(CMAKE_C_FLAGS_INIT "${_CHERIOT_FLAGS}")
set(CMAKE_CXX_FLAGS_INIT
    "${_CHERIOT_FLAGS} -fno-threadsafe-statics -fno-use-cxa-atexit")
set(CMAKE_ASM_FLAGS_INIT "${_CHERIOT_FLAGS}")
set(CMAKE_C_FLAGS_RELEASE
    "-Os -DNDEBUG"
    CACHE STRING "" FORCE)
set(CMAKE_CXX_FLAGS_RELEASE
    "-Os -DNDEBUG"
    CACHE STRING "" FORCE)

add_compile_definitions(REALTIME_OS=1)
