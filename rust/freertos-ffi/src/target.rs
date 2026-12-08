// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The bare-metal implementation: calls into `freertos_shim.cpp` and the BSP's C functions.

use core::ffi::{CStr, c_char, c_void};

use crate::{CAN_MAX_DLEN, FdCanRxFrame, TaskEntry};

unsafe extern "C" {
    fn cpp_task_create(
        context: u32,
        name: *const c_char,
        priority: u32,
        entry: TaskEntry,
        arg: *mut c_void,
    );
    fn cpp_task_init_idle_handle();
    fn cpp_task_stack_size(context: u32) -> u32;
    fn cpp_task_stack_unused(context: u32) -> u32;
    fn cpp_timer_task_stack_unused() -> u32;
    fn cpp_task_notify(context: u32, mask: u32);
    fn cpp_task_notify_from_isr(context: u32, mask: u32) -> bool;
    fn cpp_task_notify_wait(clear_on_exit: u32, ticks: u32, value: *mut u32) -> bool;
    fn cpp_current_task_number() -> u32;
    fn cpp_task_suspend(context: u32);
    fn cpp_task_resume(context: u32);
    fn cpp_start_scheduler();
    fn cpp_yield_from_isr();

    fn cpp_static_bsp_init();
    fn cpp_uart_init();
    fn cpp_uart_wait_for_tx_ready() -> bool;
    fn cpp_watchdog_enable(timeout_ms: u32);
    fn cpp_watchdog_service();
    fn cpp_watchdog_is_reset_from_watchdog() -> bool;
    fn cpp_watchdog_clear_reset_flag();

    fn cpp_fdcan_init() -> bool;
    fn cpp_fdcan_start() -> bool;
    fn cpp_fdcan_stop();
    fn cpp_fdcan_transmit(id: u32, length: u8, data: *const u8, tx_interrupt_needed: bool) -> bool;
    fn cpp_fdcan_receive_isr() -> u8;
    fn cpp_fdcan_transmit_isr();
    fn cpp_fdcan_is_bus_off() -> bool;
    fn cpp_fdcan_baudrate() -> u32;
    fn cpp_fdcan_rx_count() -> u8;
    fn cpp_fdcan_rx_frame(index: u8, id: *mut u32, length: *mut u8, data: *mut u8);
    fn cpp_fdcan_clear_rx_queue();
    fn cpp_fdcan_enable_rx_interrupt();
    fn cpp_fdcan_disable_rx_interrupt();
    fn cpp_fdcan_read_ir() -> u32;
    fn cpp_fdcan_write_ie(value: u32);
    fn cpp_fdcan_write_ils(value: u32);
    fn cpp_fdcan_write_ile(value: u32);
    fn cpp_nvic_set_priority(irq: i32, priority: u32);
    fn cpp_nvic_clear_pending_irq(irq: i32);
    fn cpp_nvic_enable_irq(irq: i32);

    // The BSP's own C interface (bsp/timer/SystemTimer.h, util/stream/BspStubs.h,
    // reset/softwareSystemReset.h).
    fn putByteToStdout(byte: u8);
    fn getByteFromStdin() -> i32;
    fn getSystemTimeUs32Bit() -> u32;
    fn getSystemTimeMs32Bit() -> u32;
    fn getSystemTimeNs() -> u64;
    fn getSystemTicks32Bit() -> u32;
    fn systemTicksToTimeUs(ticks: u64) -> u64;
    fn softwareSystemReset() -> !;
}

// Every function below is a plain call: the arguments are scalars or pointers that stay
// valid for the call, and the callee has no preconditions beyond the ones each wrapper's
// documentation states.

pub(crate) fn task_create(
    context: u32,
    name: &'static CStr,
    priority: u32,
    entry: TaskEntry,
    arg: *mut c_void,
) {
    // SAFETY: `name` is NUL-terminated and lives for the program; the kernel copies it.
    unsafe { cpp_task_create(context, name.as_ptr(), priority, entry, arg) }
}

pub(crate) fn task_init_idle_handle() {
    // SAFETY: plain call.
    unsafe { cpp_task_init_idle_handle() }
}

pub(crate) fn task_stack_size(context: u32) -> u32 {
    // SAFETY: plain scalar call.
    unsafe { cpp_task_stack_size(context) }
}

