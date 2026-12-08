// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! What the reference application needs of `platforms/stm32`, over the platform's own C++
//! drivers, which stay as they are and are reached through `freertos_ffi`.
//!
//! - [`Stm32Stdio`]: the terminal (USART2) as the standard streams (`bsp/stdIo/stdIo.cpp`).
//! - [`system_timer`]: the system time of `bsp/timer/SystemTimer.h`.
//! - [`watchdog`]: the independent watchdog (`watchdog/Watchdog.h`).
//! - [`software_system_reset`] (`reset/softwareSystemReset.h`).
//! - [`FdCanTransceiver`]: the port of `can/transceiver/fdcan/FdCanTransceiver`, over the
//!   platform's `FdCanDevice`, and [`fdcan`], the FDCAN1 interrupt setup the application's
//!   CAN system does.

#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

mod can;
pub mod fdcan;
pub mod system_timer;
pub mod watchdog;

use openbsw_util::stream::Stdio;

pub use can::FdCanTransceiver;

/// The standard streams on the terminal UART: the port of `putByteToStdout` and
/// `getByteFromStdin`.
pub struct Stm32Stdio;

impl Stdio for Stm32Stdio {
    /// The next terminal byte, or -1 when none is waiting.
    fn get_byte(&self) -> i32 {
        freertos_ffi::get_byte_from_stdin()
    }

    fn put_byte(&self, byte: u8) {
        freertos_ffi::put_byte_to_stdout(byte);
    }
}

/// Reset the microcontroller (`softwareSystemReset`).
pub fn software_system_reset() -> ! {
    freertos_ffi::software_system_reset()
}

#[cfg(test)]
pub(crate) mod tests {
    extern crate std;

    use std::sync::Mutex;
    use std::vec::Vec;

    use freertos_ffi::host::Hooks;

    use super::*;

    /// The hooks are process-wide, so the tests run one at a time.
    pub(crate) static SERIAL: Mutex<()> = Mutex::new(());

    /// A board two seconds after boot, with a console that keeps what it is given and
    /// hands out `A` once, and a watchdog that remembers its calls.
    struct Board {
        written: Mutex<Vec<u8>>,
        input: Mutex<Vec<i32>>,
        watchdog: Mutex<Vec<&'static str>>,
    }

    impl Hooks for Board {
        fn system_time_us_32bit(&self) -> u32 {
            2_000_000
        }
        fn system_time_ms_32bit(&self) -> u32 {
            2_000
        }
        fn system_time_ns(&self) -> u64 {
            2_000_000_000
        }
        fn system_ticks_32bit(&self) -> u32 {
            2_000_000
        }
        fn get_byte_from_stdin(&self) -> i32 {
            self.input.lock().unwrap().pop().unwrap_or(-1)
        }
        fn put_byte_to_stdout(&self, byte: u8) {
            self.written.lock().unwrap().push(byte);
        }
        fn watchdog_enable(&self, timeout_ms: u32) {
            assert_eq!(timeout_ms, watchdog::DEFAULT_TIMEOUT);
            self.watchdog.lock().unwrap().push("enable");
        }
        fn watchdog_service(&self) {
            self.watchdog.lock().unwrap().push("service");
        }
        fn watchdog_is_reset_from_watchdog(&self) -> bool {
            true
        }
        fn watchdog_clear_reset_flag(&self) {
            self.watchdog.lock().unwrap().push("clear");
        }
    }

    static BOARD: Board = Board {
        written: Mutex::new(Vec::new()),
        input: Mutex::new(Vec::new()),
        watchdog: Mutex::new(Vec::new()),
    };

    #[test]
    fn the_clocks_are_the_system_timer() {
        let _serial = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        freertos_ffi::host::install(&BOARD);
        assert_eq!(system_timer::system_time_us32(), 2_000_000);
        assert_eq!(system_timer::system_time_ms32(), 2_000);
        assert_eq!(system_timer::system_time_ns(), 2_000_000_000);
        assert_eq!(system_timer::system_ticks32(), 2_000_000);
        assert_eq!(system_timer::system_ticks_to_time_us(170), 170);
    }

    #[test]
    fn stdio_is_the_terminal() {
        let _serial = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        freertos_ffi::host::install(&BOARD);
        BOARD.input.lock().unwrap().push(i32::from(b'A'));
        assert_eq!(Stm32Stdio.get_byte(), i32::from(b'A'));
        assert_eq!(Stm32Stdio.get_byte(), -1);
        Stm32Stdio.put_byte(b'o');
        Stm32Stdio.put_byte(b'k');
        assert_eq!(core::mem::take(&mut *BOARD.written.lock().unwrap()), b"ok");
    }

    #[test]
    fn the_watchdog_calls_reach_the_driver() {
        let _serial = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        freertos_ffi::host::install(&BOARD);
        watchdog::enable_watchdog(watchdog::DEFAULT_TIMEOUT);
        watchdog::service_watchdog();
        assert!(watchdog::is_reset_from_watchdog());
        watchdog::clear_reset_flag();
        assert_eq!(
            core::mem::take(&mut *BOARD.watchdog.lock().unwrap()),
            ["enable", "service", "clear"]
        );
    }
}
