// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Rust's view of FreeRTOS and of the STM32 platform layer, through a hand-written shim.
//!
//! The Rust application does not depend on FreeRTOS's headers or on generated bindings.
//! `reference-app/src/freertos_shim.cpp` owns every kernel object (task control blocks and
//! stacks) and the BSP objects (the FDCAN device), and exports `cpp_`-prefixed functions
//! that take and return plain scalars. This crate declares them and wraps each in a safe
//! function. The BSP functions that already are plain C functions (`getSystemTimeUs32Bit`,
//! `putByteToStdout`, `softwareSystemReset`, ...) are declared under their own names.
//!
//! On the host (tests), the same functions call a [`host::Hooks`] implementation installed
//! by the test, so the glue crates run unchanged. The default hooks do nothing and return
//! neutral values.
//!
//! Callbacks the shim makes into Rust (`rust_async_initialized`, `rust_async_idle_hook`,
//! `rust_async_enter_task`, `rust_can_isr_rx`, `rust_fdcan_frame_sent`, `rust_main`) are
//! declared by the crates that define them.

#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

use core::ffi::{CStr, c_void};

#[cfg(not(target_os = "none"))]
pub mod host;
#[cfg(target_os = "none")]
mod target;

#[cfg(not(target_os = "none"))]
use host as imp;
#[cfg(target_os = "none")]
use target as imp;

/// The entry function of a task created with [`task_create`].
pub type TaskEntry = extern "C" fn(arg: *mut c_void);

/// The most data bytes a classic CAN frame carries.
pub const CAN_MAX_DLEN: usize = 8;

/// A frame of the FDCAN device's receive queue: the encoded id (`CanId`), and the payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FdCanRxFrame {
    /// The id as `CANFrame::getId` returns it.
    pub id: u32,
    /// The payload length.
    pub length: u8,
    /// The payload; bytes past `length` are zero.
    pub data: [u8; CAN_MAX_DLEN],
}

// Tasks

/// Create the task of async context `context` with `xTaskCreateStatic`: `name`, FreeRTOS
/// `priority`, running `entry(arg)`. The shim owns the stack and control block.
pub fn task_create(
    context: u32,
    name: &'static CStr,
    priority: u32,
    entry: TaskEntry,
    arg: *mut c_void,
) {
    imp::task_create(context, name, priority, entry, arg);
}

/// Remember `xTaskGetIdleTaskHandle()` as the task of context 0.
pub fn task_init_idle_handle() {
    imp::task_init_idle_handle();
}

/// The stack size of the task of `context` in bytes; the timer task is the context after
/// the last application context.
pub fn task_stack_size(context: u32) -> u32 {
    imp::task_stack_size(context)
}

/// The stack bytes the task of `context` never used (`uxTaskGetStackHighWaterMark`).
pub fn task_stack_unused(context: u32) -> u32 {
    imp::task_stack_unused(context)
}

/// The stack bytes the timer daemon task never used.
pub fn timer_task_stack_unused() -> u32 {
    imp::timer_task_stack_unused()
}

/// `xTaskNotify(task, mask, eSetBits)` for the task of `context`.
pub fn task_notify(context: u32, mask: u32) {
    imp::task_notify(context, mask);
}

/// `xTaskNotifyFromISR(task, mask, eSetBits, &woken)` for the task of `context`; returns
/// whether a task of higher priority than the interrupted one was woken.
pub fn task_notify_from_isr(context: u32, mask: u32) -> bool {
    imp::task_notify_from_isr(context, mask)
}

/// `xTaskNotifyWait(0, clear_on_exit, &value, ticks)` on the calling task: the
/// notification value if one arrived within `ticks`.
pub fn task_notify_wait(clear_on_exit: u32, ticks: u32) -> Option<u32> {
    imp::task_notify_wait(clear_on_exit, ticks)
}

/// The task number of the calling task, which the kernel configuration sets to its
/// priority, and that is its async context.
pub fn current_task_number() -> u32 {
    imp::current_task_number()
}

/// `vTaskSuspend` the task of `context`.
pub fn task_suspend(context: u32) {
    imp::task_suspend(context);
}

/// `vTaskResume` the task of `context`.
pub fn task_resume(context: u32) {
    imp::task_resume(context);
}

/// `vTaskStartScheduler`; on the target it does not return.
pub fn start_scheduler() {
    imp::start_scheduler();
}

/// `portYIELD_FROM_ISR(pdTRUE)`.
pub fn yield_from_isr() {
    imp::yield_from_isr();
}

/// Disable interrupts and return the previous PRIMASK, as
/// `getOldIntEnabledStatusValueAndSuspendAllInterrupts` does.
#[inline(always)]
pub fn suspend_all_interrupts() -> u32 {
    imp::suspend_all_interrupts()
}

/// Restore the PRIMASK [`suspend_all_interrupts`] returned, as `resumeAllInterrupts` does.
#[inline(always)]
pub fn resume_all_interrupts(old_status: u32) {
    imp::resume_all_interrupts(old_status);
}

// Board support

/// `StaticBsp::init`: start the system timer and the terminal UART.
pub fn static_bsp_init() {
    imp::static_bsp_init();
}

/// Initialize the terminal UART.
pub fn uart_init() {
    imp::uart_init();
}

/// Wait until the terminal UART can take a byte.
pub fn uart_wait_for_tx_ready() -> bool {
    imp::uart_wait_for_tx_ready()
}

