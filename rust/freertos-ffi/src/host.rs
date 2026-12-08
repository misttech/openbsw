// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The host implementation: every call goes to the installed [`Hooks`].

extern crate std;

use core::ffi::{CStr, c_void};
use std::sync::RwLock;

use crate::{FdCanRxFrame, TaskEntry};

/// What a test observes and answers in place of FreeRTOS and the BSP. Every method has a
/// neutral default.
pub trait Hooks: Sync + Send {
    /// A task was created.
    fn task_create(
        &self,
        _context: u32,
        _name: &'static CStr,
        _priority: u32,
        _entry: TaskEntry,
        _arg: *mut c_void,
    ) {
    }
    /// The idle task's handle was taken.
    fn task_init_idle_handle(&self) {}
    /// The stack size of a task.
    fn task_stack_size(&self, _context: u32) -> u32 {
        0
    }
    /// The unused stack of a task.
    fn task_stack_unused(&self, _context: u32) -> u32 {
        0
    }
    /// The unused stack of the timer task.
    fn timer_task_stack_unused(&self) -> u32 {
        0
    }
    /// A task was notified.
    fn task_notify(&self, _context: u32, _mask: u32) {}
    /// A task was notified from an interrupt; returns whether a higher priority task woke.
    fn task_notify_from_isr(&self, _context: u32, _mask: u32) -> bool {
        false
    }
    /// The calling task waits for a notification.
    fn task_notify_wait(&self, _clear_on_exit: u32, _ticks: u32) -> Option<u32> {
        None
    }
    /// The calling task's number.
    fn current_task_number(&self) -> u32 {
        0
    }
    /// A task was suspended.
    fn task_suspend(&self, _context: u32) {}
    /// A task was resumed.
    fn task_resume(&self, _context: u32) {}
    /// The scheduler was started.
    fn start_scheduler(&self) {}
    /// A yield was requested from an interrupt.
    fn yield_from_isr(&self) {}
    /// Interrupts were suspended.
    fn suspend_all_interrupts(&self) -> u32 {
        0
    }
    /// Interrupts were resumed.
    fn resume_all_interrupts(&self, _old_status: u32) {}
    /// The static BSP was initialized.
    fn static_bsp_init(&self) {}
    /// The terminal UART was initialized.
    fn uart_init(&self) {}
    /// The terminal UART is waited for.
    fn uart_wait_for_tx_ready(&self) -> bool {
        true
    }
    /// A terminal byte is written.
    fn put_byte_to_stdout(&self, _byte: u8) {}
    /// A terminal byte is read.
    fn get_byte_from_stdin(&self) -> i32 {
        -1
    }
    /// The system time in microseconds.
    fn system_time_us_32bit(&self) -> u32 {
        0
    }
    /// The system time in milliseconds.
    fn system_time_ms_32bit(&self) -> u32 {
        0
    }
    /// The system time in nanoseconds.
    fn system_time_ns(&self) -> u64 {
        0
    }
    /// The system ticks.
    fn system_ticks_32bit(&self) -> u32 {
        0
    }
    /// System ticks are converted to microseconds; one tick is one microsecond.
    fn system_ticks_to_time_us(&self, ticks: u64) -> u64 {
        ticks
    }
    /// The watchdog was enabled.
    fn watchdog_enable(&self, _timeout_ms: u32) {}
    /// The watchdog was serviced.
    fn watchdog_service(&self) {}
    /// Whether the watchdog caused the last reset.
    fn watchdog_is_reset_from_watchdog(&self) -> bool {
        false
    }
    /// The reset flag was cleared.
    fn watchdog_clear_reset_flag(&self) {}
    /// The FDCAN device was initialized.
    fn fdcan_init(&self) -> bool {
        true
    }
    /// The FDCAN device was started.
    fn fdcan_start(&self) -> bool {
        true
    }
    /// The FDCAN device was stopped.
    fn fdcan_stop(&self) {}
    /// A frame was handed to the FDCAN device.
    fn fdcan_transmit(&self, _id: u32, _data: &[u8], _tx_interrupt_needed: bool) -> bool {
        true
    }
    /// The receive FIFO was drained.
    fn fdcan_receive_isr(&self) -> u8 {
        0
    }
    /// The transmit interrupt was handled.
    fn fdcan_transmit_isr(&self) {}
    /// Whether the bus is off.
    fn fdcan_is_bus_off(&self) -> bool {
        false
    }
    /// The bit rate.
    fn fdcan_baudrate(&self) -> u32 {
        500_000
    }
    /// The number of queued received frames.
    fn fdcan_rx_count(&self) -> u8 {
        0
    }
    /// A queued received frame.
    fn fdcan_rx_frame(&self, _index: u8) -> FdCanRxFrame {
        FdCanRxFrame { id: 0, length: 0, data: [0; crate::CAN_MAX_DLEN] }
    }
    /// The receive queue was cleared.
    fn fdcan_clear_rx_queue(&self) {}
    /// The receive interrupt was enabled.
    fn fdcan_enable_rx_interrupt(&self) {}
    /// The receive interrupt was disabled.
    fn fdcan_disable_rx_interrupt(&self) {}
    /// The interrupt register was read.
    fn fdcan_read_ir(&self) -> u32 {
        0
    }
    /// The interrupt enable register was written.
    fn fdcan_write_ie(&self, _value: u32) {}
    /// The interrupt line select register was written.
    fn fdcan_write_ils(&self, _value: u32) {}
    /// The interrupt line enable register was written.
    fn fdcan_write_ile(&self, _value: u32) {}
    /// An interrupt priority was set.
    fn nvic_set_priority(&self, _irq: i32, _priority: u32) {}
    /// A pending interrupt was cleared.
    fn nvic_clear_pending_irq(&self, _irq: i32) {}
    /// An interrupt was enabled.
    fn nvic_enable_irq(&self, _irq: i32) {}
}