pub(crate) fn task_stack_unused(context: u32) -> u32 {
    // SAFETY: plain scalar call.
    unsafe { cpp_task_stack_unused(context) }
}

pub(crate) fn timer_task_stack_unused() -> u32 {
    // SAFETY: plain call.
    unsafe { cpp_timer_task_stack_unused() }
}

pub(crate) fn task_notify(context: u32, mask: u32) {
    // SAFETY: plain scalar call.
    unsafe { cpp_task_notify(context, mask) }
}

pub(crate) fn task_notify_from_isr(context: u32, mask: u32) -> bool {
    // SAFETY: plain scalar call.
    unsafe { cpp_task_notify_from_isr(context, mask) }
}

pub(crate) fn task_notify_wait(clear_on_exit: u32, ticks: u32) -> Option<u32> {
    let mut value: u32 = 0;
    // SAFETY: `value` outlives the call.
    let notified = unsafe { cpp_task_notify_wait(clear_on_exit, ticks, &mut value) };
    notified.then_some(value)
}

pub(crate) fn current_task_number() -> u32 {
    // SAFETY: plain call.
    unsafe { cpp_current_task_number() }
}

pub(crate) fn task_suspend(context: u32) {
    // SAFETY: plain scalar call.
    unsafe { cpp_task_suspend(context) }
}

pub(crate) fn task_resume(context: u32) {
    // SAFETY: plain scalar call.
    unsafe { cpp_task_resume(context) }
}

pub(crate) fn start_scheduler() {
    // SAFETY: plain call.
    unsafe { cpp_start_scheduler() }
}

pub(crate) fn yield_from_isr() {
    // SAFETY: plain call.
    unsafe { cpp_yield_from_isr() }
}

#[inline(always)]
pub(crate) fn suspend_all_interrupts() -> u32 {
    let primask: u32;
    // SAFETY: reads PRIMASK and masks interrupts, the two instructions of
    // getMachineStateRegisterValueAndSuspendAllInterrupts; no memory or stack is touched.
    unsafe {
        core::arch::asm!(
            "mrs {0}, PRIMASK",
            "cpsid i",
            out(reg) primask,
            options(nomem, nostack, preserves_flags),
        );
    }
    primask
}

#[inline(always)]
pub(crate) fn resume_all_interrupts(old_status: u32) {
    // SAFETY: restores the PRIMASK value `suspend_all_interrupts` returned.
    unsafe {
        core::arch::asm!(
            "msr PRIMASK, {0}",
            in(reg) old_status,
            options(nomem, nostack, preserves_flags),
        );
    }
}

pub(crate) fn static_bsp_init() {
    // SAFETY: plain call.
    unsafe { cpp_static_bsp_init() }
}

pub(crate) fn uart_init() {
    // SAFETY: plain call.
    unsafe { cpp_uart_init() }
}

pub(crate) fn uart_wait_for_tx_ready() -> bool {
    // SAFETY: plain call.
    unsafe { cpp_uart_wait_for_tx_ready() }
}

pub(crate) fn put_byte_to_stdout(byte: u8) {
    // SAFETY: plain scalar call.
    unsafe { putByteToStdout(byte) }
}

pub(crate) fn get_byte_from_stdin() -> i32 {
    // SAFETY: plain call.
    unsafe { getByteFromStdin() }
}

pub(crate) fn system_time_us_32bit() -> u32 {
    // SAFETY: plain call.
    unsafe { getSystemTimeUs32Bit() }
}

pub(crate) fn system_time_ms_32bit() -> u32 {
    // SAFETY: plain call.
    unsafe { getSystemTimeMs32Bit() }
}

pub(crate) fn system_time_ns() -> u64 {
    // SAFETY: plain call.
    unsafe { getSystemTimeNs() }
}

#[inline]
pub(crate) fn system_ticks_32bit() -> u32 {
    // SAFETY: plain call.
    unsafe { getSystemTicks32Bit() }
}

pub(crate) fn system_ticks_to_time_us(ticks: u64) -> u64 {
    // SAFETY: plain scalar call.
    unsafe { systemTicksToTimeUs(ticks) }
}

pub(crate) fn software_system_reset() -> ! {
    // SAFETY: plain call; it does not return.
    unsafe { softwareSystemReset() }
}

pub(crate) fn watchdog_enable(timeout_ms: u32) {
    // SAFETY: plain scalar call.
    unsafe { cpp_watchdog_enable(timeout_ms) }
}

