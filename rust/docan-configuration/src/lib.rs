// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Port of the referenceApp's DoCAN pieces under `executables/referenceApp/application`:
//! the application-level configuration and wiring of four ISO 15765-2 addressing schemes on
//! one CAN bus.
//!
//! - [`config`]: the constants and compile-time checks of `config/DoCanConfig.h`.
//! - [`DoCanMultiAddressingTransportLayer`]: the one layer the transport router sees, which
//!   sends through the layer of the tester's addressing scheme, with the
//!   [`NormalFixedFunctionalAddressRemapper`] that turns the functional address 0x33 into
//!   0xDF.
//! - [`DoCanSystem`]: the lifecycle component that owns the codecs, filters, transceivers
//!   and layers, and the [`TransportSystem`] it registers with.
//!
//! The feature `obd-uds-addressing` (on by default) is the platform option
//! `PLATFORM_SUPPORT_OBD_UDS_ADDRESSING`.

#![no_std]
#![warn(missing_docs)]

pub mod config;
mod multi_addressing;
mod system;

pub use multi_addressing::{
    DoCanMultiAddressingTransportLayer, NormalFixedFunctionalAddressRemapper,
};
pub use system::{DoCanSystem, NUM_CAN_TRANSPORT_LAYERS, TransportSystem};
