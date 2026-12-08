// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Port of `executables/referenceApp/udsConfiguration`: what the reference application
//! configures the UDS library with.
//!
//! - [`session`]: the diagnostic sessions and their transitions (`session/DiagSession.h`
//!   and `.cpp`), with the application-level programming session of
//!   `PLATFORM_SUPPORT_PROGRAMMING_SESSION` behind the `programming-session` feature.
//! - [`uds_config`]: the constants of `UdsConfig.h`.
//! - [`UdsLifecycleConnector`], from `UdsLifecycleConnector.h`.
//! - [`DummySessionPersistence`], from `DummySessionPersistence.h`.

#![no_std]
#![warn(missing_docs)]

pub mod session;

use openbsw_uds::services::DiagnosticSessionControl;
use openbsw_uds::{SessionPersistence, ShutdownType};

pub use session::{
    ALL_SESSIONS, APPLICATION_DEFAULT_SESSION, APPLICATION_EXTENDED_SESSION,
    APPLICATION_EXTENDED_SESSION_MASK, DIAG_SESSIONS, PROGRAMMING_SESSION,
};

/// The constants of `UdsConfig.h`. The library reads some of them; those are defined in
/// `openbsw_uds::uds_config`, since the library cannot depend on this crate, and are
/// re-exported here beside the rest.
pub mod uds_config {
    pub use openbsw_uds::uds_config::*;

    /// `UdsVmsConstants::MAX_BLOCK_LENGTH`.
    pub const MAX_BLOCK_LENGTH: u16 = 4090;
    /// `UdsVmsConstants::ERASE_MEMORY_TIME`.
    pub const ERASE_MEMORY_TIME: u16 = 120;
    /// `UdsVmsConstants::CHECK_MEMORY_TIME`.
    pub const CHECK_MEMORY_TIME: u16 = 15;
    /// `UdsVmsConstants::BOOTLOADER_INSTALLATION_TIME`.
    pub const BOOTLOADER_INSTALLATION_TIME: u16 = 40;
    /// `UdsVmsConstants::AUTHENTICATION_TIME`.
    pub const AUTHENTICATION_TIME: u16 = 5;
    /// `UdsVmsConstants::RESET_TIME`.
    pub const RESET_TIME: u16 = 10;
    /// `UdsVmsConstants::TRANSFER_DATA_TIME`.
    pub const TRANSFER_DATA_TIME: u16 = 60;
}

/// The reference application's side of a mode change: every change is possible and
/// accepted, and nothing happens. The C++ constructor takes the lifecycle manager and
/// ignores it.
#[derive(Debug, Default)]
pub struct UdsLifecycleConnector;

impl UdsLifecycleConnector {
    /// The connector.
    pub const fn new() -> Self {
        Self
    }
}

impl openbsw_uds::UdsLifecycleConnector for UdsLifecycleConnector {
    fn is_mode_change_possible(&self) -> bool {
        true
    }

    fn request_powerdown(&self, _rapid: bool, _time: &mut u8) -> bool {
        true
    }

    fn request_shutdown(&self, _shutdown_type: ShutdownType, _timeout: u32) -> bool {
        true
    }
}

/// A session persistence that reads and writes nothing.
#[derive(Debug, Default)]
pub struct DummySessionPersistence;

impl DummySessionPersistence {
    /// The persistence.
    pub const fn new() -> Self {
        Self
    }
}

impl SessionPersistence for DummySessionPersistence {
    fn read_session(&self, _session_control: &'static DiagnosticSessionControl) {}

    fn write_session(&self, _session_control: &'static DiagnosticSessionControl, _session: u8) {}
}

#[cfg(test)]
mod tests {
    use openbsw_uds::UdsLifecycleConnector as _;

    use super::*;

    #[test]
    fn the_connector_accepts_everything() {
        let cut = UdsLifecycleConnector::new();
        let mut time = 7;
        assert!(cut.is_mode_change_possible());
        assert!(cut.request_powerdown(true, &mut time));
        assert_eq!(time, 7);
        assert!(cut.request_shutdown(ShutdownType::HardReset, 1000));
    }

    #[test]
    fn the_constants_are_those_of_uds_config_h() {
        assert_eq!(uds_config::TESTER_PRESENT_TIMEOUT_MS, 5000);
        assert_eq!(uds_config::BUSY_MESSAGE_EXTRA_BYTES, 7);
        assert_eq!(uds_config::PROGRAMMING_DIAG_RESPONSE_PENDING, 5000);
        assert_eq!(uds_config::RESET_TIME_HARD, 1000);
        assert_eq!(uds_config::MAX_BLOCK_LENGTH, 4090);
    }
}
