// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The application's lifecycle components, ported from `application/src/systems/*.cpp`
//! and, for the CAN system, from `platforms/nucleo_g474re/main/src/systems/CanSystem.cpp`.

pub mod can;
pub mod demo;
pub mod runtime;
pub mod safety;
pub mod sysadmin;
pub mod transport;
