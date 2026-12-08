// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Jobs below ReadDataByIdentifier and WriteDataByIdentifier: the port of
//! `jobs/DataIdentifierJob.h`, `jobs/ReadIdentifierFromMemory.h` and
//! `jobs/WriteIdentifierToMemory.h`.

use core::cell::Cell;

use crate::codes::{DiagReturnCode, ServiceId};
use crate::connection::IncomingDiagConnection;
use crate::job::{DiagJob, JobBase, Request, compare, request_byte};
use crate::session::DiagSessionMask;

/// A job for one two-byte data identifier below a service (`DataIdentifierJob`).
pub struct DataIdentifierJob {
    base: JobBase,
}

impl DataIdentifierJob {
    /// A job for `implemented_request` (service, id high, id low) in `allowed_sessions`.
    pub const fn new(implemented_request: &[u8; 3], allowed_sessions: DiagSessionMask) -> Self {
        Self { base: JobBase::new(Some(implemented_request), 3, 1, allowed_sessions) }
    }

    /// A job with fixed request payload and response lengths.
    pub const fn with_lengths(
        implemented_request: &[u8; 3],
        request_payload_length: u8,
        response_length: u8,
        allowed_sessions: DiagSessionMask,
    ) -> Self {
        Self {
            base: JobBase::with_lengths(
                Some(implemented_request),
                3,
                1,
                request_payload_length,
                response_length,
                allowed_sessions,
            ),
        }
    }

    /// The base.
    pub fn base(&self) -> &JobBase {
        &self.base
    }

    /// `DataIdentifierJob::verify`: the two id bytes must match.
    pub fn verify(&self, request: Request<'_>) -> DiagReturnCode {
        let implemented = self.base.implemented_request().unwrap_or(&[]);
        if request.len() < 2 {
            return DiagReturnCode::NotResponsible;
        }
        let id = [request_byte(request, 0), request_byte(request, 1)];
        if !compare(Some(&id), implemented.get(1..), 2) {
            return DiagReturnCode::NotResponsible;
        }
        DiagReturnCode::Ok
    }
}

impl DiagJob for DataIdentifierJob {
    fn base(&self) -> &JobBase {
        &self.base
    }

    fn verify(&self, request: Request<'_>) -> DiagReturnCode {
        DataIdentifierJob::verify(self, request)
    }
}

/// The bytes a [`ReadIdentifierFromMemory`] answers with: the C++ `span<uint8_t const>`,
/// which may view constant data or memory another job writes.
#[derive(Clone, Copy)]
enum ResponseData {
    Constant(&'static [u8]),
    Memory(&'static [Cell<u8>]),
}

/// Answers a ReadDataByIdentifier of one identifier with the bytes of a piece of memory
/// (`ReadIdentifierFromMemory`).
pub struct ReadIdentifierFromMemory {
    job: DataIdentifierJob,
    response_data: ResponseData,
}

// SAFETY: memory that another job writes is read and written on the diagnostic context
// only, as the C++ array is.
unsafe impl Sync for ReadIdentifierFromMemory {}

impl ReadIdentifierFromMemory {
    /// A job answering `identifier` with `response_data` in `allowed_sessions`.
    pub const fn new(
        identifier: u16,
        response_data: &'static [u8],
        allowed_sessions: DiagSessionMask,
    ) -> Self {
        Self::with_data(identifier, ResponseData::Constant(response_data), allowed_sessions)
    }

    /// A job answering `identifier` with what `memory` holds when asked, for memory a
    /// write job changes.
    pub const fn with_memory(
        identifier: u16,
        memory: &'static [Cell<u8>],
        allowed_sessions: DiagSessionMask,
    ) -> Self {
        Self::with_data(identifier, ResponseData::Memory(memory), allowed_sessions)
    }

    const fn with_data(
        identifier: u16,
        response_data: ResponseData,
        allowed_sessions: DiagSessionMask,
    ) -> Self {
        let [high, low] = identifier.to_be_bytes();
        Self {
            job: DataIdentifierJob::new(
                &[ServiceId::READ_DATA_BY_IDENTIFIER, high, low],
                allowed_sessions,
            ),
            response_data,
        }
    }
}

impl DiagJob for ReadIdentifierFromMemory {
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
        match self.response_data {
            ResponseData::Constant(data) => {
                let _ = response.append_data(data);
            }
            ResponseData::Memory(memory) => {
                // `appendData` copies all of the data or, when it does not fit, none of it.
                if memory.len() <= response.available_data_length() {
                    for byte in memory {
                        let _ = response.append_u8(byte.get());
                    }
                }
            }
        }
        let _ = connection.send_positive_response_internal(response.length() as u16, self);
        forkpoint::assert_reachable!("uds: data is read by identifier");
        DiagReturnCode::Ok
    }
}

/// Stores the data of a WriteDataByIdentifier of one identifier in a piece of memory of
/// exactly that size (`WriteIdentifierToMemory`).
pub struct WriteIdentifierToMemory {
    job: DataIdentifierJob,
    memory: &'static [Cell<u8>],
}

// SAFETY: the memory is written on the diagnostic context only, as the C++ array is.
unsafe impl Sync for WriteIdentifierToMemory {}

impl WriteIdentifierToMemory {
    /// A job storing what is written to `identifier` in `memory`, in `allowed_sessions`.
    pub const fn new(
        identifier: u16,
        memory: &'static [Cell<u8>],
        allowed_sessions: DiagSessionMask,
    ) -> Self {
        let [high, low] = identifier.to_be_bytes();
        Self {
            job: DataIdentifierJob::new(
                &[ServiceId::WRITE_DATA_BY_IDENTIFIER, high, low],
                allowed_sessions,
            ),
            memory,
        }
    }
}

impl DiagJob for WriteIdentifierToMemory {
    fn base(&self) -> &JobBase {
        self.job.base()
    }

