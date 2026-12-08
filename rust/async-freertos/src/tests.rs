// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The adapter on the host, ported from `asyncFreeRtos/test/src/async`: FreeRTOS is a
//! recording `Hooks` implementation, and the tests drive the task loop by scripting what
//! each `xTaskNotifyWait` returns.
//!
//! `TaskInitializerTest`'s stack slicing and `testMinStackSize` have no counterpart: the
//! stacks are C objects of the shim. `FutureSupportTest` and `taskConfigUserDefined`
//! cover parts that are not ported.

extern crate std;

use core::ffi::{CStr, c_void};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::vec::Vec;

use freertos_ffi::TaskEntry;
use freertos_ffi::host::Hooks;
use openbsw_async::{Async, CONTEXT_INVALID, QueueNode, Runnable, TimeUnit, Timeout};

use crate::adapter::{rust_async_idle_hook, rust_async_initialized};
use crate::hook::{
    ContextHook, enter_isr_group, leave_isr_group, rust_async_enter_task, rust_async_leave_task,
    set_context_hook,
};
use crate::{Config, FreeRtosAdapter, StackUsage, TaskContext, TaskInitializer};

/// The hooks are process-wide, so the tests run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

#[derive(Debug, PartialEq, Eq, Clone)]
enum Call {
    TaskCreate(u32, &'static CStr, u32),
    InitIdleHandle,
    Notify(u32, u32),
    NotifyFromIsr(u32, u32),
    NotifyWait(u32, u32),
    Suspend(u32),
    Resume(u32),
    StartScheduler,
    YieldFromIsr,
}

/// What a scripted `xTaskNotifyWait` does: returns a value or times out, optionally after
/// advancing the clock or stopping the dispatch of a context.
#[derive(Clone, Copy)]
struct Wait {
    result: Option<u32>,
    now_us: Option<u32>,
    stop: Option<&'static TaskContext>,
}

impl Wait {
    const fn notified(value: u32) -> Self {
        Self { result: Some(value), now_us: None, stop: None }
    }
    const fn timeout() -> Self {
        Self { result: None, now_us: None, stop: None }
    }
    const fn at(mut self, now_us: u32) -> Self {
        self.now_us = Some(now_us);
        self
    }
    /// `StopDispatch(&cut)`: the stop event is set while the task waits, and the wait
    /// returns it.
    const fn stopping(context: &'static TaskContext) -> Self {
        Self { result: None, now_us: None, stop: Some(context) }
    }
}

/// FreeRTOS as the tests see it.
struct FreeRtos {
    calls: Mutex<Vec<Call>>,
    waits: Mutex<VecDeque<Wait>>,
    entries: Mutex<Vec<(u32, TaskEntry, usize)>>,
    now_us: AtomicU32,
    task_number: AtomicU32,
    woken: AtomicBool,
}

static FREERTOS: FreeRtos = FreeRtos {
    calls: Mutex::new(Vec::new()),
    waits: Mutex::new(VecDeque::new()),
    entries: Mutex::new(Vec::new()),
    now_us: AtomicU32::new(0),
    task_number: AtomicU32::new(0),
    woken: AtomicBool::new(false),
};

impl FreeRtos {
    fn record(&self, call: Call) {
        self.calls.lock().unwrap().push(call);
    }

    fn take(&self) -> Vec<Call> {
        core::mem::take(&mut *self.calls.lock().unwrap())
    }

    /// Start a test: install the hooks and forget the previous test.
    fn start() -> std::sync::MutexGuard<'static, ()> {
        let guard = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        freertos_ffi::host::install(&FREERTOS);
        FREERTOS.take();
        FREERTOS.waits.lock().unwrap().clear();
        FREERTOS.entries.lock().unwrap().clear();
        FREERTOS.now_us.store(100_000, Ordering::Relaxed);
        FREERTOS.task_number.store(0, Ordering::Relaxed);
        FREERTOS.woken.store(false, Ordering::Relaxed);
        guard
    }

