// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Service 0x19: the port of `services/readdtcinformation/ReadDTCInformation.h`.

use crate::codes::{DiagReturnCode, ServiceId};
use crate::connection::IncomingDiagConnection;
use crate::job::{DiagJob, JobBase, Request, Service};
use crate::session::DiagSessionMask;

/// ReadDTCInformation: answers reportDTCByStatusMask with one fixed DTC; the other
/// subfunctions are not supported.
pub struct ReadDTCInformation {
    service: Service,
}

impl ReadDTCInformation {
    /// reportDTCByStatusMask.
    pub const REPORT_DTC_BY_STATUS_MASK: u8 = 0x02;
    /// reportDTCSnapshotRecordByDTCNumber.
    pub const REPORT_DTC_SNAPSHOT_RECORD_BY_DTC_NUMBER: u8 = 0x04;
    /// reportDTCExtendedDataRecordByDTCNumber.
    pub const REPORT_DTC_EXTENDED_DATA_RECORD_BY_DTC_NUMBER: u8 = 0x06;
    /// reportSupportedDTCs.
    pub const REPORT_SUPPORTED_DTCS: u8 = 0x0A;

    /// The service.
    pub const fn new() -> Self {
        Self {
            service: Service::new(ServiceId::READ_DTC_INFORMATION, DiagSessionMask::ALL_SESSIONS)
                .with_default_return_code(DiagReturnCode::IsoSubfunctionNotSupported),
        }
    }
}

impl Default for ReadDTCInformation {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagJob for ReadDTCInformation {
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
        // The C++ reads the subfunction of a request without one from the buffer behind
        // the request; here such a request names no supported subfunction.
        let Some(sub_function) = request.first().map(core::cell::Cell::get) else {
            return DiagReturnCode::IsoSubfunctionNotSupported;
        };
        match sub_function {
            Self::REPORT_DTC_BY_STATUS_MASK => {
                if request.len() < 2 {
                    return DiagReturnCode::IsoInvalidFormat;
                }
                // DTCStatusAvailabilityMask, then DTC 0x123456 with status 0x09.
                let dtc_data = [0xFF, 0x12, 0x34, 0x56, 0x09];
                let response = connection.release_request_get_response();
                let _ = response.append_u8(sub_function);
                let _ = response.append_data(&dtc_data);
                let _ = connection.send_positive_response_internal(response.length() as u16, self);
                DiagReturnCode::Ok
            }
            _ => DiagReturnCode::IsoSubfunctionNotSupported,
        }
    }
}

// Ported from ReadDTCInformationTest.cpp.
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
        let cut: &'static ReadDTCInformation = Box::leak(Box::new(ReadDTCInformation::new()));
        let request = message(16);
        request.append(request_bytes);
        request.set_payload_length(request_bytes.len() as u16);
        cut.execute(new_connection(request), cells(request_bytes))
    }

    #[test]
    fn execute_with_subfunction_0x02_and_valid_status_mask_should_return_ok() {
        let _guard = serial();
        assert_eq!(execute(&[0x19, 0x02, 0xFF]), DiagReturnCode::Ok);
    }

    #[test]
    fn execute_with_subfunction_0x02_without_status_mask_should_return_iso_invalid_format() {
        let _guard = serial();
        assert_eq!(execute(&[0x19, 0x02]), DiagReturnCode::IsoInvalidFormat);
    }

    #[test]
    fn execute_with_subfunction_0x04_should_return_iso_subfunction_not_supported() {
        let _guard = serial();
        assert_eq!(execute(&[0x19, 0x04, 0xFF]), DiagReturnCode::IsoSubfunctionNotSupported);
    }

    #[test]
    fn execute_with_subfunction_0x06_should_return_iso_subfunction_not_supported() {
        let _guard = serial();
        assert_eq!(execute(&[0x19, 0x06, 0xFF]), DiagReturnCode::IsoSubfunctionNotSupported);
    }

    #[test]
    fn execute_with_subfunction_0x0a_should_return_iso_subfunction_not_supported() {
        let _guard = serial();
        assert_eq!(execute(&[0x19, 0x0A, 0xFF]), DiagReturnCode::IsoSubfunctionNotSupported);
    }

    #[test]
    fn execute_with_unsupported_subfunction_should_return_iso_subfunction_not_supported() {
        let _guard = serial();
        assert_eq!(execute(&[0x19, 0x00, 0xFF]), DiagReturnCode::IsoSubfunctionNotSupported);
    }
}
