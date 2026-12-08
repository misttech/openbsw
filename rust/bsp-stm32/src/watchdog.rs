// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The independent watchdog, the Rust face of `safety::bsp::Watchdog`
//! (`watchdog/Watchdog.h`).

/// The default timeout in milliseconds (`Watchdog::DEFAULT_TIMEOUT`).
pub const DEFAULT_TIMEOUT: u32 = 250;

/// Start the watchdog with `timeout_ms`; once started it cannot be stopped.
pub fn enable_watchdog(timeout_ms: u32) {
    freertos_ffi::watchdog_enable(timeout_ms);
}

/// Kick the watchdog.
pub fn service_watchdog() {
    freertos_ffi::watchdog_service();
}

/// Whether the previous reset was caused by the watchdog.
pub fn is_reset_from_watchdog() -> bool {
    freertos_ffi::watchdog_is_reset_from_watchdog()
}

/// Clear the reset flags.
pub fn clear_reset_flag() {
    freertos_ffi::watchdog_clear_reset_flag();
}
