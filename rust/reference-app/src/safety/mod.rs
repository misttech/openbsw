// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The safety parts of the application: the supervisor, ported from
//! `executables/referenceApp/safety/safeSupervisor`, and the NUCLEO-G474RE's safety
//! manager, ported from `platforms/nucleo_g474re/safety/safeLifecycle`.

pub mod safe_supervisor;
pub mod safety_manager;
