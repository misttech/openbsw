// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Port of `libs/bsw/asyncFreeRtos`: OpenBSW's async contexts on FreeRTOS.
//!
//! Each context is a FreeRTOS task whose priority and task number equal the context;
//! context 0 is the idle task and the context after the last one is the timer daemon. The
//! task control blocks and stacks are owned by the application's shim and reached through
//! `freertos_ffi`. A [`TaskContext`] runs the context's loop: wait for a task notification
//! for as many ticks as the next timeout allows, run the queued runnables (event bit 0),
//! then the expired timeouts (event bit 1). The idle context instead works off its
//! timeouts and runnables whenever the kernel's idle hook calls it. The
//! [`FreeRtosAdapter`] holds the contexts and is the platform binding the `openbsw_async`
//! functions reach.
//!
//! The order of everything here is the order of the C++ `TaskContext.h` and
//! `FreeRtosAdapter.h`, since it decides the order of the application's console lines.
//!
//! Not ported: `EventManager` and `FutureSupport`, which the reference application does
//! not use, and the per-task `TaskConfig` (`ASYNC_CONFIG_TASK_CONFIG` is off). A
//! `TaskInitializer` names a task and its function; the stack and control block the C++
//! initializer carries live in the shim, as kernel objects do.

#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

mod adapter;
mod context;
mod hook;
mod initializer;
mod lock;

pub use adapter::{FreeRtosAdapter, StackUsage, StartAppFunction};
pub use context::{Config, TaskContext, TaskFunction};
pub use hook::{ContextHook, enter_isr_group, leave_isr_group, set_context_hook};
pub use initializer::TaskInitializer;
pub use lock::{IrqRawLock, LockType, ModifiableLockType};

#[cfg(test)]
mod tests;