    fn script(&self, waits: &[Wait]) {
        self.waits.lock().unwrap().extend(waits.iter().copied());
    }

    /// Run the task function the kernel was given for `context`.
    fn run_task(&self, context: u32) {
        let (_, entry, arg) = *self
            .entries
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(c, ..)| *c == context)
            .expect("the task was created");
        entry(arg as *mut c_void);
    }
}

impl Hooks for FreeRtos {
    fn task_create(
        &self,
        context: u32,
        name: &'static CStr,
        priority: u32,
        entry: TaskEntry,
        arg: *mut c_void,
    ) {
        self.entries.lock().unwrap().push((context, entry, arg as usize));
        self.record(Call::TaskCreate(context, name, priority));
    }
    fn task_init_idle_handle(&self) {
        self.record(Call::InitIdleHandle);
    }
    fn task_stack_size(&self, context: u32) -> u32 {
        1024 * (context + 1)
    }
    fn task_stack_unused(&self, context: u32) -> u32 {
        100 * (context + 1)
    }
    fn timer_task_stack_unused(&self) -> u32 {
        7
    }
    fn task_notify(&self, context: u32, mask: u32) {
        self.record(Call::Notify(context, mask));
    }
    fn task_notify_from_isr(&self, context: u32, mask: u32) -> bool {
        self.record(Call::NotifyFromIsr(context, mask));
        self.woken.load(Ordering::Relaxed)
    }
    fn task_notify_wait(&self, clear_on_exit: u32, ticks: u32) -> Option<u32> {
        self.record(Call::NotifyWait(clear_on_exit, ticks));
        let wait =
            self.waits.lock().unwrap().pop_front().expect("the task waits with nothing scripted");
        if let Some(now_us) = wait.now_us {
            self.now_us.store(now_us, Ordering::Relaxed);
        }
        if let Some(context) = wait.stop {
            context.stop_dispatch();
            return Some(STOP_EVENT);
        }
        wait.result
    }
    fn current_task_number(&self) -> u32 {
        self.task_number.load(Ordering::Relaxed)
    }
    fn task_suspend(&self, context: u32) {
        self.record(Call::Suspend(context));
    }
    fn task_resume(&self, context: u32) {
        self.record(Call::Resume(context));
    }
    fn start_scheduler(&self) {
        self.record(Call::StartScheduler);
    }
    fn yield_from_isr(&self) {
        self.record(Call::YieldFromIsr);
    }
    fn system_time_us_32bit(&self) -> u32 {
        self.now_us.load(Ordering::Relaxed)
    }
}

/// Counts its executions.
struct Counter {
    count: AtomicUsize,
    node: QueueNode<dyn Runnable>,
}

impl Counter {
    const fn new() -> Self {
        Self { count: AtomicUsize::new(0), node: QueueNode::new() }
    }

    fn take(&self) -> usize {
        self.count.swap(0, Ordering::Relaxed)
    }
}

impl Runnable for Counter {
    fn execute(&self) {
        self.count.fetch_add(1, Ordering::Relaxed);
    }
    fn node(&self) -> &QueueNode<dyn Runnable> {
        &self.node
    }
}

const RUNNABLE_EVENT: u32 = 1 << 0;
const TIMER_EVENT: u32 = 1 << 1;
const STOP_EVENT: u32 = 1 << 2;
const WAIT_MASK: u32 = 0b111;
/// The test binding: a tick of 100 us, and 37 ticks of waiting without a timeout.
const CONFIG: Config = Config { tick_in_us: 100, wait_events_tick_count: 37 };
const WAIT_TICKS: u32 = 37;