/// Write one byte to the terminal (`putByteToStdout`).
pub fn put_byte_to_stdout(byte: u8) {
    imp::put_byte_to_stdout(byte);
}

/// The next byte from the terminal, or -1 (`getByteFromStdin`).
pub fn get_byte_from_stdin() -> i32 {
    imp::get_byte_from_stdin()
}

/// `getSystemTimeUs32Bit`.
pub fn system_time_us_32bit() -> u32 {
    imp::system_time_us_32bit()
}

/// `getSystemTimeMs32Bit`.
pub fn system_time_ms_32bit() -> u32 {
    imp::system_time_ms_32bit()
}

/// `getSystemTimeNs`.
pub fn system_time_ns() -> u64 {
    imp::system_time_ns()
}

/// `getSystemTicks32Bit`.
#[inline]
pub fn system_ticks_32bit() -> u32 {
    imp::system_ticks_32bit()
}

/// `systemTicksToTimeUs`.
pub fn system_ticks_to_time_us(ticks: u64) -> u64 {
    imp::system_ticks_to_time_us(ticks)
}

/// `softwareSystemReset`.
pub fn software_system_reset() -> ! {
    imp::software_system_reset()
}

/// `Watchdog::enableWatchdog(timeout_ms)`.
pub fn watchdog_enable(timeout_ms: u32) {
    imp::watchdog_enable(timeout_ms);
}

/// `Watchdog::serviceWatchdog`.
pub fn watchdog_service() {
    imp::watchdog_service();
}

/// `Watchdog::isResetFromWatchdog`.
pub fn watchdog_is_reset_from_watchdog() -> bool {
    imp::watchdog_is_reset_from_watchdog()
}

/// `Watchdog::clearResetFlag`.
pub fn watchdog_clear_reset_flag() {
    imp::watchdog_clear_reset_flag();
}

// FDCAN1

/// `FdCanDevice::init`.
pub fn fdcan_init() -> bool {
    imp::fdcan_init()
}

/// `FdCanDevice::start`.
pub fn fdcan_start() -> bool {
    imp::fdcan_start()
}

/// `FdCanDevice::stop`.
pub fn fdcan_stop() {
    imp::fdcan_stop();
}

/// `FdCanDevice::transmit(frame, tx_interrupt_needed)` for a frame with the encoded `id`
/// and `data`, of which at most [`CAN_MAX_DLEN`] bytes are sent. With the interrupt, the
/// shim calls `rust_fdcan_frame_sent()` from the transmit interrupt.
pub fn fdcan_transmit(id: u32, data: &[u8], tx_interrupt_needed: bool) -> bool {
    imp::fdcan_transmit(id, &data[..data.len().min(CAN_MAX_DLEN)], tx_interrupt_needed)
}

/// `FdCanDevice::receiveISR(nullptr)`: drain the hardware FIFO into the device's queue;
/// returns the number of frames stored.
pub fn fdcan_receive_isr() -> u8 {
    imp::fdcan_receive_isr()
}

/// `FdCanDevice::transmitISR`.
pub fn fdcan_transmit_isr() {
    imp::fdcan_transmit_isr();
}

/// `FdCanDevice::isBusOff`.
pub fn fdcan_is_bus_off() -> bool {
    imp::fdcan_is_bus_off()
}

/// `FdCanDevice::getBaudrate`.
pub fn fdcan_baudrate() -> u32 {
    imp::fdcan_baudrate()
}

/// `FdCanDevice::getRxCount`.
pub fn fdcan_rx_count() -> u8 {
    imp::fdcan_rx_count()
}

/// `FdCanDevice::getRxFrame(index)`.
pub fn fdcan_rx_frame(index: u8) -> FdCanRxFrame {
    imp::fdcan_rx_frame(index)
}

/// `FdCanDevice::clearRxQueue`.
pub fn fdcan_clear_rx_queue() {
    imp::fdcan_clear_rx_queue();
}

/// `FdCanDevice::enableRxInterrupt`.
pub fn fdcan_enable_rx_interrupt() {
    imp::fdcan_enable_rx_interrupt();
}

/// `FdCanDevice::disableRxInterrupt`.
pub fn fdcan_disable_rx_interrupt() {
    imp::fdcan_disable_rx_interrupt();
}

/// Read `FDCAN1->IR`.
pub fn fdcan_read_ir() -> u32 {
    imp::fdcan_read_ir()
}

/// Write `FDCAN1->IE`.
pub fn fdcan_write_ie(value: u32) {
    imp::fdcan_write_ie(value);
}

/// Write `FDCAN1->ILS`.
pub fn fdcan_write_ils(value: u32) {
    imp::fdcan_write_ils(value);
}

/// Write `FDCAN1->ILE`.
pub fn fdcan_write_ile(value: u32) {
    imp::fdcan_write_ile(value);
}

/// `NVIC_SetPriority(irq, priority)`.
pub fn nvic_set_priority(irq: i32, priority: u32) {
    imp::nvic_set_priority(irq, priority);
}

/// `NVIC_ClearPendingIRQ(irq)`.
pub fn nvic_clear_pending_irq(irq: i32) {
    imp::nvic_clear_pending_irq(irq);
}

/// `NVIC_EnableIRQ(irq)`.
pub fn nvic_enable_irq(irq: i32) {
    imp::nvic_enable_irq(irq);
}
