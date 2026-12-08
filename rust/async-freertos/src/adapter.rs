// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The platform binding, ported from `async/FreeRtosAdapter.h` and `Async.cpp`.

use core::cell::Cell;
use core::ffi::CStr;

use openbsw_async::{Async, CONTEXT_INVALID, ContextType, Runnable, TimeUnit, Timeout};
use openbsw_util::cell::RacyCell;

use crate::context::TaskContext;
use crate::initializer::TaskInitializer;

/// The function the adapter calls once the async functions can safely be called.
pub type StartAppFunction = fn();

/// The stack usage of a task.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StackUsage {
    /// The size of the stack in bytes.
    pub stack_size: u32,
    /// The bytes of it the task has used at most.
    pub used_size: u32,
}

/// The interrupt bookkeeping of the adapter: `_higherPriorityTaskWoken`,
/// `_higherPriorityTaskWokenFlag` and `_nestedInterruptCount`, which are static members of
/// the one adapter type an application has.
pub(crate) mod isr {
    use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

    static NESTED_INTERRUPT_COUNT: AtomicU8 = AtomicU8::new(0);
    static HIGHER_PRIORITY_TASK_WOKEN_FLAG: AtomicBool = AtomicBool::new(false);
    /// `_higherPriorityTaskWoken != nullptr`.
    static ACTIVE: AtomicBool = AtomicBool::new(false);

    /// Whether an interrupt is being handled, so events must be set from it.
    pub(crate) fn is_active() -> bool {
        ACTIVE.load(Ordering::Relaxed)
    }

    /// A notification from the interrupt woke a task of higher priority.
    pub(crate) fn set_higher_priority_task_woken() {
        HIGHER_PRIORITY_TASK_WOKEN_FLAG.store(true, Ordering::Relaxed);
    }

    /// Notifies the system of an interrupt entry.
    pub(crate) fn enter_isr() {
        let _lock = crate::context::lock();
        NESTED_INTERRUPT_COUNT.store(
            NESTED_INTERRUPT_COUNT.load(Ordering::Relaxed).wrapping_add(1),
            Ordering::Relaxed,
        );
        ACTIVE.store(true, Ordering::Relaxed);
    }

    /// Notifies the system of an interrupt exit; yields if a task of higher priority woke.
    pub(crate) fn leave_isr() {
        if leave_isr_no_yield() {
            freertos_ffi::yield_from_isr();
        }
    }

    /// Exits the interrupt without yielding; returns whether a yield is required.
    pub(crate) fn leave_isr_no_yield() -> bool {
        let _lock = crate::context::lock();
        let count = NESTED_INTERRUPT_COUNT.load(Ordering::Relaxed).wrapping_sub(1);
        NESTED_INTERRUPT_COUNT.store(count, Ordering::Relaxed);
        if count == 0 {
            ACTIVE.store(false, Ordering::Relaxed);
            if HIGHER_PRIORITY_TASK_WOKEN_FLAG.load(Ordering::Relaxed) {
                HIGHER_PRIORITY_TASK_WOKEN_FLAG.store(false, Ordering::Relaxed);
                return true;
            }
        }
        false
    }
}

/// What the kernel's hooks reach of the running adapter.
trait RunningAdapter: Sync {
    fn running_hook(&self);
    fn call_idle_task_function(&self);
}

/// The adapter `run` was called on, for the kernel's hooks.
static ADAPTER: RacyCell<Option<&'static dyn RunningAdapter>> = RacyCell::new(None);

fn adapter() -> Option<&'static dyn RunningAdapter> {
    // SAFETY: `run` sets the adapter before it starts the scheduler; afterwards only reads.
    *unsafe { ADAPTER.get() }
}

/// The kernel is about to start scheduling (`asyncInitialized`, the kernel's
/// `FREERTOS_TASKS_C_ADDITIONS_INIT`); called by the shim.
#[unsafe(no_mangle)]
pub extern "C" fn rust_async_initialized() {
    if let Some(adapter) = adapter() {
        adapter.running_hook();
    }
}

/// The idle task has nothing else to do (`vApplicationIdleHook`); called by the shim.
#[unsafe(no_mangle)]
pub extern "C" fn rust_async_idle_hook() {
    if let Some(adapter) = adapter() {
        adapter.call_idle_task_function();
    }
}

/// The `N` contexts of the application as FreeRTOS tasks: the port of
/// `FreeRtosAdapter<Binding>` with `Binding::TASK_COUNT == N`. Context 0 is the idle task,
/// context `i` runs at FreeRTOS priority `i`, and context `N` is the timer daemon task,
/// which has a name and a stack but no [`TaskContext`].
pub struct FreeRtosAdapter<const N: usize> {
    contexts: &'static [TaskContext; N],
    initializers: &'static [TaskInitializer],
    start_app: Cell<Option<StartAppFunction>>,
    timer_task_name: Cell<Option<&'static CStr>>,
}

// SAFETY: the cells are written by `run`, before the scheduler starts; afterwards they are
// only read.
unsafe impl<const N: usize> Sync for FreeRtosAdapter<N> {}

impl<const N: usize> FreeRtosAdapter<N> {
    /// The number of contexts (`TASK_COUNT`).
    pub const TASK_COUNT: usize = N;
    /// The number of tasks in the system: the contexts and the timer task.
    pub const OS_TASK_COUNT: usize = N + 1;
    /// The idle context.
    pub const TASK_IDLE: ContextType = 0;
    /// The timer task.
    pub const TASK_TIMER: ContextType = N as ContextType;