pub(crate) fn watchdog_service() {
    // SAFETY: plain call.
    unsafe { cpp_watchdog_service() }
}

pub(crate) fn watchdog_is_reset_from_watchdog() -> bool {
    // SAFETY: plain call.
    unsafe { cpp_watchdog_is_reset_from_watchdog() }
}

pub(crate) fn watchdog_clear_reset_flag() {
    // SAFETY: plain call.
    unsafe { cpp_watchdog_clear_reset_flag() }
}

pub(crate) fn fdcan_init() -> bool {
    // SAFETY: plain call.
    unsafe { cpp_fdcan_init() }
}

pub(crate) fn fdcan_start() -> bool {
    // SAFETY: plain call.
    unsafe { cpp_fdcan_start() }
}

pub(crate) fn fdcan_stop() {
    // SAFETY: plain call.
    unsafe { cpp_fdcan_stop() }
}

pub(crate) fn fdcan_transmit(id: u32, data: &[u8], tx_interrupt_needed: bool) -> bool {
    // SAFETY: `data` is valid for its length, at most CAN_MAX_DLEN, during the call.
    unsafe { cpp_fdcan_transmit(id, data.len() as u8, data.as_ptr(), tx_interrupt_needed) }
}

pub(crate) fn fdcan_receive_isr() -> u8 {
    // SAFETY: plain call.
    unsafe { cpp_fdcan_receive_isr() }
}

pub(crate) fn fdcan_transmit_isr() {
    // SAFETY: plain call.
    unsafe { cpp_fdcan_transmit_isr() }
}

pub(crate) fn fdcan_is_bus_off() -> bool {
    // SAFETY: plain call.
    unsafe { cpp_fdcan_is_bus_off() }
}

pub(crate) fn fdcan_baudrate() -> u32 {
    // SAFETY: plain call.
    unsafe { cpp_fdcan_baudrate() }
}

pub(crate) fn fdcan_rx_count() -> u8 {
    // SAFETY: plain call.
    unsafe { cpp_fdcan_rx_count() }
}

pub(crate) fn fdcan_rx_frame(index: u8) -> FdCanRxFrame {
    let mut frame = FdCanRxFrame { id: 0, length: 0, data: [0; CAN_MAX_DLEN] };
    // SAFETY: the three destinations outlive the call, and the shim writes at most
    // CAN_MAX_DLEN bytes of data.
    unsafe {
        cpp_fdcan_rx_frame(index, &mut frame.id, &mut frame.length, frame.data.as_mut_ptr());
    }
    frame
}

pub(crate) fn fdcan_clear_rx_queue() {
    // SAFETY: plain call.
    unsafe { cpp_fdcan_clear_rx_queue() }
}

pub(crate) fn fdcan_enable_rx_interrupt() {
    // SAFETY: plain call.
    unsafe { cpp_fdcan_enable_rx_interrupt() }
}

pub(crate) fn fdcan_disable_rx_interrupt() {
    // SAFETY: plain call.
    unsafe { cpp_fdcan_disable_rx_interrupt() }
}

pub(crate) fn fdcan_read_ir() -> u32 {
    // SAFETY: plain call.
    unsafe { cpp_fdcan_read_ir() }
}

pub(crate) fn fdcan_write_ie(value: u32) {
    // SAFETY: plain scalar call.
    unsafe { cpp_fdcan_write_ie(value) }
}

pub(crate) fn fdcan_write_ils(value: u32) {
    // SAFETY: plain scalar call.
    unsafe { cpp_fdcan_write_ils(value) }
}

pub(crate) fn fdcan_write_ile(value: u32) {
    // SAFETY: plain scalar call.
    unsafe { cpp_fdcan_write_ile(value) }
}

pub(crate) fn nvic_set_priority(irq: i32, priority: u32) {
    // SAFETY: plain scalar call.
    unsafe { cpp_nvic_set_priority(irq, priority) }
}

pub(crate) fn nvic_clear_pending_irq(irq: i32) {
    // SAFETY: plain scalar call.
    unsafe { cpp_nvic_clear_pending_irq(irq) }
}

pub(crate) fn nvic_enable_irq(irq: i32) {
    // SAFETY: plain scalar call.
    unsafe { cpp_nvic_enable_irq(irq) }
}
