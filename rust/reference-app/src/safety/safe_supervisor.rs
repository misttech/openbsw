// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The safety supervisor, ported from `safeSupervisor/SafeSupervisor.cpp` for a platform
//! without I/O: the handler of every safety monitor. Most events are fatal: the
//! supervisor enters limp home, prints the event and resets the microcontroller.

use core::cell::Cell;

use openbsw_async::Lock;
use openbsw_async_freertos::LockType;
use openbsw_bsp_stm32::{Stm32Stdio, software_system_reset};
use openbsw_safe_monitor::{Checkpoint, DefaultMutex, Handler, Sequence, Trigger, Value};
use openbsw_util::format::StringWriter;
use openbsw_util::log_error;
use openbsw_util::stream::StdoutStream;

use crate::logger::SAFETY;

/// What a monitor reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Event {
    /// The safety manager's checkpoints were hit out of order.
    SafetyManagerSequenceDeviation,
    /// The watchdog's startup check failed.
    WatchdogStartupCheckFailure,
    /// The safe watchdog's checkpoints were hit out of order.
    SafeWatchdogSequenceDeviation,
    /// The watchdog is not configured as expected.
    SafeWatchdogConfigurationError,
    /// The watchdog was not serviced in time.
    SafeWatchdogServiceDeviation,
    /// The MPU was unlocked when the safety manager was entered.
    MpuUnlockedOnSafetyManagerEntry,
    /// The MPU was locked when the safety manager was left.
    MpuLockedOnSafetyManagerExit,
    /// A DMA or ECC integrity error.
    IntegrityEventDmaEccError,
    /// The ROM check failed.
    RomCheckFailure,
    /// The MPU is not enabled.
    MpuNotEnabled,
    /// An MPU region is not configured as expected.
    MpuConfigurationError,
    /// The ADC reference is out of range.
    AdcReferenceError,
    /// An internal supply is out of range.
    InternalSuppliesError,
    /// A register does not hold its expected value.
    CheckRegisterError,
    /// A register is not locked.
    LockRegisterError,
}

/// The checkpoints of the safety manager's cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SafetyManagerSequence {
    /// The cycle began.
    SafetyManagerEnter,
    /// The cycle ended.
    SafetyManagerLeave,
}

impl Checkpoint for SafetyManagerSequence {
    fn next(self) -> Self {
        Self::SafetyManagerLeave
    }
}

/// The checkpoints of a section that is entered and left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnterLeaveSequence {
    /// The section was entered.
    Enter,
    /// The section was left.
    Leave,
}

impl Checkpoint for EnterLeaveSequence {
    fn next(self) -> Self {
        Self::Leave
    }
}

/// `SafeSupervisor::SafetyManagerSequenceMonitor`.
pub type SafetyManagerSequenceMonitor = Sequence<SafeSupervisor, Event, SafetyManagerSequence>;
/// `SafeSupervisor::TriggerMonitor`.
pub type TriggerMonitor = Trigger<SafeSupervisor, Event, DefaultMutex, u32>;
/// `SafeSupervisor::SequenceMonitor`.
pub type SequenceMonitor = Sequence<SafeSupervisor, Event, EnterLeaveSequence>;
/// `SafeSupervisor::ValueMonitor`.
pub type ValueMonitor = Value<SafeSupervisor, Event, bool>;

/// The handler of the safety monitors, which it owns.
pub struct SafeSupervisor {
    /// The order of the safety manager's cycle.
    pub safety_manager_sequence_monitor: SafetyManagerSequenceMonitor,
    /// The watchdog's startup check.
    pub watchdog_startup_check_monitor: TriggerMonitor,
    /// The order of the safe watchdog's cycle.
    pub safe_watchdog_sequence_monitor: SequenceMonitor,
    /// The watchdog's configuration.
    pub safe_watchdog_config_monitor: ValueMonitor,
    /// The watchdog's service interval.
    pub service_watchdog_monitor: TriggerMonitor,
    /// The MPU's lock state when the safety manager is entered.
    pub mpu_status_check_on_enter_monitor: ValueMonitor,
    /// The MPU's lock state when the safety manager is left.
    pub mpu_status_check_on_leave_monitor: ValueMonitor,
    /// DMA and ECC integrity.
    pub dma_ecc_monitor: TriggerMonitor,
    /// The ROM check.
    pub rom_check_monitor: TriggerMonitor,
    /// Whether the MPU is enabled.
    pub mpu_enable_monitor: TriggerMonitor,
    /// The MPU's regions; the context is the failed region.
    pub mpu_config_monitor: TriggerMonitor,
    /// The ADC reference.
    pub adc_reference_monitor: TriggerMonitor,
    /// The internal supplies.
    pub internal_supplies_monitor: TriggerMonitor,
    /// The checked registers.
    pub check_register_monitor: TriggerMonitor,
    /// The locked registers; the context is the failed register's id.
    pub lock_register_monitor: TriggerMonitor,
    limp_home: Cell<bool>,
}

