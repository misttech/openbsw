// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Port of the reference application's own UDS jobs, `application/src/uds/*.cpp` and
//! `application/include/uds/*.h`: the services registered with
//! `PLATFORM_SUPPORT_UDS_DEMO_SERVICES`, and `ReadIdentifierPot`.
//!
//! - [`DemoDtcManager`]: sixteen DTC slots in memory.
//! - [`DemoClearDtc`] (0x14), [`DemoReadDtcInfo`] (0x19), [`DemoControlDtcSetting`]
//!   (0x85): the DTC services over the manager.
//! - [`DemoSecurityAccess`] (0x27): seed and key.
//! - [`DemoRoutine`]: a routine that answers start, stop and requestResults.
//! - [`DemoWriteVin`]: WriteDataByIdentifier of a variable-length VIN.
//! - [`ReadIdentifierPot`]: ReadDataByIdentifier 0xCF02, the potentiometer.
//!
//! The jobs' state changes on the diagnostic context only, as the C++ members do.

#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

mod demo_clear_dtc;
mod demo_control_dtc_setting;
mod demo_dtc_manager;
mod demo_read_dtc_info;
mod demo_routine;
mod demo_security_access;
mod demo_write_vin;
mod read_identifier_pot;

pub use demo_clear_dtc::DemoClearDtc;
pub use demo_control_dtc_setting::DemoControlDtcSetting;
pub use demo_dtc_manager::{DemoDtcManager, DtcEntry};
pub use demo_read_dtc_info::DemoReadDtcInfo;
pub use demo_routine::DemoRoutine;
pub use demo_security_access::DemoSecurityAccess;
pub use demo_write_vin::DemoWriteVin;
pub use read_identifier_pot::ReadIdentifierPot;