static CONTEXTS: [TaskContext; 3] = [
    TaskContext::new(&CONTEXTS[0], CONFIG),
    TaskContext::new(&CONTEXTS[1], CONFIG),
    TaskContext::new(&CONTEXTS[2], CONFIG),
];
static CUSTOM_CALLS: AtomicUsize = AtomicUsize::new(0);
fn custom_task_function(_context: &'static TaskContext) {
    CUSTOM_CALLS.fetch_add(1, Ordering::Relaxed);
}
// In construction order: the adapter sets them up last to first.
static INITIALIZERS: [TaskInitializer; 4] = [
    TaskInitializer::new(3, c"timer"),
    TaskInitializer::new(0, c"idle"),
    TaskInitializer::new(1, c"test"),
    TaskInitializer::with_function(2, c"test2", custom_task_function),
];
static ADAPTER: FreeRtosAdapter<3> = FreeRtosAdapter::new(&CONTEXTS, &INITIALIZERS);
static RUNNABLE1: Counter = Counter::new();
static RUNNABLE2: Counter = Counter::new();
static TIMEOUT1: Timeout = Timeout::new();
static TIMEOUT2: Timeout = Timeout::new();
static APP_STARTS: AtomicUsize = AtomicUsize::new(0);

fn start_app() {
    APP_STARTS.fetch_add(1, Ordering::Relaxed);
}

/// Run the adapter and forget the calls of the setup.
fn run_adapter() {
    ADAPTER.run(start_app);
    FREERTOS.take();
}

// FreeRtosAdapterTest.testCreateTask, testRun, TaskInitializerTest.testIdleTask,
// testTimerTask, testTask: the tasks are created newest first with their context as
// priority, the idle and timer tasks are left to the kernel, and the scheduler starts.
#[test]
fn test_create_task() {
    let _serial = FreeRtos::start();
    ADAPTER.run(start_app);
    assert_eq!(
        FREERTOS.take(),
        [Call::TaskCreate(2, c"test2", 2), Call::TaskCreate(1, c"test", 1), Call::StartScheduler]
    );
    assert_eq!(ADAPTER.get_task_name(0), Some(&b"idle"[..]));
    assert_eq!(ADAPTER.get_task_name(1), Some(&b"test"[..]));
    assert_eq!(ADAPTER.get_task_name(2), Some(&b"test2"[..]));
    assert_eq!(ADAPTER.get_task_name(3), Some(&b"timer"[..]));
    assert_eq!(ADAPTER.task_name(2), b"test2");
    // A task with a user defined function runs it instead of dispatching.
    CUSTOM_CALLS.store(0, Ordering::Relaxed);
    FREERTOS.run_task(2);
    assert_eq!(CUSTOM_CALLS.load(Ordering::Relaxed), 1);
}

// AsyncTest.testInitIdleTask: the kernel's start hook takes the idle task's handle and
// starts the application; the idle hook then runs the idle context.
#[test]
fn test_init_idle_task() {
    let _serial = FreeRtos::start();
    run_adapter();
    APP_STARTS.store(0, Ordering::Relaxed);
    rust_async_initialized();
    assert_eq!(APP_STARTS.load(Ordering::Relaxed), 1);
    assert_eq!(FREERTOS.take(), [Call::InitIdleHandle]);
    // Nothing pending: one peek.
    FREERTOS.script(&[Wait::timeout()]);
    rust_async_idle_hook();
    assert_eq!(FREERTOS.take(), [Call::NotifyWait(WAIT_MASK, 0)]);
}

// FreeRtosAdapterTest.testStackUsage.
#[test]
fn test_stack_usage() {
    let _serial = FreeRtos::start();
    run_adapter();
    assert_eq!(ADAPTER.get_stack_usage(1), Some(StackUsage { stack_size: 2048, used_size: 1848 }));
    assert_eq!(ADAPTER.get_stack_usage(0), Some(StackUsage { stack_size: 1024, used_size: 924 }));
    // The timer task's unused stack is the timer daemon's.
    assert_eq!(ADAPTER.get_stack_usage(3), Some(StackUsage { stack_size: 4096, used_size: 4089 }));
    assert_eq!(ADAPTER.get_stack_usage(4), None);
}

