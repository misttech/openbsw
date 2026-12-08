// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The port of `DemoControlDtcSetting.h` and `.cpp`.

use openbsw_uds::{
    DiagJob, DiagReturnCode, DiagSessionMask, IncomingDiagConnection, JobBase, Request, Service,
    ServiceId, request_byte,
};

use crate::DemoDtcManager;

const SF_ON: u8 = 0x01;
const SF_OFF: u8 = 0x02;

/// ControlDTCSetting (SID 0x85).
///   Subfunction 0x01 = ON  (enable DTC recording)
///   Subfunction 0x02 = OFF (disable DTC recording)
pub struct DemoControlDtcSetting {
    service: Service,
    dtc_manager: &'static DemoDtcManager,
}

impl DemoControlDtcSetting {
    /// The service over `dtc_manager`.
    pub const fn new(dtc_manager: &'static DemoDtcManager) -> Self {
        Self {
            service: Service::with_lengths(
                ServiceId::CONTROL_DTC_SETTING,
                1,
                1,
                DiagSessionMask::ALL_SESSIONS,
            ),
            dtc_manager,
        }
    }
}

impl DiagJob for DemoControlDtcSetting {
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
        if request.is_empty() {
            return DiagReturnCode::IsoInvalidFormat;
        }
        let sub_function = request_byte(request, 0);
        if sub_function == SF_ON {
            self.dtc_manager.set_dtc_setting_enabled(true);
        } else if sub_function == SF_OFF {
            self.dtc_manager.set_dtc_setting_enabled(false);
        } else {
            return DiagReturnCode::IsoSubfunctionNotSupported;
        }
        let response = connection.release_request_get_response();
        let _ = response.append_u8(sub_function);
        let _ = connection.send_positive_response_internal(response.length() as u16, self);
        forkpoint::assert_reachable!("uds: the dtc setting is controlled");
        DiagReturnCode::Ok
    }
}