    fn verify(&self, request: Request<'_>) -> DiagReturnCode {
        let result = self.job.verify(request);
        if result != DiagReturnCode::Ok {
            return result;
        }
        if request.len() != self.memory.len() + 2 {
            return DiagReturnCode::IsoInvalidFormat;
        }
        DiagReturnCode::Ok
    }

    fn process(
        &'static self,
        connection: &'static IncomingDiagConnection,
        request: Request<'_>,
    ) -> DiagReturnCode {
        let _ = connection.release_request_get_response();
        for (stored, byte) in self.memory.iter().zip(request) {
            stored.set(byte.get());
        }
        let _ = connection.send_positive_response(self);
        forkpoint::assert_reachable!("uds: data is written by identifier");
        DiagReturnCode::Ok
    }
}

// Ported from DataIdentifierJobTest.cpp, ReadIdentifierFromMemoryJobTest.cpp and
// WritedentifierToMemoryJobTest.cpp.
#[cfg(test)]
mod tests {
    extern crate std;

    use std::boxed::Box;

    use super::*;
    use crate::job::tests::{SESSION_MANAGER, cells, message, new_connection, serial};
    use crate::job::{EMPTY_RESPONSE, set_default_diag_session_manager};
    use crate::session::mock::APPLICATION_DEFAULT_SESSION;

    #[test]
    fn verify_jobs_responsible_for_their_data_identifier() {
        let read = DataIdentifierJob::new(&[0x22, 0x25, 0x09], DiagSessionMask::ALL_SESSIONS);
        let write = DataIdentifierJob::with_lengths(
            &[0x2E, 0x17, 0x2A],
            13,
            EMPTY_RESPONSE,
            DiagSessionMask::ALL_SESSIONS,
        );
        assert_eq!(read.verify(cells(&[0x25, 0x09])), DiagReturnCode::Ok);
        assert_eq!(write.verify(cells(&[0x17, 0x2A])), DiagReturnCode::Ok);
        assert_eq!(read.verify(cells(&[0x25, 0x08])), DiagReturnCode::NotResponsible);
        assert_eq!(write.verify(cells(&[0x18, 0x2A])), DiagReturnCode::NotResponsible);
        assert_eq!(read.base().request_id(), 0x222509);
    }