// SAFETY: the limp home state is changed by `handle`, which runs with interrupts
// suspended, or by the safety context.
unsafe impl Sync for SafeSupervisor {}

/// The one supervisor (`safeSupervisorConstructor`). The C++ constructs it explicitly at
/// the start of `main`; a `static` is constructed before that.
pub static SAFE_SUPERVISOR: SafeSupervisor = SafeSupervisor::new(&SAFE_SUPERVISOR);

impl SafeSupervisor {
    /// A supervisor in limp home, given its own `'static` address, which its monitors
    /// report to (the C++ members are constructed with `*this`).
    pub const fn new(this: &'static SafeSupervisor) -> Self {
        Self {
            safety_manager_sequence_monitor: Sequence::new(
                this,
                Event::SafetyManagerSequenceDeviation,
                SafetyManagerSequence::SafetyManagerEnter,
                SafetyManagerSequence::SafetyManagerLeave,
            ),
            watchdog_startup_check_monitor: Trigger::with_context(
                this,
                Event::WatchdogStartupCheckFailure,
                0,
            ),
            safe_watchdog_sequence_monitor: Sequence::new(
                this,
                Event::SafeWatchdogSequenceDeviation,
                EnterLeaveSequence::Enter,
                EnterLeaveSequence::Leave,
            ),
            safe_watchdog_config_monitor: Value::new(
                this,
                Event::SafeWatchdogConfigurationError,
                true,
            ),
            service_watchdog_monitor: Trigger::with_context(
                this,
                Event::SafeWatchdogServiceDeviation,
                0,
            ),
            mpu_status_check_on_enter_monitor: Value::new(
                this,
                Event::MpuUnlockedOnSafetyManagerEntry,
                true,
            ),
            mpu_status_check_on_leave_monitor: Value::new(
                this,
                Event::MpuLockedOnSafetyManagerExit,
                false,
            ),
            dma_ecc_monitor: Trigger::with_context(this, Event::IntegrityEventDmaEccError, 0),
            rom_check_monitor: Trigger::with_context(this, Event::RomCheckFailure, 0),
            mpu_enable_monitor: Trigger::with_context(this, Event::MpuNotEnabled, 0),
            mpu_config_monitor: Trigger::with_context(this, Event::MpuConfigurationError, 0),
            adc_reference_monitor: Trigger::with_context(this, Event::AdcReferenceError, 0),
            internal_supplies_monitor: Trigger::with_context(this, Event::InternalSuppliesError, 0),
            check_register_monitor: Trigger::with_context(this, Event::CheckRegisterError, 0),
            lock_register_monitor: Trigger::with_context(this, Event::LockRegisterError, 0),
            limp_home: Cell::new(true),
        }
    }

    /// Nothing to do yet (the C++ is to read and clear the no-init RAM).
    pub fn init(&self) {}

