// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The system timer, the Rust face of `bsp/timer/SystemTimer.h`: the platform counts
//! microseconds from the core's cycle counter, and one tick is one microsecond.

/// The system time in microseconds, wrapping at 32 bits (`getSystemTimeUs32Bit`).
pub fn system_time_us32() -> u32 {
    freertos_ffi::system_time_us_32bit()
}

/// The system time in milliseconds, wrapping at 32 bits (`getSystemTimeMs32Bit`).
pub fn system_time_ms32() -> u32 {
    freertos_ffi::system_time_ms_32bit()
}

/// The system time in nanoseconds (`getSystemTimeNs`).
pub fn system_time_ns() -> u64 {
    freertos_ffi::system_time_ns()
}

/// The system ticks, wrapping at 32 bits (`getSystemTicks32Bit`).
#[inline]
pub fn system_ticks32() -> u32 {
    freertos_ffi::system_ticks_32bit()
}

/// System ticks as microseconds (`systemTicksToTimeUs`).
pub fn system_ticks_to_time_us(ticks: u64) -> u64 {
    freertos_ffi::system_ticks_to_time_us(ticks)
}
