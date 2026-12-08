// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The port of `ReadIdentifierPot.h` and `.cpp`, as built without `PLATFORM_SUPPORT_IO`:
//! a board without the potentiometer input answers a fixed reading.

use openbsw_uds::jobs::DataIdentifierJob;
use openbsw_uds::{
    DiagJob, DiagReturnCode, DiagSessionMask, IncomingDiagConnection, JobBase, Request, ServiceId,
};

/// ReadDataByIdentifier 0xCF02, the potentiometer's reading as four big-endian bytes.
pub struct ReadIdentifierPot {
    job: DataIdentifierJob,
}

impl ReadIdentifierPot {
    const IDENTIFIER: u16 = 0xCF02;
    /// The reading of a board without the input.
    const ADC_VALUE: u32 = 0x0000_0002;

    /// The job, in `allowed_sessions`.
    pub const fn new(allowed_sessions: DiagSessionMask) -> Self {
        let [high, low] = Self::IDENTIFIER.to_be_bytes();
        Self {
            job: DataIdentifierJob::new(
                &[ServiceId::READ_DATA_BY_IDENTIFIER, high, low],
                allowed_sessions,
            ),
        }
    }
}

impl DiagJob for ReadIdentifierPot {
    fn base(&self) -> &JobBase {
        self.job.base()
    }

    fn verify(&self, request: Request<'_>) -> DiagReturnCode {
        self.job.verify(request)
    }

    fn process(
        &'static self,
        connection: &'static IncomingDiagConnection,
        _request: Request<'_>,
    ) -> DiagReturnCode {
        let response = connection.release_request_get_response();
        let _ = response.append_data(&Self::ADC_VALUE.to_be_bytes());
        let _ = connection.send_positive_response_internal(response.length() as u16, self);
        forkpoint::assert_reachable!("uds: data is read by identifier");
        DiagReturnCode::Ok
    }
}