    #[test]
    fn read_identifier_from_memory_answers_with_its_bytes() {
        let _guard = serial();
        set_default_diag_session_manager(Some(&SESSION_MANAGER));
        SESSION_MANAGER.reset(&APPLICATION_DEFAULT_SESSION);
        static TESTDATA: [u8; 4] = [0x00, 0x01, 0x02, 0x03];
        let cut: &'static ReadIdentifierFromMemory =
            Box::leak(Box::new(ReadIdentifierFromMemory::new(
                0x4242,
                &TESTDATA,
                crate::session::mock::APPLICATION_DEFAULT_SESSION_MASK,
            )));
        let request = message(10);
        request.set_source_address(0xF1);
        request.set_target_address(0x10);
        request.append(&[0x22, 0x42, 0x42]);
        request.set_payload_length(3);
        let connection = new_connection(request);
        // The service claimed the first byte as an identifier already.
        connection.add_identifier();
        assert_eq!(cut.execute(connection, cells(&[0x42, 0x42])), DiagReturnCode::Ok);
        // The answer follows the identifiers (22 42 42) in the request's own buffer.
        let bytes: std::vec::Vec<u8> =
            request.buffer()[3..7].iter().map(core::cell::Cell::get).collect();
        assert_eq!(bytes, TESTDATA);
        assert_eq!(SESSION_MANAGER.accepted_ids(), [0x224242]);
    }

    fn write_job() -> (&'static WriteIdentifierToMemory, &'static [Cell<u8>]) {
        let memory = cells(&[0; 4]);
        let cut = Box::leak(Box::new(WriteIdentifierToMemory::new(
            0x4242,
            memory,
            crate::session::mock::APPLICATION_DEFAULT_SESSION_MASK,
        )));
        (cut, memory)
    }

    #[test]
    fn execute_valid_request() {
        let _guard = serial();
        set_default_diag_session_manager(Some(&SESSION_MANAGER));
        SESSION_MANAGER.reset(&APPLICATION_DEFAULT_SESSION);
        let (cut, memory) = write_job();
        let valid = [0x42, 0x42, 0x42, 0x42, 0x42, 0x42];
        let request = message(10);
        request.append(&valid);
        request.set_payload_length(6);
        let connection = new_connection(request);
        assert_eq!(cut.execute(connection, cells(&valid)), DiagReturnCode::Ok);
        let stored: std::vec::Vec<u8> = memory.iter().map(Cell::get).collect();
        assert_eq!(stored, valid[2..]);
    }

    #[test]
    fn execute_wrong_size_request() {
        let _guard = serial();
        set_default_diag_session_manager(Some(&SESSION_MANAGER));
        SESSION_MANAGER.reset(&APPLICATION_DEFAULT_SESSION);
        let (cut, memory) = write_job();
        let connection = new_connection(message(10));
        assert_eq!(
            cut.execute(connection, cells(&[0x42, 0x42, 0x42, 0x42])),
            DiagReturnCode::IsoInvalidFormat
        );
        assert!(memory.iter().all(|byte| byte.get() == 0));
        assert_eq!(
            cut.execute(connection, cells(&[0x00, 0x00, 0x00, 0x00])),
            DiagReturnCode::NotResponsible
        );
    }

    #[test]
    fn read_identifier_from_memory_answers_with_what_the_memory_holds() {
        let _guard = serial();
        set_default_diag_session_manager(Some(&SESSION_MANAGER));
        SESSION_MANAGER.reset(&APPLICATION_DEFAULT_SESSION);
        let memory = cells(&[0x00, 0x01]);
        let cut: &'static ReadIdentifierFromMemory = Box::leak(Box::new(
            ReadIdentifierFromMemory::with_memory(0x4242, memory, DiagSessionMask::ALL_SESSIONS),
        ));
        memory[1].set(0x7A);
        let request = message(10);
        request.append(&[0x22, 0x42, 0x42]);
        request.set_payload_length(3);
        let connection = new_connection(request);
        connection.add_identifier();
        assert_eq!(cut.execute(connection, cells(&[0x42, 0x42])), DiagReturnCode::Ok);
        assert_eq!(request.buffer()[3].get(), 0x00);
        assert_eq!(request.buffer()[4].get(), 0x7A);
    }
}