// FreeRtosAdapterTest.testInterruptScope.
#[test]
fn test_interrupt_scope() {
    let _serial = FreeRtos::start();
    run_adapter();
    FREERTOS.task_number.store(2, Ordering::Relaxed);
    assert_eq!(ADAPTER.current_context(), 2);
    FreeRtosAdapter::<3>::enter_isr();
    {
        // A nested interrupt wakes a task of higher priority.
        FreeRtosAdapter::<3>::enter_isr();
        assert_eq!(ADAPTER.current_context(), CONTEXT_INVALID);
        FREERTOS.woken.store(true, Ordering::Relaxed);
        ADAPTER.execute(1, &RUNNABLE1);
        FreeRtosAdapter::<3>::leave_isr();
    }
    // The flag is retained, and the yield comes with the outermost interrupt's exit.
    assert_eq!(FREERTOS.take(), [Call::NotifyFromIsr(1, RUNNABLE_EVENT)]);
    FreeRtosAdapter::<3>::leave_isr();
    assert_eq!(FREERTOS.take(), [Call::YieldFromIsr]);
    // An interrupt that wakes nothing does not yield.
    FreeRtosAdapter::<3>::enter_isr();
    FreeRtosAdapter::<3>::leave_isr();
    assert_eq!(FREERTOS.take(), []);
    assert_eq!(ADAPTER.current_context(), 2);
    FREERTOS.script(&[Wait::notified(RUNNABLE_EVENT), Wait::stopping(&CONTEXTS[1])]);
    CONTEXTS[1].dispatch();
    RUNNABLE1.take();
}

// FreeRtosAdapterTest.testInterruptScopeNoYield.
#[test]
fn test_interrupt_scope_no_yield() {
    let _serial = FreeRtos::start();
    run_adapter();
    FreeRtosAdapter::<3>::enter_isr();
    FreeRtosAdapter::<3>::enter_isr();
    FREERTOS.woken.store(true, Ordering::Relaxed);
    ADAPTER.execute(1, &RUNNABLE1);
    assert!(!FreeRtosAdapter::<3>::leave_isr_no_yield());
    // The caller is told to yield, and the flag is reset.
    assert!(FreeRtosAdapter::<3>::leave_isr_no_yield());
    FreeRtosAdapter::<3>::enter_isr();
    assert!(!FreeRtosAdapter::<3>::leave_isr_no_yield());
    assert_eq!(FREERTOS.take(), [Call::NotifyFromIsr(1, RUNNABLE_EVENT)]);
    FREERTOS.script(&[Wait::notified(RUNNABLE_EVENT), Wait::stopping(&CONTEXTS[1])]);
    CONTEXTS[1].dispatch();
    RUNNABLE1.take();
}

// TaskContextTest.testCreateAndRunTask: the default function waits for events until the
// stop event arrives.
#[test]
fn test_create_and_run_task() {
    let _serial = FreeRtos::start();
    run_adapter();
    FREERTOS.script(&[Wait::timeout(), Wait::stopping(&CONTEXTS[1])]);
    FREERTOS.run_task(1);
    assert_eq!(
        FREERTOS.take(),
        [
            Call::NotifyWait(WAIT_MASK, WAIT_TICKS),
            Call::NotifyWait(WAIT_MASK, WAIT_TICKS),
            Call::Notify(1, STOP_EVENT),
        ]
    );
}

// TaskContextTest.testExecute, FreeRtosAdapterTest.testExecuteAndScheduleCalls,
// AsyncTest.testExecuteAndScheduleCalls: from a task and from an interrupt.
#[test]
fn test_execute() {
    let _serial = FreeRtos::start();
    run_adapter();
    openbsw_async::set_binding(&ADAPTER);
    openbsw_async::execute(1, &RUNNABLE1);
    assert_eq!(FREERTOS.take(), [Call::Notify(1, RUNNABLE_EVENT)]);
    assert_eq!(RUNNABLE1.take(), 0);
    FREERTOS.script(&[Wait::notified(RUNNABLE_EVENT), Wait::stopping(&CONTEXTS[1])]);
    FREERTOS.run_task(1);
    assert_eq!(RUNNABLE1.take(), 1);

    FreeRtosAdapter::<3>::enter_isr();
    ADAPTER.execute(1, &RUNNABLE1);
    FreeRtosAdapter::<3>::leave_isr();
    assert_eq!(
        FREERTOS.take()[3..],
        [Call::NotifyFromIsr(1, RUNNABLE_EVENT)],
        "after the two waits and the stop notification of the first part"
    );
    FREERTOS.script(&[Wait::notified(RUNNABLE_EVENT), Wait::stopping(&CONTEXTS[1])]);
    FREERTOS.run_task(1);
    assert_eq!(RUNNABLE1.take(), 1);
}

