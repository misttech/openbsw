// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! One async context on one FreeRTOS task, ported from `async/TaskContext.h`.

use core::cell::Cell;
use core::ffi::{CStr, c_void};

use openbsw_async::{
    CONTEXT_INVALID, ContextType, Dispatcher, EventDispatcher, EventHandler, EventMaskType,
    EventPolicy, Runnable, RunnableExecutor, TimeUnit, Timeout,
};
use openbsw_timer::Timer;

use crate::adapter::isr;
use crate::lock::LockType;

/// The number of events a context waits on: the runnable queue and the timer.
const EVENT_COUNT: usize = 2;
const RUNNABLE_EVENT: usize = 0;
const TIMER_EVENT: usize = 1;
const STOP_EVENT_MASK: EventMaskType = 1 << EVENT_COUNT;
const WAIT_EVENT_MASK: EventMaskType = (STOP_EVENT_MASK << 1) - 1;
const TIMER_EVENT_MASK: EventMaskType = 1 << TIMER_EVENT;

/// What a task runs: the C++ `TaskFunctionType`, which by default dispatches events.
pub type TaskFunction = fn(&'static TaskContext);

/// What the application's binding fixes for every context: the port of the `Binding`
/// template parameter's constants.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// The kernel's tick in microseconds (`ASYNC_CONFIG_TICK_IN_US`).
    pub tick_in_us: u32,
    /// How many ticks a task waits for an event while no timeout is set
    /// (`WAIT_EVENTS_TICK_COUNT`).
    pub wait_events_tick_count: u32,
}

/// The runnable queue, timer and event handling of one context.
///
/// A context is a `static` (its executor and timer policy link back to it); the
/// [`FreeRtosAdapter`](crate::FreeRtosAdapter) owns one per context.
pub struct TaskContext {
    dispatcher: EventDispatcher<EVENT_COUNT, LockType>,
    runnable_executor: RunnableExecutor<TaskContext, LockType, RUNNABLE_EVENT>,
    timer: Timer<LockType>,
    timer_event_policy: EventPolicy<TaskContext, TIMER_EVENT>,
    config: Config,
    task_function: Cell<Option<TaskFunction>>,
    has_task_handle: Cell<bool>,
    name: Cell<Option<&'static CStr>>,
    context: Cell<ContextType>,
}

// SAFETY: the cells are written while the adapter sets the tasks up, before the scheduler
// starts; afterwards they are only read.
unsafe impl Sync for TaskContext {}

impl TaskContext {
    /// A context, given its own `'static` address so that its executor and timer policy
    /// can signal it (the C++ members are constructed with `*this`).
    pub const fn new(this: &'static TaskContext, config: Config) -> Self {
        Self {
            dispatcher: EventDispatcher::new(),
            runnable_executor: RunnableExecutor::new(this),
            timer: Timer::new(),
            timer_event_policy: EventPolicy::new(this),
            config,
            task_function: Cell::new(None),
            has_task_handle: Cell::new(false),
            name: Cell::new(None),
            context: Cell::new(CONTEXT_INVALID),
        }
    }

    /// Install the event handlers: the body of the C++ constructor.
    pub fn init(&'static self) {
        self.timer_event_policy.set_event_handler(self);
        self.runnable_executor.init();
    }

    /// Set up the idle context: the kernel creates the idle task itself.
    pub fn init_task(
        &self,
        context: ContextType,
        name: &'static CStr,
        task_function: Option<TaskFunction>,
    ) {
        self.context.set(context);
        self.name.set(Some(name));
        self.task_function.set(Some(task_function.unwrap_or(Self::default_idle_function)));
    }

    /// Take the handle of the task the kernel created for this (idle) context.
    pub fn init_task_handle(&self) {
        freertos_ffi::task_init_idle_handle();
        self.has_task_handle.set(true);
    }

    /// Create the task of `context` with `xTaskCreateStatic`; the stack and control block
    /// live in the shim.
    pub fn create_task(
        &'static self,
        context: ContextType,
        name: &'static CStr,
        priority: u32,
        task_function: Option<TaskFunction>,
    ) {
        self.context.set(context);
        self.name.set(Some(name));
        self.task_function.set(Some(task_function.unwrap_or(Self::default_task_function)));
        freertos_ffi::task_create(
            u32::from(context),
            name,
            priority,
            Self::static_task_function,
            core::ptr::from_ref(self).cast_mut().cast::<c_void>(),
        );
        self.has_task_handle.set(true);
    }

