// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The port of `DemoClearDtc.h` and `.cpp`.

use openbsw_uds::{
    DiagJob, DiagReturnCode, DiagSessionMask, IncomingDiagConnection, JobBase, Request, Service,
    ServiceId, request_byte,
};

use crate::DemoDtcManager;

/// ClearDiagnosticInformation (SID 0x14).
///
/// Accepts a 3-byte groupOfDTC value: 0xFFFFFF clears all DTCs; any other value clears
/// only the single DTC whose number matches exactly. ISO 14229 group ranges (e.g. the
/// powertrain group) are not implemented.
pub struct DemoClearDtc {
    service: Service,
    dtc_manager: &'static DemoDtcManager,
}

impl DemoClearDtc {
    /// The service over `dtc_manager`.
    pub const fn new(dtc_manager: &'static DemoDtcManager) -> Self {
        Self {
            service: Service::with_lengths(
                ServiceId::CLEAR_DIAGNOSTIC_INFORMATION,
                3,
                0,
                DiagSessionMask::ALL_SESSIONS,
            ),
            dtc_manager,
        }
    }
}

impl DiagJob for DemoClearDtc {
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
        if request.len() < 3 {
            return DiagReturnCode::IsoInvalidFormat;
        }
        let group_of_dtc = (u32::from(request_byte(request, 0)) << 16)
            | (u32::from(request_byte(request, 1)) << 8)
            | u32::from(request_byte(request, 2));
        self.dtc_manager.clear_by_group(group_of_dtc);
        let response = connection.release_request_get_response();
        let _ = connection.send_positive_response_internal(response.length() as u16, self);
        forkpoint::assert_reachable!("uds: dtcs are cleared");
        DiagReturnCode::Ok
    }
}
