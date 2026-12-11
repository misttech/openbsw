# Copyright 2026 Mist Tecnologia LTDA. All rights reserved.

# CHERIoT platform options: CAN, transport and UDS, as the reference application
# runs them over CAN. The platform and its RTOS backend (asyncCheriot) only hold
# what a purecap compile of the libraries needs so far.

set(OPENBSW_PLATFORM cheriot)
set(BUILD_TARGET_RTOS
    "CHERIOT"
    CACHE STRING "" FORCE)

set(PLATFORM_SUPPORT_CAN
    ON
    CACHE BOOL "" FORCE)
set(PLATFORM_SUPPORT_TRANSPORT
    ON
    CACHE BOOL "" FORCE)
set(PLATFORM_SUPPORT_UDS
    ON
    CACHE BOOL "" FORCE)
foreach (
    option
    IO
    ETHERNET
    IPV6
    STORAGE
    WATCHDOG
    MPU
    ROM_CHECK
    MIDDLEWARE)
    set(PLATFORM_SUPPORT_${option}
        OFF
        CACHE BOOL "" FORCE)
endforeach ()
