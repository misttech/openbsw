// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.

#pragma once

namespace async
{
/**
 * A critical section that can be left and entered again before its scope ends.
 * Declared only: the RTOS integration defines it.
 */
class ModifiableLock final
{
public:
    ModifiableLock();
    ~ModifiableLock();
    ModifiableLock(ModifiableLock const&)            = delete;
    ModifiableLock& operator=(ModifiableLock const&) = delete;

    void unlock();
    void lock();
};

} // namespace async