// TaskContextTest.testSchedule.
#[test]
fn test_schedule() {
    let _serial = FreeRtos::start();
    run_adapter();
    // Schedule the first timer: the task is notified.
    ADAPTER.schedule(1, &RUNNABLE1, &TIMEOUT1, 150, TimeUnit::Milliseconds);
    assert_eq!(FREERTOS.take(), [Call::Notify(1, TIMER_EVENT)]);
    // Scheduling again shouldn't cause trouble.
    ADAPTER.schedule(1, &RUNNABLE1, &TIMEOUT1, 300, TimeUnit::Milliseconds);
    // A second timer that elapses later, and its cancellation, notify nothing.
    ADAPTER.schedule(1, &RUNNABLE2, &TIMEOUT2, 151, TimeUnit::Milliseconds);
    ADAPTER.cancel(&TIMEOUT2);
    assert_eq!(TIMEOUT2.context(), CONTEXT_INVALID);
    assert_eq!(FREERTOS.take(), []);
    // An active timer leads to a different wait: 150 ms of 100 us ticks.
    FREERTOS.script(&[Wait::notified(TIMER_EVENT), Wait::stopping(&CONTEXTS[1])]);
    FREERTOS.run_task(1);
    assert_eq!(
        FREERTOS.take(),
        [
            Call::NotifyWait(WAIT_MASK, 1500),
            Call::NotifyWait(WAIT_MASK, 1500),
            Call::Notify(1, STOP_EVENT)
        ]
    );
    assert_eq!(RUNNABLE1.take(), 0);
    // Some time has elapsed and the wait returns a bit too early, which leads to another
    // wait for the rest; the timer then elapses after the second one.
    FREERTOS.now_us.store(249_000, Ordering::Relaxed);
    FREERTOS.script(&[Wait::timeout().at(250_000), Wait::stopping(&CONTEXTS[1])]);
    FREERTOS.run_task(1);
    assert_eq!(RUNNABLE1.take(), 1);
    assert_eq!(RUNNABLE2.take(), 0);
    assert_eq!(
        FREERTOS.take(),
        [
            Call::NotifyWait(WAIT_MASK, 10),
            Call::NotifyWait(WAIT_MASK, WAIT_TICKS),
            Call::Notify(1, STOP_EVENT)
        ]
    );
}

// TaskContextTest.testScheduleAtFixedRate.
#[test]
fn test_schedule_at_fixed_rate() {
    let _serial = FreeRtos::start();
    run_adapter();
    ADAPTER.schedule_at_fixed_rate(1, &RUNNABLE1, &TIMEOUT1, 10, TimeUnit::Milliseconds);
    assert_eq!(FREERTOS.take(), [Call::Notify(1, TIMER_EVENT)]);
    // Scheduling again is ignored.
    ADAPTER.schedule_at_fixed_rate(1, &RUNNABLE1, &TIMEOUT1, 20, TimeUnit::Milliseconds);
    // The first period elapses 300 us late: the next one still ends at 120 ms.
    FREERTOS.script(&[
        Wait::timeout().at(110_300),
        Wait::timeout().at(120_000),
        Wait::stopping(&CONTEXTS[1]),
    ]);
    FREERTOS.run_task(1);
    assert_eq!(RUNNABLE1.take(), 2);
    assert_eq!(
        FREERTOS.take(),
        [
            Call::NotifyWait(WAIT_MASK, 100),
            Call::NotifyWait(WAIT_MASK, 97),
            Call::NotifyWait(WAIT_MASK, 100),
            Call::Notify(1, STOP_EVENT)
        ]
    );
    // A cancelled timeout no longer runs, and cancelling again is harmless.
    assert_eq!(TIMEOUT1.context(), 1);
    ADAPTER.cancel(&TIMEOUT1);
    assert_eq!(TIMEOUT1.context(), CONTEXT_INVALID);
    FREERTOS.now_us.store(130_000, Ordering::Relaxed);
    FREERTOS.script(&[Wait::stopping(&CONTEXTS[1])]);
    FREERTOS.run_task(1);
    assert_eq!(RUNNABLE1.take(), 0);
    assert_eq!(FREERTOS.take()[0], Call::NotifyWait(WAIT_MASK, WAIT_TICKS));
    ADAPTER.cancel(&TIMEOUT1);
}

