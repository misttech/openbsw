// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.

/**
 * CHERIoT RTOS's <stdint.h>, with the least and fast signed minimums it defines
 * as compiler macros clang does not predefine (__INT_LEAST8_MIN__ and so on).
 */

#pragma once

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wgnu-include-next"
#include_next <stdint.h>
#pragma clang diagnostic pop

#undef INT_LEAST8_MIN
#undef INT_FAST8_MIN
#undef INT_LEAST16_MIN
#undef INT_FAST16_MIN
#undef INT_LEAST32_MIN
#undef INT_FAST32_MIN
#undef INT_LEAST64_MIN
#undef INT_FAST64_MIN
#define INT_LEAST8_MIN  (-INT_LEAST8_MAX - 1)
#define INT_FAST8_MIN   (-INT_FAST8_MAX - 1)
#define INT_LEAST16_MIN (-INT_LEAST16_MAX - 1)
#define INT_FAST16_MIN  (-INT_FAST16_MAX - 1)
#define INT_LEAST32_MIN (-INT_LEAST32_MAX - 1)
#define INT_FAST32_MIN  (-INT_FAST32_MAX - 1)
#define INT_LEAST64_MIN (-INT_LEAST64_MAX - 1)
#define INT_FAST64_MIN  (-INT_FAST64_MAX - 1)
