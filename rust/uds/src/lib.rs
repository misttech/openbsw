// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Port of `libs/bsw/uds`, the ISO 14229 diagnostic layer, as it is on the branch this
//! crate sits on and as the reference application builds it (`UDS_ENABLE_OUTGOING` off).
//!
//! - [`codes`]: the service ids, the negative response codes ([`DiagReturnCode`]) and the
//!   message constants.
//! - [`session`]: the interface of a diagnostic session, session masks and the
//!   [`DiagSessionManager`] interface. The sessions themselves belong to the application
//!   (`udsConfiguration`), which hands them in as a [`DiagSessions`] table.
//! - [`authenticator`]: who may send a request.
//! - [`job`]: the tree of diagnostic jobs: [`DiagJob`], its [`JobBase`], the root, services,
//!   subfunctions and data identifier jobs.
//! - [`response`]: [`PositiveResponse`], the bytes a job appends to its answer.
//! - [`connection`]: [`IncomingDiagConnection`], one request from a tester and its answer.
//! - [`config`] and [`dispatcher`]: the configuration with its connection pool and send
//!   queue, and the [`DiagDispatcher`], the transport layer the router hands diagnostic
//!   requests to.
//! - [`services`] and [`jobs`]: the services and jobs the reference application
//!   constructs, and [`routine_control_option_parser`].
//! - [`uds_config`]: the application constants the library reads.
//! - [`UDS`]: the logger component.
//!
//! Requests are slices of the transport message's cells (`&[Cell<u8>]`), since the C++
//! clears the suppress-positive-response bit in the request buffer as it goes.
//! Not ported: outgoing diagnostic connections and their manager (compiled out of the
//! C++ unless `UDS_ENABLE_OUTGOING` is set), nested requests and
//! `MultipleReadDataByIdentifier`, the async job helpers, the resumable reset driver, the
//! authentication variants of the base classes, and the services the reference
//! application does not construct (`ControlDTCSetting`, `SecurityAccess`,
//! `InputOutputControlByIdentifier`, `SoftReset`, `PowerDown`,
//! `EnableRapidPowerShutdown`).

#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

pub mod authenticator;
pub mod codes;
pub mod config;
pub mod connection;
pub mod dispatcher;
pub mod job;
pub mod jobs;
pub mod lifecycle;
pub mod persistence;
pub mod response;
pub mod routine_control_option_parser;
pub mod services;
pub mod session;

use openbsw_util::logger::LoggerComponent;

pub use authenticator::{DEFAULT_DIAG_AUTHENTICATOR, DefaultDiagAuthenticator, DiagAuthenticator};
pub use codes::{ConnectionErrorCode, DiagCodes, DiagReturnCode, ServiceId};
pub use config::{DiagnosisConfiguration, TransportConfiguration};
pub use connection::IncomingDiagConnection;
pub use dispatcher::{DiagDispatcher, DispatcherControl};
pub use job::{
    DiagJob, DiagJobRoot, JobBase, JobErrorCode, Request, ResponseSendResult, Service, Subfunction,
    request_byte, set_default_diag_session_manager, set_diag_job_root,
};
pub use lifecycle::{ShutdownType, UdsLifecycleConnector};
pub use persistence::SessionPersistence;
pub use response::PositiveResponse;
pub use session::{
    DiagSession, DiagSessionChangedListener, DiagSessionManager, DiagSessionMask, DiagSessions,
    SessionListenerNode, SessionType,
};

/// The `UDS` logger component (`UdsLogger.h`).
pub static UDS: LoggerComponent = LoggerComponent::new();

/// The values of the application's `UdsConfig.h` the library reads. The C++ library
/// includes that header from the application's `udsConfiguration`; a Rust crate cannot
/// take constants from a crate that depends on it, so the reference application's values
/// are here and its configuration crate re-exports them.
pub mod uds_config {
    /// How long a non-default session lives without a TesterPresent
    /// (`UdsVmsConstants::TESTER_PRESENT_TIMEOUT_MS`).
    pub const TESTER_PRESENT_TIMEOUT_MS: u32 = 5000;
    /// Spare bytes behind the dispatcher's busy message
    /// (`UdsVmsConstants::BUSY_MESSAGE_EXTRA_BYTES`).
    pub const BUSY_MESSAGE_EXTRA_BYTES: usize = 7;
    /// The timeout used when the programming session in the bootloader is entered, since a
    /// tester connected via Ethernet may need more time to reconnect
    /// (`UdsConstants::TESTER_PRESENT_EXTENDED_TIMEOUT`), in ms.
    pub const TESTER_PRESENT_EXTENDED_TIMEOUT: u32 = 10000;
    /// P2 in the default session (`UdsConstants::DEFAULT_DIAG_RESPONSE_TIME`), in ms.
    pub const DEFAULT_DIAG_RESPONSE_TIME: u16 = 50;
    /// P2* in the default session (`UdsConstants::DEFAULT_DIAG_RESPONSE_PENDING`), in 10 ms.
    pub const DEFAULT_DIAG_RESPONSE_PENDING: u16 = 500;
    /// P2 in the programming session (`UdsConstants::PROGRAMMING_DIAG_RESPONSE_TIME`), in ms.
    pub const PROGRAMMING_DIAG_RESPONSE_TIME: u16 = 50;
    /// P2* in the programming session (`UdsConstants::PROGRAMMING_DIAG_RESPONSE_PENDING`),
    /// in 10 ms.
    pub const PROGRAMMING_DIAG_RESPONSE_PENDING: u16 = 5000;
    /// ECUReset HardReset, `11 01` (`UdsConstants::RESET_TIME_HARD`), in ms.
    pub const RESET_TIME_HARD: u16 = 1000;
    /// ECUReset SoftReset, `11 03` (`UdsConstants::RESET_TIME_SOFT`), in ms.
    pub const RESET_TIME_SOFT: u16 = 1000;
    /// ECUReset EnableRapidPowerShutdown, `11 04` (`UdsConstants::SHUTDOWN_TIME`), in ms.
    pub const SHUTDOWN_TIME: u8 = 10;
    /// The reset after a session change (`UdsConstants::RESET_TIME_DSC`), in ms.
    pub const RESET_TIME_DSC: u16 = 1000;
}