    /// The task's name, if it was set up.
    pub fn name(&self) -> Option<&'static [u8]> {
        self.name.get().map(CStr::to_bytes)
    }

    /// The stack bytes the task never used.
    pub fn unused_stack_size(&self) -> u32 {
        freertos_ffi::task_stack_unused(u32::from(self.context.get()))
    }

    /// Queue `runnable` for execution.
    pub fn execute(&self, runnable: &'static dyn Runnable) {
        self.runnable_executor.enqueue(runnable);
    }

    /// Run `runnable` once after `delay` units, unless `timeout` is already set.
    pub fn schedule(
        &self,
        runnable: &'static dyn Runnable,
        timeout: &'static Timeout,
        delay: u32,
        unit: TimeUnit,
    ) {
        if !self.timer.is_active(timeout) {
            timeout.set_runnable(Some(runnable));
            timeout.set_context(self.context.get());
            if self.timer.set(
                timeout,
                delay.wrapping_mul(unit.microseconds()),
                freertos_ffi::system_time_us_32bit(),
            ) {
                self.timer_event_policy.set_event();
            }
        }
    }

    /// Run `runnable` every `period` units, unless `timeout` is already set.
    pub fn schedule_at_fixed_rate(
        &self,
        runnable: &'static dyn Runnable,
        timeout: &'static Timeout,
        period: u32,
        unit: TimeUnit,
    ) {
        if !self.timer.is_active(timeout) {
            timeout.set_runnable(Some(runnable));
            timeout.set_context(self.context.get());
            if self.timer.set_cyclic(
                timeout,
                period.wrapping_mul(unit.microseconds()),
                freertos_ffi::system_time_us_32bit(),
            ) {
                self.timer_event_policy.set_event();
            }
        }
    }

    /// Cancel `timeout`.
    pub fn cancel(&self, timeout: &Timeout) {
        self.timer.cancel(timeout);
    }

    /// Suspend the task such that the kernel no longer schedules it.
    pub fn suspend(&self) {
        if self.has_task_handle.get() {
            freertos_ffi::task_suspend(u32::from(self.context.get()));
        }
    }

    /// Resume the task.
    pub fn resume(&self) {
        if self.has_task_handle.get() {
            freertos_ffi::task_resume(u32::from(self.context.get()));
        }
    }

    /// Calls the task's assigned function.
    pub fn call_task_function(&'static self) {
        if let Some(function) = self.task_function.get() {
            function(self);
        }
    }

    /// Dispatches events for processing within this context, until the stop event arrives.
    pub fn dispatch(&self) {
        let mut event_mask: EventMaskType = 0;
        while (event_mask & STOP_EVENT_MASK) == 0 {
            event_mask = self.wait_events();
            self.dispatcher.handle_events(event_mask);
        }
    }

    /// Stops event dispatching.
    pub fn stop_dispatch(&self) {
        self.set_events(STOP_EVENT_MASK);
    }

    /// Dispatches events while there is work: expired timeouts first, then whatever
    /// events are pending, until none is.
    pub fn dispatch_while_work(&self) {
        loop {
            self.handle_timeout();
            let event_mask = self.peek_events();
            if event_mask != 0 {
                self.dispatcher.handle_events(event_mask);
            } else {
                break;
            }
        }
    }

    /// The default function of a task: dispatch until stopped.
    pub fn default_task_function(task_context: &'static TaskContext) {
        task_context.dispatch();
    }

    /// The default function of the idle task: work off what is pending.
    pub fn default_idle_function(task_context: &'static TaskContext) {
        task_context.dispatch_while_work();
    }

    /// Wait for a notification for as many ticks as the next timeout allows; without a
    /// notification the timer event is due if a timeout was set.
    fn wait_events(&self) -> EventMaskType {
        let mut ticks = self.config.wait_events_tick_count;
        let next_delta = self.timer.get_next_delta(freertos_ffi::system_time_us_32bit());
        if let Some(next_delta) = next_delta {
            let tick_in_us = self.config.tick_in_us;
            ticks = next_delta.wrapping_add(tick_in_us - 1) / tick_in_us;
        }
        match freertos_ffi::task_notify_wait(WAIT_EVENT_MASK, ticks) {
            Some(event_mask) => event_mask,
            None if next_delta.is_some() => TIMER_EVENT_MASK,
            None => 0,
        }
    }

    fn peek_events(&self) -> EventMaskType {
        freertos_ffi::task_notify_wait(WAIT_EVENT_MASK, 0).unwrap_or(0)
    }

    /// Run every expired timeout.
    fn handle_timeout(&self) {
        while self.timer.process_next_timeout(freertos_ffi::system_time_us_32bit()) {}
    }

    extern "C" fn static_task_function(param: *mut c_void) {
        // SAFETY: the kernel passes back the pointer `create_task` gave it, which is the
        // address of a `'static` TaskContext.
        let task_context: &'static TaskContext = unsafe { &*param.cast_const().cast() };
        task_context.call_task_function();
    }
}

impl Dispatcher for TaskContext {
    fn set_event_handler(&self, event: usize, handler: &'static dyn EventHandler) {
        self.dispatcher.set_event_handler(event, handler);
    }

    fn remove_event_handler(&self, event: usize) {
        self.dispatcher.remove_event_handler(event);
    }

    /// Notify the task: from an interrupt (between `enter_isr` and `leave_isr`) with the
    /// interrupt-safe call, remembering whether a task of higher priority woke.
    fn set_events(&self, mask: EventMaskType) {
        let context = u32::from(self.context.get());
        if isr::is_active() {
            if freertos_ffi::task_notify_from_isr(context, mask) {
                isr::set_higher_priority_task_woken();
            }
        } else {
            freertos_ffi::task_notify(context, mask);
        }
    }
}

/// The timer event's handler.
impl EventHandler for TaskContext {
    fn handle_event(&self) {
        self.handle_timeout();
    }
}

/// Lets the adapter take the lock type without naming it.
pub(crate) fn lock() -> LockType {
    <LockType as openbsw_timer::Lock>::lock()
}