struct DefaultHooks;

impl Hooks for DefaultHooks {}

static DEFAULT_HOOKS: DefaultHooks = DefaultHooks;
static HOOKS: RwLock<&'static dyn Hooks> = RwLock::new(&DEFAULT_HOOKS);

/// Install `hooks` for every following call; tests that install hooks must not run in
/// parallel with each other.
pub fn install(hooks: &'static dyn Hooks) {
    *HOOKS.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = hooks;
}

/// Reinstall the default hooks.
pub fn reset() {
    install(&DEFAULT_HOOKS);
}

fn hooks() -> &'static dyn Hooks {
    *HOOKS.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn software_system_reset() -> ! {
    panic!("reset requested");
}

pub(crate) fn task_create(
    context: u32,
    name: &'static CStr,
    priority: u32,
    entry: TaskEntry,
    arg: *mut c_void,
) {
    hooks().task_create(context, name, priority, entry, arg);
}

pub(crate) fn task_init_idle_handle() {
    hooks().task_init_idle_handle();
}

pub(crate) fn task_stack_size(context: u32) -> u32 {
    hooks().task_stack_size(context)
}

pub(crate) fn task_stack_unused(context: u32) -> u32 {
    hooks().task_stack_unused(context)
}

pub(crate) fn timer_task_stack_unused() -> u32 {
    hooks().timer_task_stack_unused()
}

pub(crate) fn task_notify(context: u32, mask: u32) {
    hooks().task_notify(context, mask);
}

pub(crate) fn task_notify_from_isr(context: u32, mask: u32) -> bool {
    hooks().task_notify_from_isr(context, mask)
}

pub(crate) fn task_notify_wait(clear_on_exit: u32, ticks: u32) -> Option<u32> {
    hooks().task_notify_wait(clear_on_exit, ticks)
}

pub(crate) fn current_task_number() -> u32 {
    hooks().current_task_number()
}

pub(crate) fn task_suspend(context: u32) {
    hooks().task_suspend(context);
}

pub(crate) fn task_resume(context: u32) {
    hooks().task_resume(context);
}

pub(crate) fn start_scheduler() {
    hooks().start_scheduler();
}

pub(crate) fn yield_from_isr() {
    hooks().yield_from_isr();
}

pub(crate) fn suspend_all_interrupts() -> u32 {
    hooks().suspend_all_interrupts()
}

pub(crate) fn resume_all_interrupts(old_status: u32) {
    hooks().resume_all_interrupts(old_status);
}

pub(crate) fn static_bsp_init() {
    hooks().static_bsp_init();
}

pub(crate) fn uart_init() {
    hooks().uart_init();
}

pub(crate) fn uart_wait_for_tx_ready() -> bool {
    hooks().uart_wait_for_tx_ready()
}

pub(crate) fn put_byte_to_stdout(byte: u8) {
    hooks().put_byte_to_stdout(byte);
}

pub(crate) fn get_byte_from_stdin() -> i32 {
    hooks().get_byte_from_stdin()
}

pub(crate) fn system_time_us_32bit() -> u32 {
    hooks().system_time_us_32bit()
}

pub(crate) fn system_time_ms_32bit() -> u32 {
    hooks().system_time_ms_32bit()
}

pub(crate) fn system_time_ns() -> u64 {
    hooks().system_time_ns()
}

pub(crate) fn system_ticks_32bit() -> u32 {
    hooks().system_ticks_32bit()
}

pub(crate) fn system_ticks_to_time_us(ticks: u64) -> u64 {
    hooks().system_ticks_to_time_us(ticks)
}