// TaskContextTest.testScheduleAtFixedRateMultipleTimers.
#[test]
fn test_schedule_at_fixed_rate_multiple_timers() {
    let _serial = FreeRtos::start();
    run_adapter();
    ADAPTER.schedule_at_fixed_rate(1, &RUNNABLE1, &TIMEOUT1, 10, TimeUnit::Milliseconds);
    ADAPTER.schedule_at_fixed_rate(1, &RUNNABLE2, &TIMEOUT2, 15, TimeUnit::Milliseconds);
    // Only the first one is the new head of the timer list.
    assert_eq!(FREERTOS.take(), [Call::Notify(1, TIMER_EVENT)]);
    FREERTOS.script(&[
        Wait::timeout().at(110_000),
        Wait::timeout().at(115_000),
        Wait::timeout().at(120_000),
        Wait::stopping(&CONTEXTS[1]),
    ]);
    FREERTOS.run_task(1);
    assert_eq!(RUNNABLE1.take(), 2);
    assert_eq!(RUNNABLE2.take(), 1);
    assert_eq!(
        FREERTOS.take()[..4],
        [
            Call::NotifyWait(WAIT_MASK, 100),
            Call::NotifyWait(WAIT_MASK, 50),
            Call::NotifyWait(WAIT_MASK, 50),
            Call::NotifyWait(WAIT_MASK, 100),
        ]
    );
    ADAPTER.cancel(&TIMEOUT1);
    ADAPTER.cancel(&TIMEOUT2);
}

// TaskContextTest.testDispatchWhileWork: the idle function runs the expired timeouts,
// then the pending events, until a peek finds none.
#[test]
fn test_dispatch_while_work() {
    let _serial = FreeRtos::start();
    run_adapter();
    ADAPTER.execute(0, &RUNNABLE1);
    ADAPTER.schedule(0, &RUNNABLE2, &TIMEOUT2, 1, TimeUnit::Milliseconds);
    assert_eq!(FREERTOS.take(), [Call::Notify(0, RUNNABLE_EVENT), Call::Notify(0, TIMER_EVENT)]);
    // Nothing expired yet: the peek delivers both events, and the next one nothing.
    FREERTOS.script(&[Wait::notified(RUNNABLE_EVENT | TIMER_EVENT), Wait::timeout()]);
    rust_async_idle_hook();
    assert_eq!(RUNNABLE1.take(), 1);
    assert_eq!(RUNNABLE2.take(), 0);
    assert_eq!(FREERTOS.take(), [Call::NotifyWait(WAIT_MASK, 0), Call::NotifyWait(WAIT_MASK, 0)]);
    // The timeout is due: it runs before the peek, without any event.
    FREERTOS.now_us.store(101_000, Ordering::Relaxed);
    FREERTOS.script(&[Wait::timeout()]);
    rust_async_idle_hook();
    assert_eq!(RUNNABLE2.take(), 1);
    assert_eq!(FREERTOS.take(), [Call::NotifyWait(WAIT_MASK, 0)]);
}

