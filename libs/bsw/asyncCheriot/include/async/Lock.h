// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.

#pragma once

namespace async
{
/**
 * A scoped critical section. Declared only: the RTOS integration defines it.
 */
class Lock
{
public:
    Lock();
    ~Lock();
    Lock(Lock const&)            = delete;
    Lock& operator=(Lock const&) = delete;
};

} // namespace async
