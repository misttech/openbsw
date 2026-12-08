// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Service 0x14: the port of
//! `services/cleardiagnosticinformation/ClearDiagnosticInformation.h`.

use crate::codes::{DiagReturnCode, ServiceId};
use crate::connection::IncomingDiagConnection;
use crate::job::{DiagJob, JobBase, Request, Service, request_byte};
use crate::session::DiagSessionMask;

/// ClearDiagnosticInformation: a three-byte groupOfDTC, of which only "all DTCs" is
/// answered.
pub struct ClearDiagnosticInformation {
    service: Service,
}

impl ClearDiagnosticInformation {
    const EXPECTED_REQUEST_LENGTH: u8 = 3;
    const RESPONSE_LENGTH: u8 = 0;
    const GROUP_ALL_DTCS: u32 = 0xFF_FFFF;

    /// The service.
    pub const fn new() -> Self {
        Self {
            service: Service::with_lengths(
                ServiceId::CLEAR_DIAGNOSTIC_INFORMATION,
                Self::EXPECTED_REQUEST_LENGTH,
                Self::RESPONSE_LENGTH,
                DiagSessionMask::ALL_SESSIONS,
            )
            .with_default_return_code(DiagReturnCode::IsoRequestOutOfRange),
        }
    }
}

impl Default for ClearDiagnosticInformation {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagJob for ClearDiagnosticInformation {
    fn base(&self) -> &JobBase {
        self.service.base()
    }

    fn verify(&self, request: Request<'_>) -> DiagReturnCode {
        self.service.verify(request)
    }

    fn process(
        &'static self,
        connection: &'static IncomingDiagConnection,
        request: Request<'_>,
    ) -> DiagReturnCode {
        let group_of_dtc = (u32::from(request_byte(request, 0)) << 16)
            | (u32::from(request_byte(request, 1)) << 8)
            | u32::from(request_byte(request, 2));
        match group_of_dtc {
            Self::GROUP_ALL_DTCS => {
                // Demo: clear all DTCs. Real DTC clearing is project-specific and is not
                // implemented in this reference file.
                let response = connection.release_request_get_response();
                let _ = connection.send_positive_response_internal(response.length() as u16, self);
                DiagReturnCode::Ok
            }
            // Additional groupOfDTC values (e.g. powertrain, chassis, body, network) are
            // reserved for a project-specific DEM implementation.
            _ => DiagReturnCode::IsoRequestOutOfRange,
        }
    }
}

// Ported from ClearDiagnosticInformationTest.cpp.
#[cfg(test)]
mod tests {
    extern crate std;

    use std::boxed::Box;

    use super::*;
    use crate::job::set_default_diag_session_manager;
    use crate::job::tests::{SESSION_MANAGER, cells, message, new_connection, serial};
    use crate::session::mock::APPLICATION_DEFAULT_SESSION;

    fn execute(request_bytes: &[u8]) -> DiagReturnCode {
        set_default_diag_session_manager(Some(&SESSION_MANAGER));
        SESSION_MANAGER.reset(&APPLICATION_DEFAULT_SESSION);
        let cut: &'static ClearDiagnosticInformation =
            Box::leak(Box::new(ClearDiagnosticInformation::new()));
        let request = message(8);
        request.append(request_bytes);
        request.set_payload_length(request_bytes.len() as u16);
        cut.execute(new_connection(request), cells(request_bytes))
    }

    #[test]
    fn execute_with_group_all_dtcs_should_return_diag_return_code_ok() {
        let _guard = serial();
        assert_eq!(execute(&[0x14, 0xFF, 0xFF, 0xFF]), DiagReturnCode::Ok);
    }

    #[test]
    fn execute_with_unsupported_group_should_return_iso_request_out_of_range() {
        let _guard = serial();
        assert_eq!(execute(&[0x14, 0x12, 0x34, 0x56]), DiagReturnCode::IsoRequestOutOfRange);
    }

    #[test]
    fn execute_with_powertrain_group_should_return_iso_request_out_of_range() {
        let _guard = serial();
        assert_eq!(execute(&[0x14, 0x00, 0x00, 0x00]), DiagReturnCode::IsoRequestOutOfRange);
    }

    #[test]
    fn execute_with_invalid_length_should_return_iso_invalid_format() {
        let _guard = serial();
        assert_eq!(execute(&[0x14, 0xFF, 0xFF]), DiagReturnCode::IsoInvalidFormat);
    }
}
