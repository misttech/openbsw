# Copyright 2026 Mist Tecnologia LTDA. All rights reserved.

# The async backend for CHERIoT RTOS. Only its types so far, enough to compile
# the libraries that use async purecap; the implementation comes with the RTOS
# integration.

add_library(asyncCheriot INTERFACE)

target_include_directories(asyncCheriot INTERFACE include)

target_link_libraries(asyncCheriot INTERFACE asyncImpl common timer)
