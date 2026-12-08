// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The port of `DemoReadDtcInfo.h` and `.cpp`.

use openbsw_uds::{
    DiagJob, DiagReturnCode, DiagSessionMask, IncomingDiagConnection, JobBase, Request, Service,
    ServiceId, request_byte,
};

use crate::DemoDtcManager;

const SF_REPORT_NUM_BY_MASK: u8 = 0x01;
const SF_REPORT_BY_MASK: u8 = 0x02;
const SF_REPORT_SUPPORTED: u8 = 0x0A;

/// ISO 14229: DTC status availability mask (all bits supported).
const STATUS_AVAILABILITY_MASK: u8 = 0xFF;

/// Each serialized DTC record is 4 bytes: 3-byte DTC number + 1 status byte.
const DTC_BUFFER_SIZE: usize = DemoDtcManager::MAX_DTCS * 4;

/// ReadDTCInformation (SID 0x19).
///
/// Subfunctions:
///   0x01 = reportNumberOfDTCByStatusMask
///   0x02 = reportDTCByStatusMask
///   0x0A = reportSupportedDTC
pub struct DemoReadDtcInfo {
    service: Service,
    dtc_manager: &'static DemoDtcManager,
}

impl DemoReadDtcInfo {
    /// The service over `dtc_manager`.
    pub const fn new(dtc_manager: &'static DemoDtcManager) -> Self {
        Self {
            service: Service::new(ServiceId::READ_DTC_INFORMATION, DiagSessionMask::ALL_SESSIONS),
            dtc_manager,
        }
    }

    fn handle_report_number_by_status_mask(
        &'static self,
        connection: &'static IncomingDiagConnection,
        status_mask: u8,
    ) -> DiagReturnCode {
        let count = self.dtc_manager.count_by_status_mask(status_mask);
        let response = connection.release_request_get_response();
        let _ = response.append_u8(SF_REPORT_NUM_BY_MASK);
        let _ = response.append_u8(STATUS_AVAILABILITY_MASK);
        // DTC format identifier (ISO 14229-1 format).
        let _ = response.append_u8(0x01);
        // DTC count high/low.
        let _ = response.append_u8((count >> 8) as u8);
        let _ = response.append_u8(count as u8);
        let _ = connection.send_positive_response_internal(response.length() as u16, self);
        forkpoint::assert_reachable!("uds: dtc information is read");
        DiagReturnCode::Ok
    }

    /// Answer `sub_function` with the availability mask and `dtc_count` records of
    /// `dtc_buffer`.
    fn send_dtcs(
        &'static self,
        connection: &'static IncomingDiagConnection,
        sub_function: u8,
        dtc_buffer: &[u8; DTC_BUFFER_SIZE],
        dtc_count: usize,
    ) -> DiagReturnCode {
        let response = connection.release_request_get_response();
        let _ = response.append_u8(sub_function);
        let _ = response.append_u8(STATUS_AVAILABILITY_MASK);
        for &byte in &dtc_buffer[..dtc_count * 4] {
            let _ = response.append_u8(byte);
        }
        let _ = connection.send_positive_response_internal(response.length() as u16, self);
        forkpoint::assert_reachable!("uds: dtc information is read");
        DiagReturnCode::Ok
    }

    fn handle_report_by_status_mask(
        &'static self,
        connection: &'static IncomingDiagConnection,
        status_mask: u8,
    ) -> DiagReturnCode {
        let mut dtc_buffer = [0u8; DTC_BUFFER_SIZE];
        let dtc_count = self.dtc_manager.dtcs_by_status_mask(status_mask, &mut dtc_buffer);
        self.send_dtcs(connection, SF_REPORT_BY_MASK, &dtc_buffer, dtc_count)
    }

    fn handle_report_supported_dtc(
        &'static self,
        connection: &'static IncomingDiagConnection,
    ) -> DiagReturnCode {
        let mut dtc_buffer = [0u8; DTC_BUFFER_SIZE];
        let dtc_count = self.dtc_manager.supported_dtcs(&mut dtc_buffer);
        self.send_dtcs(connection, SF_REPORT_SUPPORTED, &dtc_buffer, dtc_count)
    }
}

impl DiagJob for DemoReadDtcInfo {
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
        match request_byte(request, 0) {
            SF_REPORT_NUM_BY_MASK => {
                if request.len() < 2 {
                    return DiagReturnCode::IsoInvalidFormat;
                }
                self.handle_report_number_by_status_mask(connection, request_byte(request, 1))
            }
            SF_REPORT_BY_MASK => {
                if request.len() < 2 {
                    return DiagReturnCode::IsoInvalidFormat;
                }
                self.handle_report_by_status_mask(connection, request_byte(request, 1))
            }
            SF_REPORT_SUPPORTED => self.handle_report_supported_dtc(connection),
            _ => DiagReturnCode::IsoSubfunctionNotSupported,
        }
    }
}
