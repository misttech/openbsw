// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The critical section, ported from `async/Lock.h` and `async/ModifiableLock.h`:
//! interrupts are masked through PRIMASK and the previous state restored.

use openbsw_async::{ModifiableLock, RawLock, ScopedLock};

/// `getOldIntEnabledStatusValueAndSuspendAllInterrupts`/`resumeAllInterrupts`.
pub struct IrqRawLock;

impl RawLock for IrqRawLock {
    #[inline(always)]
    fn acquire() -> u32 {
        freertos_ffi::suspend_all_interrupts()
    }

    #[inline(always)]
    fn release(key: u32) {
        freertos_ffi::resume_all_interrupts(key);
    }
}

/// `async::LockType`: a critical section held for a scope.
pub type LockType = ScopedLock<IrqRawLock>;

/// `async::ModifiableLockType`: a critical section that can be released and retaken.
pub type ModifiableLockType = ModifiableLock<IrqRawLock>;