pub(crate) fn watchdog_enable(timeout_ms: u32) {
    hooks().watchdog_enable(timeout_ms);
}

pub(crate) fn watchdog_service() {
    hooks().watchdog_service();
}

pub(crate) fn watchdog_is_reset_from_watchdog() -> bool {
    hooks().watchdog_is_reset_from_watchdog()
}

pub(crate) fn watchdog_clear_reset_flag() {
    hooks().watchdog_clear_reset_flag();
}

pub(crate) fn fdcan_init() -> bool {
    hooks().fdcan_init()
}

pub(crate) fn fdcan_start() -> bool {
    hooks().fdcan_start()
}

pub(crate) fn fdcan_stop() {
    hooks().fdcan_stop();
}

pub(crate) fn fdcan_transmit(id: u32, data: &[u8], tx_interrupt_needed: bool) -> bool {
    hooks().fdcan_transmit(id, data, tx_interrupt_needed)
}

pub(crate) fn fdcan_receive_isr() -> u8 {
    hooks().fdcan_receive_isr()
}

pub(crate) fn fdcan_transmit_isr() {
    hooks().fdcan_transmit_isr();
}

pub(crate) fn fdcan_is_bus_off() -> bool {
    hooks().fdcan_is_bus_off()
}

pub(crate) fn fdcan_baudrate() -> u32 {
    hooks().fdcan_baudrate()
}

pub(crate) fn fdcan_rx_count() -> u8 {
    hooks().fdcan_rx_count()
}

pub(crate) fn fdcan_rx_frame(index: u8) -> FdCanRxFrame {
    hooks().fdcan_rx_frame(index)
}

pub(crate) fn fdcan_clear_rx_queue() {
    hooks().fdcan_clear_rx_queue();
}

pub(crate) fn fdcan_enable_rx_interrupt() {
    hooks().fdcan_enable_rx_interrupt();
}

pub(crate) fn fdcan_disable_rx_interrupt() {
    hooks().fdcan_disable_rx_interrupt();
}

pub(crate) fn fdcan_read_ir() -> u32 {
    hooks().fdcan_read_ir()
}

pub(crate) fn fdcan_write_ie(value: u32) {
    hooks().fdcan_write_ie(value);
}

pub(crate) fn fdcan_write_ils(value: u32) {
    hooks().fdcan_write_ils(value);
}

pub(crate) fn fdcan_write_ile(value: u32) {
    hooks().fdcan_write_ile(value);
}

pub(crate) fn nvic_set_priority(irq: i32, priority: u32) {
    hooks().nvic_set_priority(irq, priority);
}

pub(crate) fn nvic_clear_pending_irq(irq: i32) {
    hooks().nvic_clear_pending_irq(irq);
}

pub(crate) fn nvic_enable_irq(irq: i32) {
    hooks().nvic_enable_irq(irq);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::vec::Vec;

    struct Recorder {
        bytes: Mutex<Vec<u8>>,
        sent: Mutex<Vec<usize>>,
    }

    impl Hooks for Recorder {
        fn put_byte_to_stdout(&self, byte: u8) {
            self.bytes.lock().unwrap().push(byte);
        }

        fn system_time_us_32bit(&self) -> u32 {
            3_001_000
        }

        fn fdcan_transmit(&self, _id: u32, data: &[u8], _tx_interrupt_needed: bool) -> bool {
            self.sent.lock().unwrap().push(data.len());
            true
        }
    }

    /// The hooks are process-wide, so the tests run one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    static RECORDER: Recorder =
        Recorder { bytes: Mutex::new(Vec::new()), sent: Mutex::new(Vec::new()) };

    #[test]
    fn calls_reach_the_installed_hooks() {
        let _serial = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        install(&RECORDER);
        crate::put_byte_to_stdout(b'x');
        assert_eq!(RECORDER.bytes.lock().unwrap().as_slice(), b"x");
        assert_eq!(crate::system_time_us_32bit(), 3_001_000);
        reset();
        assert_eq!(crate::system_time_us_32bit(), 0);
        assert_eq!(crate::get_byte_from_stdin(), -1);
        assert_eq!(crate::task_notify_wait(7, 100), None);
    }

    // A classic frame carries at most 8 bytes: the device is never handed more.
    #[test]
    fn fdcan_transmit_sends_at_most_eight_bytes() {
        let _serial = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        install(&RECORDER);
        assert!(crate::fdcan_transmit(0x558, &[0; 4], false));
        assert!(crate::fdcan_transmit(0x558, &[0; 9], false));
        assert_eq!(core::mem::take(&mut *RECORDER.sent.lock().unwrap()), [4, 8]);
        reset();
    }
}
