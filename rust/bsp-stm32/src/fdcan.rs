// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The FDCAN1 registers and interrupt lines an application's CAN system touches itself,
//! with the values of the device header (`stm32g474xx.h`), which the shim asserts.

/// `FDCAN_IR_RF0N`: a new message arrived in receive FIFO 0.
pub const IR_RF0N: u32 = 1 << 0;
/// `FDCAN_IR_TC`: a transmission completed.
pub const IR_TC: u32 = 1 << 7;
/// `FDCAN_IE_RF0NE`: the interrupt enable of [`IR_RF0N`].
pub const IE_RF0NE: u32 = 1 << 0;
/// `FDCAN_ILE_EINT0`: interrupt line 0 enable.
pub const ILE_EINT0: u32 = 1 << 0;
/// `FDCAN1_IT0_IRQn`.
pub const FDCAN1_IT0_IRQN: i32 = 21;
/// `FDCAN1_IT1_IRQn`.
pub const FDCAN1_IT1_IRQN: i32 = 22;

/// Read `FDCAN1->IR`.
pub fn read_ir() -> u32 {
    freertos_ffi::fdcan_read_ir()
}

/// Write `FDCAN1->IE`.
pub fn write_ie(value: u32) {
    freertos_ffi::fdcan_write_ie(value);
}

/// Write `FDCAN1->ILS`.
pub fn write_ils(value: u32) {
    freertos_ffi::fdcan_write_ils(value);
}

/// Write `FDCAN1->ILE`.
pub fn write_ile(value: u32) {
    freertos_ffi::fdcan_write_ile(value);
}

/// `NVIC_SetPriority`.
pub fn nvic_set_priority(irq: i32, priority: u32) {
    freertos_ffi::nvic_set_priority(irq, priority);
}

/// `NVIC_ClearPendingIRQ`.
pub fn nvic_clear_pending_irq(irq: i32) {
    freertos_ffi::nvic_clear_pending_irq(irq);
}

/// `NVIC_EnableIRQ`.
pub fn nvic_enable_irq(irq: i32) {
    freertos_ffi::nvic_enable_irq(irq);
}
