# Copyright 2026 Mist Tecnologia LTDA. All rights reserved.

# The CHERIoT platform. Only the headers a purecap compile of the libraries
# needs so far; drivers come with the board support.

add_library(bspInterruptsImpl INTERFACE)
target_include_directories(bspInterruptsImpl
                           INTERFACE bsp/bspInterruptsImpl/include)