    /// An adapter over `contexts`, setting up the tasks of `initializers`, which are
    /// listed in the order the C++ task objects are constructed.
    pub const fn new(
        contexts: &'static [TaskContext; N],
        initializers: &'static [TaskInitializer],
    ) -> Self {
        Self {
            contexts,
            initializers,
            start_app: Cell::new(None),
            timer_task_name: Cell::new(None),
        }
    }

    /// The context with index `idx`.
    pub fn context(&self, idx: ContextType) -> &'static TaskContext {
        &self.contexts[usize::from(idx)]
    }

    /// The name of the task `task_idx`: a context's, or the timer task's.
    pub fn get_task_name(&self, task_idx: usize) -> Option<&'static [u8]> {
        match self.contexts.get(task_idx) {
            Some(context) => context.name(),
            None => self.timer_task_name.get().map(CStr::to_bytes),
        }
    }

    /// The context whose task is running, `CONTEXT_INVALID` in an interrupt.
    pub fn get_current_task_context() -> ContextType {
        if isr::is_active() {
            return CONTEXT_INVALID;
        }
        freertos_ffi::current_task_number() as ContextType
    }

    /// Runs the adapter. All tasks are initialized and the scheduler is started. Once the
    /// async functions can safely be called, `start_app` is called.
    pub fn run(&'static self, start_app: StartAppFunction) {
        self.start_app.set(Some(start_app));
        // SAFETY: called during single-threaded startup, before the scheduler runs.
        unsafe { ADAPTER.set(Some(self)) };
        for context in self.contexts {
            context.init();
        }
        // `StaticRunnable::run`: the newest initializer first.
        for initializer in self.initializers.iter().rev() {
            self.init_task(initializer);
        }
        freertos_ffi::start_scheduler();
    }

    /// The stack usage of the task `task_idx`.
    pub fn get_stack_usage(&self, task_idx: usize) -> Option<StackUsage> {
        if task_idx < Self::OS_TASK_COUNT {
            let stack_size = freertos_ffi::task_stack_size(task_idx as u32);
            let unused_size = if task_idx == usize::from(Self::TASK_TIMER) {
                freertos_ffi::timer_task_stack_unused()
            } else {
                self.contexts[task_idx].unused_stack_size()
            };
            return Some(StackUsage {
                stack_size,
                used_size: stack_size.wrapping_sub(unused_size),
            });
        }
        None
    }

    /// Suspends the task of `context` such that the kernel no longer schedules it.
    pub fn suspend(&self, context: ContextType) {
        self.contexts[usize::from(context)].suspend();
    }

    /// Resumes the task of `context`.
    pub fn resume(&self, context: ContextType) {
        self.contexts[usize::from(context)].resume();
    }

    /// Notifies the system of an interrupt entry.
    pub fn enter_isr() {
        isr::enter_isr();
    }

    /// Notifies the system of an interrupt exit.
    pub fn leave_isr() {
        isr::leave_isr();
    }

    /// Exits the interrupt without yielding; returns whether a yield is required.
    pub fn leave_isr_no_yield() -> bool {
        isr::leave_isr_no_yield()
    }

    fn init_task(&'static self, initializer: &TaskInitializer) {
        let context = initializer.context;
        if context == Self::TASK_TIMER {
            self.timer_task_name.set(Some(initializer.name));
        } else {
            let task_context = &self.contexts[usize::from(context)];
            if context == Self::TASK_IDLE {
                task_context.init_task(
                    Self::TASK_IDLE,
                    initializer.name,
                    initializer.task_function,
                );
            } else {
                task_context.create_task(
                    context,
                    initializer.name,
                    u32::from(context),
                    initializer.task_function,
                );
            }
        }
    }
}

impl<const N: usize> RunningAdapter for FreeRtosAdapter<N> {
    fn running_hook(&self) {
        self.contexts[usize::from(Self::TASK_IDLE)].init_task_handle();
        if let Some(start_app) = self.start_app.get() {
            start_app();
        }
    }

    fn call_idle_task_function(&self) {
        self.contexts[usize::from(Self::TASK_IDLE)].call_task_function();
    }
}

impl<const N: usize> Async for FreeRtosAdapter<N> {
    fn execute(&self, context: ContextType, runnable: &'static dyn Runnable) {
        self.contexts[usize::from(context)].execute(runnable);
    }

    fn schedule(
        &self,
        context: ContextType,
        runnable: &'static dyn Runnable,
        timeout: &'static Timeout,
        delay: u32,
        unit: TimeUnit,
    ) {
        self.contexts[usize::from(context)].schedule(runnable, timeout, delay, unit);
    }

    fn schedule_at_fixed_rate(
        &self,
        context: ContextType,
        runnable: &'static dyn Runnable,
        timeout: &'static Timeout,
        period: u32,
        unit: TimeUnit,
    ) {
        self.contexts[usize::from(context)].schedule_at_fixed_rate(runnable, timeout, period, unit);
    }

    fn cancel(&self, timeout: &'static Timeout) {
        let _lock = crate::context::lock();
        let context = timeout.context();
        if context != CONTEXT_INVALID {
            timeout.set_context(CONTEXT_INVALID);
            self.contexts[usize::from(context)].cancel(timeout);
        }
    }

    fn current_context(&self) -> ContextType {
        Self::get_current_task_context()
    }

    fn task_name(&self, context: ContextType) -> &'static [u8] {
        self.get_task_name(usize::from(context)).unwrap_or(b"<undefined>")
    }
}