    /// The supervisor (`SafeSupervisor::getInstance`).
    pub fn instance() -> &'static SafeSupervisor {
        &SAFE_SUPERVISOR
    }

    /// Enter limp home.
    pub fn enter_limp_home(&self) {
        self.limp_home.set(true);
    }

    /// Leave limp home.
    pub fn leave_limp_home(&self) {
        self.limp_home.set(false);
    }

    /// Whether the supervisor is in limp home.
    pub fn in_limp_home_state(&self) -> bool {
        self.limp_home.get()
    }

    /// Handle `event`: log it and, unless it is one of the three that are not fatal,
    /// enter limp home, print it and reset the microcontroller.
    ///
    /// The log entries of a fatal event stay in the log buffer and are only written out
    /// by the idle task, which never runs again because of the reset. The event is
    /// printed synchronously (polled UART) as well, so that a safety reset is never
    /// silent.
    pub fn handle_event(&self, event: Event) {
        let _lock = LockType::lock();
        match event {
            Event::SafetyManagerSequenceDeviation => {
                log_error!(SAFETY, b"Event: SAFETY_MANAGER_SEQUENCE_DEVIATION");
            }
            Event::WatchdogStartupCheckFailure => {
                log_error!(SAFETY, b"Event: WATCHDOG_STARTUP_CHECK_FAILURE");
                return;
            }
            Event::SafeWatchdogSequenceDeviation => {
                log_error!(SAFETY, b"Event: SAFE_WATCHDOG_SEQUENCE_DEVIATION");
            }
            Event::SafeWatchdogConfigurationError => {
                log_error!(SAFETY, b"Event: SAFE_WATCHDOG_CONFIGURATION_ERROR");
            }
            Event::SafeWatchdogServiceDeviation => {
                log_error!(SAFETY, b"Event: SAFE_WATCHDOG_SERVICE_DEVIATION");
            }
            Event::MpuUnlockedOnSafetyManagerEntry => {
                log_error!(SAFETY, b"Event: MPU_UNLOCKED_ON_SAFETY_MANAGER_ENTRY");
            }
            Event::MpuLockedOnSafetyManagerExit => {
                log_error!(SAFETY, b"Event: MPU_LOCKED_ON_SAFETY_MANAGER_EXIT");
            }
            Event::IntegrityEventDmaEccError => {
                log_error!(SAFETY, b"Event: INTEGRITY_EVENT_DMA_ECC_ERROR, System Reset");
            }
            Event::RomCheckFailure => {
                log_error!(SAFETY, b"Event: ROM_CHECK_FAILURE");
                return;
            }
            Event::MpuNotEnabled => {
                log_error!(SAFETY, b"Event: MPU_NOT_ENABLED");
            }
            Event::MpuConfigurationError => {
                let region = self.mpu_config_monitor.context();
                log_error!(SAFETY, b"Event: MPU_CONFIGURATION_ERROR, failed region: %d", region);
            }
            Event::AdcReferenceError => {
                log_error!(SAFETY, b"Event: ADC_REFERENCE_ERROR");
            }
            Event::InternalSuppliesError => {
                log_error!(SAFETY, b"Event: INTERNAL_SUPPLIES_ERROR");
            }
            Event::CheckRegisterError => {
                log_error!(SAFETY, b"Event: CHECK_REGISTER_ERROR");
                // This is not a fatal error, so we do not enter limp home or reset the MCU.
                return;
            }
            Event::LockRegisterError => {
                let reg_id = self.lock_register_monitor.context();
                log_error!(SAFETY, b"Event: LOCK_REGISTER_ERROR, failed register id: %d", reg_id);
            }
        }
        self.enter_limp_home();
        StringWriter::new(&mut StdoutStream::new(&Stm32Stdio))
            .printf(b"SafeSupervisor: fatal event %u, resetting\r\n", &[(event as u8).into()]);
        // reset the MCU
        software_system_reset();
    }
}

impl Handler<Event> for SafeSupervisor {
    fn handle(&self, event: &Event) {
        self.handle_event(*event);
    }
}

#[cfg(test)]
mod tests {
    use std::boxed::Box;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Mutex;
    use std::vec::Vec;

    use freertos_ffi::host::Hooks;

    use super::*;

    struct Terminal(Mutex<Vec<u8>>);

    impl Hooks for Terminal {
        fn put_byte_to_stdout(&self, byte: u8) {
            self.0.lock().unwrap().push(byte);
        }
    }

    static TERMINAL: Terminal = Terminal(Mutex::new(Vec::new()));