// TaskContextTest.testGetUnusedStackSize.
#[test]
fn test_get_unused_stack_size() {
    let _serial = FreeRtos::start();
    run_adapter();
    assert_eq!(CONTEXTS[1].unused_stack_size(), 200);
}

// AsyncTest.testSuspendResume.
#[test]
fn test_suspend_resume() {
    let _serial = FreeRtos::start();
    run_adapter();
    ADAPTER.suspend(1);
    ADAPTER.resume(1);
    assert_eq!(FREERTOS.take(), [Call::Suspend(1), Call::Resume(1)]);
}

struct HookRecorder(Mutex<Vec<(&'static str, usize)>>);

impl ContextHook for HookRecorder {
    fn enter_task(&self, task_idx: usize) {
        self.0.lock().unwrap().push(("enter_task", task_idx));
    }
    fn leave_task(&self, task_idx: usize) {
        self.0.lock().unwrap().push(("leave_task", task_idx));
    }
    fn enter_isr_group(&self, isr_group_idx: usize) {
        self.0.lock().unwrap().push(("enter_isr", isr_group_idx));
    }
    fn leave_isr_group(&self, isr_group_idx: usize) {
        self.0.lock().unwrap().push(("leave_isr", isr_group_idx));
    }
}

static HOOK_RECORDER: HookRecorder = HookRecorder(Mutex::new(Vec::new()));

// AsyncTest.testHooks: the hooks reach the context hook, and an interrupt group brackets
// an interrupt scope.
#[test]
fn test_hooks() {
    let _serial = FreeRtos::start();
    run_adapter();
    set_context_hook(&HOOK_RECORDER);
    rust_async_enter_task(1);
    rust_async_leave_task(1);
    enter_isr_group(2);
    assert_eq!(ADAPTER.current_context(), CONTEXT_INVALID);
    leave_isr_group(2);
    assert_eq!(ADAPTER.current_context(), 0);
    assert_eq!(
        core::mem::take(&mut *HOOK_RECORDER.0.lock().unwrap()),
        [("enter_task", 1), ("leave_task", 1), ("enter_isr", 2), ("leave_isr", 2)]
    );
}

// LockTest.testLocksAndUnlocks, ModifiableLockTest: the lock types suspend and resume
// all interrupts.
#[test]
fn test_locks_and_unlocks() {
    use crate::{LockType, ModifiableLockType};
    use openbsw_async::Lock;

    struct Interrupts(Mutex<Vec<&'static str>>);
    impl Hooks for Interrupts {
        fn suspend_all_interrupts(&self) -> u32 {
            self.0.lock().unwrap().push("suspend");
            5
        }
        fn resume_all_interrupts(&self, old_status: u32) {
            assert_eq!(old_status, 5);
            self.0.lock().unwrap().push("resume");
        }
    }
    static INTERRUPTS: Interrupts = Interrupts(Mutex::new(Vec::new()));
    let take = || core::mem::take(&mut *INTERRUPTS.0.lock().unwrap());

    let _serial = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    freertos_ffi::host::install(&INTERRUPTS);
    {
        let _lock = LockType::lock();
        assert_eq!(take(), ["suspend"]);
    }
    assert_eq!(take(), ["resume"]);
    {
        // testConstructorAndDestructor
        let _lock = ModifiableLockType::new();
    }
    assert_eq!(take(), ["suspend", "resume"]);
    {
        // testDestructorIsNotUnlockingIfUnlocked
        let mut lock = ModifiableLockType::new();
        lock.unlock();
        assert_eq!(take(), ["suspend", "resume"]);
    }
    assert_eq!(take(), Vec::<&str>::new());
    {
        // testDestructorIsUnlockingIfUnlockedAndLockedAgain
        let mut lock = ModifiableLockType::new();
        lock.unlock();
        lock.lock();
        assert_eq!(take(), ["suspend", "resume", "suspend"]);
    }
    assert_eq!(take(), ["resume"]);
    freertos_ffi::host::reset();
}
