// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The safety manager of the NUCLEO-G474RE, ported from `safeLifecycle/SafetyManager.cpp`.

use core::cell::Cell;

use openbsw_bsp_stm32::watchdog;
use openbsw_util::{log_debug, log_warn};

use crate::logger::SAFETY;
use crate::safety::safe_supervisor::{SAFE_SUPERVISOR, SafetyManagerSequence};

/// Kick every 8 cycles (80 ms at the 10 ms safety cycle).
const WATCHDOG_CYCLIC_COUNTER: u16 = 8;

/// Reports its cycle to the supervisor and services the watchdog.
pub struct SafetyManager {
    counter: Cell<u16>,
}

// SAFETY: the counter is only touched by `cyclic`, on the safety context.
unsafe impl Sync for SafetyManager {}

/// The `safetyManager` object of `SafetySystem.cpp`.
pub static SAFETY_MANAGER: SafetyManager = SafetyManager::new();

impl SafetyManager {
    /// Initializes the counter used for cyclic checks with 0.
    pub const fn new() -> Self {
        Self { counter: Cell::new(0) }
    }

    /// Checks whether the previous reset was caused by the IWDG watchdog and clears the
    /// reset flag. It is called from the safety task.
    pub fn init(&self) {
        log_debug!(SAFETY, b"SafetyManager initialized");
        if watchdog::is_reset_from_watchdog() {
            log_warn!(SAFETY, b"Previous reset was caused by IWDG watchdog");
            watchdog::clear_reset_flag();
        }
    }

    /// Enables the IWDG watchdog (250 ms timeout). Called once the cyclic scheduler is
    /// running, so the timeout cannot fire before the first kick.
    pub fn run(&self) {
        watchdog::enable_watchdog(watchdog::DEFAULT_TIMEOUT);
        log_debug!(SAFETY, b"IWDG watchdog enabled (250ms timeout)");
    }

    /// Nothing to do.
    pub fn shutdown(&self) {}

    /// Reports the enter/leave sequence checkpoints to the SafeSupervisor and services
    /// the watchdog every 8th cycle.
    pub fn cyclic(&self) {
        let supervisor = &SAFE_SUPERVISOR;
        supervisor.safety_manager_sequence_monitor.hit(SafetyManagerSequence::SafetyManagerEnter);
        let counter = self.counter.get().wrapping_add(1);
        self.counter.set(counter);
        if counter >= WATCHDOG_CYCLIC_COUNTER {
            self.counter.set(0);
            watchdog::service_watchdog();
        }
        supervisor.safety_manager_sequence_monitor.hit(SafetyManagerSequence::SafetyManagerLeave);
    }
}

impl Default for SafetyManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use freertos_ffi::host::Hooks;

    use super::*;

    struct Watchdog {
        services: AtomicU32,
        clears: AtomicU32,
        enables: AtomicU32,
    }

    impl Hooks for Watchdog {
        fn watchdog_service(&self) {
            self.services.fetch_add(1, Ordering::Relaxed);
        }
        fn watchdog_is_reset_from_watchdog(&self) -> bool {
            true
        }
        fn watchdog_clear_reset_flag(&self) {
            self.clears.fetch_add(1, Ordering::Relaxed);
        }
        fn watchdog_enable(&self, timeout_ms: u32) {
            assert_eq!(timeout_ms, 250);
            self.enables.fetch_add(1, Ordering::Relaxed);
        }
    }

    static WATCHDOG: Watchdog = Watchdog {
        services: AtomicU32::new(0),
        clears: AtomicU32::new(0),
        enables: AtomicU32::new(0),
    };

    #[test]
    fn the_watchdog_is_serviced_every_eighth_cycle() {
        let _serial = crate::test_support::serial();
        freertos_ffi::host::install(&WATCHDOG);
        WATCHDOG.services.store(0, Ordering::Relaxed);
        let cut = SafetyManager::new();
        for _ in 0..7 {
            cut.cyclic();
        }
        assert_eq!(WATCHDOG.services.load(Ordering::Relaxed), 0);
        cut.cyclic();
        assert_eq!(WATCHDOG.services.load(Ordering::Relaxed), 1);
        for _ in 0..16 {
            cut.cyclic();
        }
        assert_eq!(WATCHDOG.services.load(Ordering::Relaxed), 3);
        freertos_ffi::host::reset();
    }

    #[test]
    fn init_clears_the_flag_of_a_watchdog_reset_and_run_enables_the_watchdog() {
        let _serial = crate::test_support::serial();
        freertos_ffi::host::install(&WATCHDOG);
        let cut = SafetyManager::new();
        cut.init();
        assert_eq!(WATCHDOG.clears.swap(0, Ordering::Relaxed), 1);
        cut.run();
        assert_eq!(WATCHDOG.enables.swap(0, Ordering::Relaxed), 1);
        cut.shutdown();
        freertos_ffi::host::reset();
    }
}