    fn supervisor() -> &'static SafeSupervisor {
        let cut: &'static mut core::mem::MaybeUninit<SafeSupervisor> =
            Box::leak(Box::new(core::mem::MaybeUninit::uninit()));
        let address: *const SafeSupervisor = cut.as_ptr();
        // SAFETY: the supervisor is written before it is used; `new` only stores the
        // address its monitors report to.
        cut.write(SafeSupervisor::new(unsafe { &*address }))
    }

    /// Handle `event`; returns what was printed and whether the microcontroller was reset
    /// (on the host, a reset panics).
    fn handle(cut: &'static SafeSupervisor, trigger: impl FnOnce()) -> (Vec<u8>, bool) {
        let _serial = crate::test_support::serial();
        freertos_ffi::host::install(&TERMINAL);
        TERMINAL.0.lock().unwrap().clear();
        let reset = catch_unwind(AssertUnwindSafe(trigger)).is_err();
        freertos_ffi::host::reset();
        let _ = cut;
        (core::mem::take(&mut *TERMINAL.0.lock().unwrap()), reset)
    }

    #[test]
    fn the_supervisor_starts_in_limp_home() {
        let cut = supervisor();
        assert!(cut.in_limp_home_state());
        cut.leave_limp_home();
        assert!(!cut.in_limp_home_state());
        cut.enter_limp_home();
        assert!(cut.in_limp_home_state());
        cut.init();
        assert!(core::ptr::eq(SafeSupervisor::instance(), &SAFE_SUPERVISOR));
    }

    #[test]
    fn the_safety_manager_sequence_in_order_is_no_event() {
        let cut = supervisor();
        cut.leave_limp_home();
        let (printed, reset) = handle(cut, || {
            for _ in 0..3 {
                cut.safety_manager_sequence_monitor.hit(SafetyManagerSequence::SafetyManagerEnter);
                cut.safety_manager_sequence_monitor.hit(SafetyManagerSequence::SafetyManagerLeave);
            }
        });
        assert!(!reset);
        assert!(printed.is_empty());
        assert!(!cut.in_limp_home_state());
    }

    #[test]
    fn a_sequence_deviation_is_fatal() {
        let cut = supervisor();
        cut.leave_limp_home();
        let (printed, reset) = handle(cut, || {
            cut.safety_manager_sequence_monitor.hit(SafetyManagerSequence::SafetyManagerLeave);
        });
        assert!(reset);
        assert_eq!(printed, b"SafeSupervisor: fatal event 0, resetting\r\n");
        assert!(cut.in_limp_home_state());
    }

    #[test]
    fn the_three_events_that_are_not_fatal_only_log() {
        let cut = supervisor();
        cut.leave_limp_home();
        let (printed, reset) = handle(cut, || {
            cut.watchdog_startup_check_monitor.trigger();
            cut.rom_check_monitor.trigger();
            cut.check_register_monitor.trigger();
        });
        assert!(!reset);
        assert!(printed.is_empty());
        assert!(!cut.in_limp_home_state());
    }

    #[test]
    fn a_fatal_event_prints_its_number() {
        let cut = supervisor();
        let (printed, reset) = handle(cut, || cut.mpu_config_monitor.trigger_with(3));
        assert!(reset);
        assert_eq!(printed, b"SafeSupervisor: fatal event 10, resetting\r\n");
        assert_eq!(cut.mpu_config_monitor.context(), 3);
        let (printed, reset) = handle(cut, || cut.lock_register_monitor.trigger_with(7));
        assert!(reset);
        assert_eq!(printed, b"SafeSupervisor: fatal event 14, resetting\r\n");
    }

    #[test]
    fn the_value_monitors_expect_what_the_cpp_gives_them() {
        let cut = supervisor();
        let (_, reset) = handle(cut, || {
            cut.safe_watchdog_config_monitor.check(&true);
            cut.mpu_status_check_on_enter_monitor.check(&true);
            cut.mpu_status_check_on_leave_monitor.check(&false);
            cut.safe_watchdog_sequence_monitor.hit(EnterLeaveSequence::Enter);
            cut.safe_watchdog_sequence_monitor.hit(EnterLeaveSequence::Leave);
        });
        assert!(!reset);
        let (printed, reset) = handle(cut, || cut.mpu_status_check_on_leave_monitor.check(&true));
        assert!(reset);
        assert_eq!(printed, b"SafeSupervisor: fatal event 6, resetting\r\n");
    }
}
