// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.

#pragma once

#include <cstdint>

/**
 * Suspend and resume all interrupts. Declared only: the RTOS integration
 * defines them.
 */
typedef uint32_t OldIntEnabledStatusValueType;

OldIntEnabledStatusValueType getOldIntEnabledStatusValueAndSuspendAllInterrupts();
#define getMachineStateRegisterValueAndSuspendAllInterrupts \
    getOldIntEnabledStatusValueAndSuspendAllInterrupts
void resumeAllInterrupts(OldIntEnabledStatusValueType oldIntEnabledStatusValue);
