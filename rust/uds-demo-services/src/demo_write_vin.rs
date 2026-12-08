// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The port of `DemoWriteVin.h` and `.cpp`.

use core::cell::Cell;

use openbsw_uds::jobs::DataIdentifierJob;
use openbsw_uds::{
    DiagJob, DiagReturnCode, DiagSessionMask, IncomingDiagConnection, JobBase, Request, ServiceId,
};

/// WriteDID handler for the VIN (F190) that accepts variable-length payloads.
///
/// Unlike `WriteIdentifierToMemory` (which enforces exact length), this handler accepts
/// any payload from 1 to `memory.len()` bytes.
pub struct DemoWriteVin {
    job: DataIdentifierJob,
    memory: &'static [Cell<u8>],
}

// SAFETY: the memory is read and written on the diagnostic context only, as the C++ array
// is.
unsafe impl Sync for DemoWriteVin {}

impl DemoWriteVin {
    /// A job storing what is written to `identifier` in `memory`.
    pub const fn new(identifier: u16, memory: &'static [Cell<u8>]) -> Self {
        let [high, low] = identifier.to_be_bytes();
        Self {
            job: DataIdentifierJob::new(
                &[ServiceId::WRITE_DATA_BY_IDENTIFIER, high, low],
                DiagSessionMask::ALL_SESSIONS,
            ),
            memory,
        }
    }
}

impl DiagJob for DemoWriteVin {
    fn base(&self) -> &JobBase {
        self.job.base()
    }

    fn verify(&self, request: Request<'_>) -> DiagReturnCode {
        // request[0..1] = DID high/low (the SID was already stripped by the parent).
        let result = self.job.verify(request);
        if result != DiagReturnCode::Ok {
            return result;
        }
        // Must have at least 2 DID bytes + 1 data byte.
        if request.len() < 3 {
            return DiagReturnCode::IsoInvalidFormat;
        }
        // The data portion must fit in the memory buffer.
        let data_len = request.len() - 2;
        if data_len > self.memory.len() {
            return DiagReturnCode::IsoInvalidFormat;
        }
        DiagReturnCode::Ok
    }

    fn process(
        &'static self,
        connection: &'static IncomingDiagConnection,
        request: Request<'_>,
    ) -> DiagReturnCode {
        // The framework already stripped the DID bytes; the request is data only.
        for (stored, byte) in self.memory.iter().zip(request) {
            stored.set(byte.get());
        }
        // Zero-fill the tail so a short write leaves no stale bytes behind.
        for stored in self.memory.iter().skip(request.len()) {
            stored.set(0);
        }
        let _ = connection.release_request_get_response();
        let _ = connection.send_positive_response(self);
        forkpoint::assert_reachable!("uds: data is written by identifier");
        DiagReturnCode::Ok
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::boxed::Box;
    use std::vec::Vec;

    use super::*;

    fn cells(bytes: &[u8]) -> &'static [Cell<u8>] {
        Box::leak(bytes.iter().map(|&byte| Cell::new(byte)).collect::<Vec<_>>().into_boxed_slice())
    }

    #[test]
    fn verify_wants_the_identifier_and_one_to_seventeen_bytes() {
        let cut = DemoWriteVin::new(0xF190, cells(&[0; 17]));
        assert_eq!(cut.base().request_id(), 0x2E_F190);
        assert_eq!(cut.verify(cells(&[0xF1, 0x91, 0x00])), DiagReturnCode::NotResponsible);
        assert_eq!(cut.verify(cells(&[0xF1, 0x90])), DiagReturnCode::IsoInvalidFormat);
        assert_eq!(cut.verify(cells(&[0xF1, 0x90, 0x41])), DiagReturnCode::Ok);
        let mut request = std::vec![0xF1, 0x90];
        request.extend_from_slice(&[0x41; 17]);
        assert_eq!(cut.verify(cells(&request)), DiagReturnCode::Ok);
        request.push(0x41);
        assert_eq!(cut.verify(cells(&request)), DiagReturnCode::IsoInvalidFormat);
    }
}
