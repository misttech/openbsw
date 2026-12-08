// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The hooks the kernel's trace macros and the interrupt handlers call, ported from
//! `async/Hook.h`, `Hook.cpp` and `async/StaticContextHook.h`.
//!
//! `FreeRTOSConfig.h` makes the kernel call `asyncEnterTask`/`asyncLeaveTask` on every
//! context switch; the shim defines them and forwards to the `rust_async_*` functions
//! here, which forward to the installed [`ContextHook`] (the runtime monitor). Interrupt
//! handlers written in Rust bracket their work with [`enter_isr_group`] and
//! [`leave_isr_group`].

use openbsw_util::cell::RacyCell;

use crate::adapter::isr;

/// What the hooks report to: the port of `StaticContextHook<RuntimeMonitor>`.
pub trait ContextHook: Sync {
    /// The task `task_idx` was switched in.
    fn enter_task(&self, task_idx: usize);
    /// The task `task_idx` was switched out.
    fn leave_task(&self, task_idx: usize);
    /// An interrupt of `isr_group_idx` began.
    fn enter_isr_group(&self, isr_group_idx: usize);
    /// An interrupt of `isr_group_idx` ended.
    fn leave_isr_group(&self, isr_group_idx: usize);
}

static HOOK: RacyCell<Option<&'static dyn ContextHook>> = RacyCell::new(None);

/// Install the context hook. Call during startup, before the scheduler runs.
pub fn set_context_hook(hook: &'static dyn ContextHook) {
    // SAFETY: called during single-threaded startup, before any hook fires.
    unsafe { HOOK.set(Some(hook)) };
}

fn hook() -> Option<&'static dyn ContextHook> {
    // SAFETY: `set_context_hook` runs before the scheduler starts; afterwards only reads.
    *unsafe { HOOK.get() }
}

/// A task was switched in (`asyncEnterTask`); called by the shim with the task number.
#[unsafe(no_mangle)]
pub extern "C" fn rust_async_enter_task(task_idx: usize) {
    if let Some(hook) = hook() {
        hook.enter_task(task_idx);
    }
}

/// A task was switched out (`asyncLeaveTask`).
#[unsafe(no_mangle)]
pub extern "C" fn rust_async_leave_task(task_idx: usize) {
    if let Some(hook) = hook() {
        hook.leave_task(task_idx);
    }
}

/// An interrupt of a group began (`asyncEnterIsrGroup`): from here on events are set with
/// the kernel's interrupt-safe calls.
pub fn enter_isr_group(isr_group_idx: usize) {
    isr::enter_isr();
    if let Some(hook) = hook() {
        hook.enter_isr_group(isr_group_idx);
    }
}

/// An interrupt of a group ended (`asyncLeaveIsrGroup`): yields if the interrupt woke a
/// task of higher priority.
pub fn leave_isr_group(isr_group_idx: usize) {
    if let Some(hook) = hook() {
        hook.leave_isr_group(isr_group_idx);
    }
    isr::leave_isr();
}
