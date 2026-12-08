// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Service 0x11 and its hardReset subfunction: the port of `services/ecureset/ECUReset.h`
//! and `HardReset.h`.

use crate::codes::{DiagReturnCode, ServiceId};
use crate::connection::IncomingDiagConnection;
use crate::dispatcher::DispatcherControl;
use crate::job::{
    DiagJob, EMPTY_REQUEST, EMPTY_RESPONSE, JobBase, Request, ResponseSendResult, Service,
    Subfunction,
};
use crate::lifecycle::{ShutdownType, UdsLifecycleConnector};
use crate::session::DiagSessionMask;
use crate::uds_config::RESET_TIME_HARD;

/// ECUReset: answered by a subfunction, honoring the suppress-positive-response bit.
pub struct ECUReset {
    service: Service,
}

impl ECUReset {
    /// The service.
    pub const fn new() -> Self {
        Self {
            service: Service::new(ServiceId::ECU_RESET, DiagSessionMask::ALL_SESSIONS)
                .with_suppress_positive_response(),
        }
    }
}

impl Default for ECUReset {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagJob for ECUReset {
    fn base(&self) -> &JobBase {
        self.service.base()
    }

    fn verify(&self, request: Request<'_>) -> DiagReturnCode {
        self.service.verify(request)
    }
}

/// ECUReset hardReset (`11 01`): stops the dispatcher taking requests, answers, and asks
/// the application for a hard reset once the answer went out.
pub struct HardReset {
    subfunction: Subfunction,
    lifecycle_connector: &'static dyn UdsLifecycleConnector,
    diag_dispatcher: &'static dyn DispatcherControl,
}

impl HardReset {
    /// The subfunction, asking `lifecycle_connector` for the reset and switching
    /// `diag_dispatcher` off for it.
    pub const fn new(
        lifecycle_connector: &'static dyn UdsLifecycleConnector,
        diag_dispatcher: &'static dyn DispatcherControl,
    ) -> Self {
        Self {
            subfunction: Subfunction::with_lengths(
                &[ServiceId::ECU_RESET, 0x01],
                EMPTY_REQUEST,
                EMPTY_RESPONSE,
                DiagSessionMask::ALL_SESSIONS,
            ),
            lifecycle_connector,
            diag_dispatcher,
        }
    }
}

impl DiagJob for HardReset {
    fn base(&self) -> &JobBase {
        self.subfunction.base()
    }

    fn verify(&self, request: Request<'_>) -> DiagReturnCode {
        self.subfunction.verify(request)
    }

    fn process(
        &'static self,
        connection: &'static IncomingDiagConnection,
        _request: Request<'_>,
    ) -> DiagReturnCode {
        if self.lifecycle_connector.is_mode_change_possible() {
            self.diag_dispatcher.disable();
            let _ = connection.send_positive_response(self);
            forkpoint::assert_reachable!("uds: a hard reset is accepted");
            return DiagReturnCode::Ok;
        }
        DiagReturnCode::IsoConditionsNotCorrect
    }

    fn response_sent(
        &'static self,
        connection: &'static IncomingDiagConnection,
        _result: ResponseSendResult,
    ) {
        connection.terminate();
        if !self
            .lifecycle_connector
            .request_shutdown(ShutdownType::HardReset, u32::from(RESET_TIME_HARD))
        {
            self.diag_dispatcher.enable();
        }
    }
}

// The C++ library has no tests for these two; the cases cover what `process` and
// `responseSent` decide.
#[cfg(test)]
mod tests {
    extern crate std;

    use core::cell::Cell;
    use std::boxed::Box;

    use super::*;
    use crate::job::set_default_diag_session_manager;
    use crate::job::tests::{SESSION_MANAGER, cells, message, new_connection, serial};
    use crate::session::mock::APPLICATION_DEFAULT_SESSION;

    struct Fixture {
        mode_change_possible: Cell<bool>,
        shutdown_accepted: Cell<bool>,
        requested: Cell<Option<(ShutdownType, u32)>>,
        enabled: Cell<bool>,
    }

