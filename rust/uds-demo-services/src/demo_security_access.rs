// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The port of `DemoSecurityAccess.h` and `.cpp`.

use core::cell::Cell;

use openbsw_uds::{
    DiagJob, DiagReturnCode, DiagSessionMask, IncomingDiagConnection, JobBase, Request, Service,
    ServiceId, request_byte,
};

const SF_REQUEST_SEED: u8 = 0x01;
const SF_SEND_KEY: u8 = 0x02;

/// SecurityAccess (SID 0x27) implementation for the diagnostic demo.
///
/// Algorithm:
///   Seed: LCG (a=1664525, c=1013904223) | 1, returned as four big-endian bytes
///   Key:  (seed ^ 0xDEADBEEF) truncated to 16 bits
///
/// Subfunctions:
///   0x01 = requestSeed  -> returns 4-byte seed (or zero seed if already unlocked)
///   0x02 = sendKey      -> validates 2-byte key
pub struct DemoSecurityAccess {
    service: Service,
    seed: Cell<u32>,
    seed_issued: Cell<bool>,
    unlocked: Cell<bool>,
    failed_attempts: Cell<u8>,
    locked_until_reset: Cell<bool>,
}

// SAFETY: the service runs on the diagnostic context, the only one that touches its
// state, as in the C++ application.
unsafe impl Sync for DemoSecurityAccess {}

impl DemoSecurityAccess {
    const MAX_FAILED_ATTEMPTS: u8 = 3;
    const XOR_SECRET: u32 = 0xDEAD_BEEF;
    const LCG_A: u32 = 1_664_525;
    const LCG_C: u32 = 1_013_904_223;
    const INITIAL_SEED: u32 = 0x1234_5678;

    /// The service, locked, with no seed issued.
    pub const fn new() -> Self {
        Self {
            service: Service::new(ServiceId::SECURITY_ACCESS, DiagSessionMask::ALL_SESSIONS),
            seed: Cell::new(Self::INITIAL_SEED),
            seed_issued: Cell::new(false),
            unlocked: Cell::new(false),
            failed_attempts: Cell::new(0),
            locked_until_reset: Cell::new(false),
        }
    }

    fn next_seed(&self) -> u32 {
        let seed =
            self.seed.get().wrapping_mul(Self::LCG_A).wrapping_add(Self::LCG_C) | 0x0000_0001;
        self.seed.set(seed);
        seed
    }

    fn handle_request_seed(
        &'static self,
        connection: &'static IncomingDiagConnection,
    ) -> DiagReturnCode {
        if self.locked_until_reset.get() {
            return DiagReturnCode::IsoExceededNumsOfAttempts;
        }
        let response = connection.release_request_get_response();
        // Echo the subfunction.
        let _ = response.append_u8(SF_REQUEST_SEED);
        if self.unlocked.get() {
            // Already unlocked - return a 4-byte zero seed per ISO 14229.
            let _ = response.append_u8(0x00);
            let _ = response.append_u8(0x00);
            let _ = response.append_u8(0x00);
            let _ = response.append_u8(0x00);
        } else {
            let seed = self.next_seed();
            self.seed_issued.set(true);
            forkpoint::assert_always!((seed & 1) != 0, "uds: a security seed is odd");
            // 4-byte big-endian seed.
            for byte in seed.to_be_bytes() {
                let _ = response.append_u8(byte);
            }
        }
        let _ = connection.send_positive_response_internal(response.length() as u16, self);
        DiagReturnCode::Ok
    }

    fn handle_send_key(
        &'static self,
        connection: &'static IncomingDiagConnection,
        request: Request<'_>,
    ) -> DiagReturnCode {
        if self.locked_until_reset.get() {
            return DiagReturnCode::IsoExceededNumsOfAttempts;
        }
        if !self.seed_issued.get() {
            return DiagReturnCode::IsoRequestSequenceError;
        }
        if request.len() < 3 {
            return DiagReturnCode::IsoInvalidFormat;
        }
        let received_key =
            (u16::from(request_byte(request, 1)) << 8) | u16::from(request_byte(request, 2));
        let expected_key = (self.seed.get() ^ Self::XOR_SECRET) as u16;
        if received_key == expected_key {
            self.unlocked.set(true);
            self.seed_issued.set(false);
            self.failed_attempts.set(0);
            let response = connection.release_request_get_response();
            // Echo the subfunction.
            let _ = response.append_u8(SF_SEND_KEY);
            let _ = connection.send_positive_response_internal(response.length() as u16, self);
            forkpoint::assert_reachable!("uds: security access is unlocked");
            return DiagReturnCode::Ok;
        }
        self.failed_attempts.set(self.failed_attempts.get().wrapping_add(1));
        self.seed_issued.set(false);
        if self.failed_attempts.get() >= Self::MAX_FAILED_ATTEMPTS {
            self.locked_until_reset.set(true);
            forkpoint::assert_reachable!("uds: security access is locked");
            return DiagReturnCode::IsoExceededNumsOfAttempts;
        }
        DiagReturnCode::IsoInvalidKey
    }
}

impl Default for DemoSecurityAccess {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagJob for DemoSecurityAccess {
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
        if sub_function == SF_REQUEST_SEED {
            return self.handle_request_seed(connection);
        } else if sub_function == SF_SEND_KEY {
            return self.handle_send_key(connection, request);
        }
        DiagReturnCode::IsoSubfunctionNotSupported
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seeds_are_the_lcgs_made_odd() {
        let cut = DemoSecurityAccess::new();
        // 0x12345678 * 1664525 + 1013904223 mod 2^32, with the low bit set.
        let first = 0x1234_5678u32.wrapping_mul(1_664_525).wrapping_add(1_013_904_223) | 1;
        assert_eq!(cut.next_seed(), first);
        assert_eq!(cut.next_seed(), first.wrapping_mul(1_664_525).wrapping_add(1_013_904_223) | 1);
        assert_eq!(first, 0x7543_2777);
        assert_eq!((first ^ DemoSecurityAccess::XOR_SECRET) as u16, 0x9998);
    }
}