    // SAFETY: a test fixture.
    unsafe impl Sync for Fixture {}

    impl UdsLifecycleConnector for Fixture {
        fn is_mode_change_possible(&self) -> bool {
            self.mode_change_possible.get()
        }

        fn request_powerdown(&self, _rapid: bool, _time: &mut u8) -> bool {
            true
        }

        fn request_shutdown(&self, shutdown_type: ShutdownType, timeout: u32) -> bool {
            self.requested.set(Some((shutdown_type, timeout)));
            self.shutdown_accepted.get()
        }
    }

    impl DispatcherControl for Fixture {
        fn disable(&self) {
            self.enabled.set(false);
        }

        fn enable(&self) {
            self.enabled.set(true);
        }

        fn is_enabled(&self) -> bool {
            self.enabled.get()
        }
    }

    fn fixture() -> (&'static Fixture, &'static HardReset) {
        let fixture: &'static Fixture = Box::leak(Box::new(Fixture {
            mode_change_possible: Cell::new(true),
            shutdown_accepted: Cell::new(true),
            requested: Cell::new(None),
            enabled: Cell::new(true),
        }));
        (fixture, Box::leak(Box::new(HardReset::new(fixture, fixture))))
    }

    fn connection() -> &'static IncomingDiagConnection {
        set_default_diag_session_manager(Some(&SESSION_MANAGER));
        SESSION_MANAGER.reset(&APPLICATION_DEFAULT_SESSION);
        let request = message(8);
        request.append(&[0x11, 0x01]);
        request.set_payload_length(2);
        new_connection(request)
    }

    #[test]
    fn ecu_reset_is_a_service_that_honors_suppress_positive_response() {
        let _guard = serial();
        let cut: &'static ECUReset = Box::leak(Box::new(ECUReset::new()));
        assert_eq!(cut.base().request_id(), 0x11);
        // No subfunction below it: the service's default.
        assert_eq!(
            cut.execute(connection(), cells(&[0x11, 0x01])),
            DiagReturnCode::IsoSubfunctionNotSupported
        );
        assert_eq!(cut.verify(cells(&[0x10, 0x01])), DiagReturnCode::NotResponsible);
    }

    #[test]
    fn hard_reset_disables_the_dispatcher_and_requests_the_reset_once_answered() {
        let _guard = serial();
        let (fixture, cut) = fixture();
        assert_eq!(cut.base().request_id(), 0x1101);
        let connection = connection();
        assert_eq!(cut.execute(connection, cells(&[0x01])), DiagReturnCode::Ok);
        assert!(!fixture.enabled.get());
        assert_eq!(fixture.requested.get(), None);
        cut.response_sent(connection, ResponseSendResult::ResponseSent);
        assert_eq!(fixture.requested.get(), Some((ShutdownType::HardReset, 1000)));
        // The reset was accepted, so the dispatcher stays off.
        assert!(!fixture.enabled.get());
    }

    #[test]
    fn hard_reset_enables_the_dispatcher_again_if_the_reset_is_refused() {
        let _guard = serial();
        let (fixture, cut) = fixture();
        fixture.shutdown_accepted.set(false);
        let connection = connection();
        assert_eq!(cut.execute(connection, cells(&[0x01])), DiagReturnCode::Ok);
        cut.response_sent(connection, ResponseSendResult::ResponseSent);
        assert!(fixture.enabled.get());
    }

    #[test]
    fn hard_reset_refuses_if_no_mode_change_is_possible_or_the_request_has_a_payload() {
        let _guard = serial();
        let (fixture, cut) = fixture();
        fixture.mode_change_possible.set(false);
        assert_eq!(
            cut.execute(connection(), cells(&[0x01])),
            DiagReturnCode::IsoConditionsNotCorrect
        );
        assert!(fixture.enabled.get());
        assert_eq!(
            cut.execute(connection(), cells(&[0x01, 0x00])),
            DiagReturnCode::IsoInvalidFormat
        );
    }
}
