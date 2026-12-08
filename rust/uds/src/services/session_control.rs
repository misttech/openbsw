// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Service 0x10 and the session manager: the port of
//! `services/sessioncontrol/DiagnosticSessionControl.h`.

use core::cell::Cell;

use openbsw_async::{ContextType, QueueNode, Runnable, TimeUnit, Timeout};
use openbsw_util::{log_debug, log_error, log_warn};

use crate::UDS;
use crate::codes::{DiagReturnCode, ServiceId};
use crate::connection::IncomingDiagConnection;
use crate::dispatcher::DispatcherControl;
use crate::job::{DiagJob, JobBase, Request, ResponseSendResult, Service, request_byte};
use crate::lifecycle::{ShutdownType, UdsLifecycleConnector};
use crate::persistence::SessionPersistence;
use crate::session::{
    DiagSession, DiagSessionChangedListener, DiagSessionManager, DiagSessionMask, DiagSessions,
    SessionType,
};
use crate::uds_config::{
    DEFAULT_DIAG_RESPONSE_PENDING, DEFAULT_DIAG_RESPONSE_TIME, PROGRAMMING_DIAG_RESPONSE_PENDING,
    PROGRAMMING_DIAG_RESPONSE_TIME, RESET_TIME_HARD, TESTER_PRESENT_TIMEOUT_MS,
};

/// Called once the persisted session was read at startup (`InitCompleteCallbackType`).
pub type InitCompleteCallback = &'static (dyn Fn() + Sync);

/// DiagnosticSessionControl: switches sessions on request, times the non-default ones
/// out, and is the session manager every job asks.
pub struct DiagnosticSessionControl {
    service: Service,
    context: ContextType,
    lifecycle_connector: &'static dyn UdsLifecycleConnector,
    persistence: &'static dyn SessionPersistence,
    sessions: &'static DiagSessions,
    dispatcher: Cell<Option<&'static dyn DispatcherControl>>,
    current_session: Cell<&'static DiagSession>,
    tester_present: Cell<Option<&'static JobBase>>,
    read_data_by_identifier: Cell<Option<&'static JobBase>>,
    ecu_reset: Cell<Option<&'static JobBase>>,
    diagnostic_session_control: Cell<Option<&'static JobBase>>,
    init_complete: Cell<Option<InitCompleteCallback>>,
    next_session_timeout: Cell<u32>,
    initializing: Cell<bool>,
    request_programming_session: Cell<bool>,
    tester_present_received: Cell<bool>,
    timeout: Timeout,
    is_active: Cell<bool>,
    listeners: Cell<Option<&'static dyn DiagSessionChangedListener>>,
    node: QueueNode<dyn Runnable>,
}

// SAFETY: the session and its timer change on the diagnostic context; listeners are added
// under the platform lock.
unsafe impl Sync for DiagnosticSessionControl {}

impl DiagnosticSessionControl {
    /// A session control on `context`, asking `lifecycle_connector` for resets and
    /// `persistence` for the session across them, switching between the application's
    /// `sessions`.
    pub const fn new(
        lifecycle_connector: &'static dyn UdsLifecycleConnector,
        context: ContextType,
        persistence: &'static dyn SessionPersistence,
        sessions: &'static DiagSessions,
    ) -> Self {
        Self {
            service: Service::new(
                ServiceId::DIAGNOSTIC_SESSION_CONTROL,
                DiagSessionMask::ALL_SESSIONS,
            )
            .with_suppress_positive_response(),
            context,
            lifecycle_connector,
            persistence,
            sessions,
            dispatcher: Cell::new(None),
            current_session: Cell::new(sessions.application_default),
            tester_present: Cell::new(None),
            read_data_by_identifier: Cell::new(None),
            ecu_reset: Cell::new(None),
            diagnostic_session_control: Cell::new(None),
            init_complete: Cell::new(None),
            next_session_timeout: Cell::new(TESTER_PRESENT_TIMEOUT_MS),
            initializing: Cell::new(false),
            request_programming_session: Cell::new(false),
            tester_present_received: Cell::new(false),
            timeout: Timeout::new(),
            is_active: Cell::new(false),
            listeners: Cell::new(None),
            node: QueueNode::new(),
        }
    }

    /// Name the jobs the session logic refers to and read the persisted session; the
    /// reference application does not call this.
    pub fn init(
        &'static self,
        read_data_by_identifier: &'static dyn DiagJob,
        ecu_reset: &'static dyn DiagJob,
        diagnostic_session_control: &'static dyn DiagJob,
        tester_present: &'static dyn DiagJob,
        init_complete: Option<InitCompleteCallback>,
    ) {
        self.init_complete.set(init_complete);
        self.tester_present.set(Some(tester_present.base()));
        self.diagnostic_session_control.set(Some(diagnostic_session_control.base()));
        self.read_data_by_identifier.set(Some(read_data_by_identifier.base()));
        self.ecu_reset.set(Some(ecu_reset.base()));
        self.initializing.set(true);
        self.persistence.read_session(self);
    }

    /// Stop the session timeout.
    pub fn shutdown(&'static self) {
        self.timeout.cancel();
        self.is_active.set(false);
    }

    /// The dispatcher to switch off for a programming session (`setDiagDispatcher`).
    pub fn set_diag_dispatcher(&self, dispatcher: Option<&'static dyn DispatcherControl>) {
        self.dispatcher.set(dispatcher);
    }

    /// The persisted session was read (`sessionRead`): start in the default session.
    pub fn session_read(&'static self, _session: u8) {
        log_debug!(
            UDS,
            b"Starting up with Session = 0x%x",
            self.current_session.get().session_byte()
        );
        self.switch_session(self.sessions.application_default);
        if let Some(callback) = self.init_complete.get() {
            callback();
        }
        self.initializing.set(false);
    }

    /// The session was written (`sessionWritten`): reset if it was.
    pub fn session_written(&self, successful: bool) {
        if !successful {
            log_error!(UDS, b"Writing session to eeprom failed!");
        } else {
            let _ = self
                .lifecycle_connector
                .request_shutdown(ShutdownType::HardReset, u32::from(RESET_TIME_HARD));
        }
    }

    fn set_timeout(&'static self, timeout_ms: u32) {
        self.timeout.cancel();
        self.is_active.set(true);
        openbsw_async::schedule(
            self.context,
            self,
            &self.timeout,
            timeout_ms,
            TimeUnit::Milliseconds,
        );
    }

    fn start_timeout(&'static self) {
        let current = self.current_session.get();
        if *current == *self.sessions.application_extended || *current == *self.sessions.programming
        {
            self.set_timeout(self.next_session_timeout.get());
            self.next_session_timeout.set(TESTER_PRESENT_TIMEOUT_MS);
        }
    }

    fn stop_timeout(&'static self) {
        self.timeout.cancel();
        // As the C++: stopping leaves the flag set.
        self.is_active.set(true);
    }

    fn switch_session(&'static self, new_session: &'static DiagSession) {
        let old_session_byte = self.current_session.get().session_byte();
        if *new_session == *self.sessions.application_default {
            self.current_session.set(new_session);
            new_session.enter();
            self.stop_timeout();
        } else if *new_session == *self.sessions.application_extended {
            if !core::ptr::eq(self.current_session.get(), new_session) {
                self.current_session.set(new_session);
                new_session.enter();
            }
            self.set_timeout(TESTER_PRESENT_TIMEOUT_MS);
        } else if *new_session == *self.sessions.programming {
            if let Some(dispatcher) = self.dispatcher.get() {
                dispatcher.disable();
            }
            self.request_programming_session.set(true);
        } else {
            self.current_session.set(new_session);
            new_session.enter();
        }
        log_debug!(
            UDS,
            b"switching from session 0x%x to 0x%x ",
            old_session_byte,
            new_session.session_byte()
        );
        let mut current = self.listeners.get();
        while let Some(listener) = current {
            listener.diag_session_changed(self.current_session.get());
            current = listener.node().next.get();
        }
    }

    fn expired(&'static self) {
        log_warn!(
            UDS,
            b"Session timeout in session 0x%x",
            self.current_session.get().session_byte()
        );
        if *self.current_session.get() == *self.sessions.application_extended {
            self.switch_session(self.sessions.application_default);
        } else {
            log_error!(
                UDS,
                b"Session timeout in session 0x%x is NOT allowed!",
                self.current_session.get().session_byte()
            );
        }
    }

    fn as_static(&self) -> &'static Self {
        // SAFETY: the session control is a `static` of the UDS system, as the C++ object is
        // a member of the system that lives as long as the program.
        unsafe { &*(self as *const Self) }
    }
}

impl Runnable for DiagnosticSessionControl {
    fn execute(&self) {
        self.as_static().expired();
    }

    fn node(&self) -> &QueueNode<dyn Runnable> {
        &self.node
    }
}

impl DiagJob for DiagnosticSessionControl {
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
        if request.len() != 1 {
            return DiagReturnCode::IsoInvalidFormat;
        }
        let current = self.current_session.get();
        let requested = request_byte(request, 0);
        log_debug!(UDS, b"%d -> %d", current.session_type() as u8, requested);
        let Some(requested_session) = SessionType::from_byte(requested) else {
            // The C++ switch on an unknown session type falls through to subFunctionNotSupported.
            return DiagReturnCode::IsoSubfunctionNotSupported;
        };
        let switch_session_result = current.is_transition_possible(requested_session);
        if switch_session_result != DiagReturnCode::Ok {
            return switch_session_result;
        }
        connection.add_identifier();
        let response = connection.release_request_get_response();
        if response.maximum_length() < 4 {
            return DiagReturnCode::IsoResponseTooLong;
        }
        if requested_session == SessionType::Programming {
            let _ = response.append_u16(PROGRAMMING_DIAG_RESPONSE_TIME);
            let _ = response.append_u16(PROGRAMMING_DIAG_RESPONSE_PENDING);
            log_debug!(UDS, b"PROGRAMMING TIMEOUTS");
        } else {
            let _ = response.append_u16(DEFAULT_DIAG_RESPONSE_TIME);
            let _ = response.append_u16(DEFAULT_DIAG_RESPONSE_PENDING);
            log_debug!(UDS, b"DEFAULT SESSION TIMEOUTS");
        }
        let new_session = current.transition_result(requested_session);
        self.switch_session(new_session);
        let _ = connection.send_positive_response_internal(response.length() as u16, self);
        log_debug!(UDS, b"Active Session 0x%x", self.current_session.get().session_byte());
        forkpoint::assert_reachable!("uds: the session changes");
        DiagReturnCode::Ok
    }

    fn response_sent(
        &'static self,
        connection: &'static IncomingDiagConnection,
        _result: ResponseSendResult,
    ) {
        connection.terminate();
        if self.request_programming_session.get() {
            self.request_programming_session.set(false);
            self.persistence.write_session(self, SessionType::Programming as u8);
        }
    }
}

impl DiagSessionManager for DiagnosticSessionControl {
    fn active_session(&self) -> &'static DiagSession {
        self.current_session.get()
    }

    fn start_session_timeout(&'static self) {
        self.start_timeout();
    }

    fn stop_session_timeout(&'static self) {
        self.stop_timeout();
    }

    fn is_session_timeout_active(&self) -> bool {
        self.is_active.get()
    }

    fn reset_to_default_session(&'static self) {
        let new_session = self.current_session.get().transition_result(SessionType::Default);
        self.switch_session(new_session);
    }

    fn accepted_job(
        &'static self,
        _connection: &IncomingDiagConnection,
        job: &JobBase,
        _request: Request<'_>,
    ) -> DiagReturnCode {
        log_debug!(
            UDS,
            b"Accepted 0x%x, current session: 0x%x",
            job.request_id(),
            self.active_session().session_byte()
        );
        self.tester_present_received.set(
            self.tester_present
                .get()
                .is_some_and(|tester_present| core::ptr::eq(tester_present, job)),
        );
        self.stop_session_timeout();
        DiagReturnCode::Ok
    }

    fn response_sent(
        &'static self,
        _connection: &IncomingDiagConnection,
        result: DiagReturnCode,
        _response: Request<'_>,
    ) {
        log_debug!(
            UDS,
            b"Sent response 0x%x, tp %d",
            result,
            u32::from(self.tester_present_received.get())
        );
        if result != DiagReturnCode::IsoResponsePending {
            self.start_session_timeout();
        }
        if self.tester_present_received.get() {
            // Do nothing.
            self.tester_present_received.set(false);
        } else {
            // Notify.
            let mut current = self.listeners.get();
            while let Some(listener) = current {
                listener.diag_session_response_sent(result.as_byte());
                current = listener.node().next.get();
            }
        }
    }

    fn add_diag_session_listener(&self, listener: &'static dyn DiagSessionChangedListener) {
        let mut current = self.listeners.get();
        let mut last: Option<&'static dyn DiagSessionChangedListener> = None;
        while let Some(node) = current {
            last = Some(node);
            current = node.node().next.get();
        }
        listener.node().next.set(None);
        match last {
            None => self.listeners.set(Some(listener)),
            Some(last) => last.node().next.set(Some(listener)),
        }
    }

    fn remove_diag_session_listener(&self, listener: &'static dyn DiagSessionChangedListener) {
        let mut prev: Option<&'static dyn DiagSessionChangedListener> = None;
        let mut current = self.listeners.get();
        while let Some(candidate) = current {
            if core::ptr::addr_eq(candidate, listener) {
                let next = candidate.node().next.take();
                match prev {
                    None => self.listeners.set(next),
                    Some(prev) => prev.node().next.set(next),
                }
                return;
            }
            prev = Some(candidate);
            current = candidate.node().next.get();
        }
    }
}

// Ported from DiagnosticSessionControlTest.cpp.
#[cfg(test)]
mod tests {
    extern crate std;

    use std::boxed::Box;
    use std::sync::Mutex;
    use std::vec::Vec;

    use openbsw_async::mock::MockAsync;

    use super::*;
    use crate::dispatcher::DispatcherControl;
    use crate::job::tests::{cells, message, new_connection, serial};
    use crate::session::SessionListenerNode;
    use crate::session::mock::{
        APPLICATION_DEFAULT_SESSION, APPLICATION_EXTENDED_SESSION, PROGRAMMING_SESSION, SESSIONS,
    };

    const CONTEXT: ContextType = 1;
    static MOCK_ASYNC: MockAsync<2> = MockAsync::new([b"main" as &[u8], b"uds"]);

    /// The lifecycle connector, the persistence, a session listener and the dispatcher's
    /// switch, all recording what they are told.
    struct Mocks {
        shutdowns: Mutex<Vec<(ShutdownType, u32)>>,
        written: Mutex<Vec<u8>>,
        changed: Mutex<Vec<u8>>,
        responses: Mutex<Vec<u8>>,
        enabled: Cell<bool>,
        node: SessionListenerNode,
    }

    // SAFETY: a test fixture.
    unsafe impl Sync for Mocks {}

    impl UdsLifecycleConnector for Mocks {
        fn is_mode_change_possible(&self) -> bool {
            true
        }

        fn request_powerdown(&self, _rapid: bool, _time: &mut u8) -> bool {
            true
        }

        fn request_shutdown(&self, shutdown_type: ShutdownType, timeout: u32) -> bool {
            self.shutdowns.lock().unwrap().push((shutdown_type, timeout));
            true
        }
    }

    impl SessionPersistence for Mocks {
        fn read_session(&self, session_control: &'static DiagnosticSessionControl) {
            session_control.session_read(0);
        }

        fn write_session(&self, _session_control: &'static DiagnosticSessionControl, session: u8) {
            self.written.lock().unwrap().push(session);
        }
    }

    impl DiagSessionChangedListener for Mocks {
        fn diag_session_changed(&self, session: &'static DiagSession) {
            self.changed.lock().unwrap().push(session.session_byte());
        }

        fn diag_session_response_sent(&self, response_code: u8) {
            self.responses.lock().unwrap().push(response_code);
        }

        fn node(&self) -> &SessionListenerNode {
            &self.node
        }
    }

    impl DispatcherControl for Mocks {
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

    fn fixture() -> (&'static Mocks, &'static DiagnosticSessionControl) {
        openbsw_async::set_binding(&MOCK_ASYNC);
        let mocks: &'static Mocks = Box::leak(Box::new(Mocks {
            shutdowns: Mutex::new(Vec::new()),
            written: Mutex::new(Vec::new()),
            changed: Mutex::new(Vec::new()),
            responses: Mutex::new(Vec::new()),
            enabled: Cell::new(true),
            node: SessionListenerNode::new(),
        }));
        let cut: &'static DiagnosticSessionControl =
            Box::leak(Box::new(DiagnosticSessionControl::new(mocks, CONTEXT, mocks, &SESSIONS)));
        crate::job::set_default_diag_session_manager(Some(cut));
        (mocks, cut)
    }

    /// A connection over a request message of `capacity` bytes holding `10 <session>`.
    fn connection(session: u8, capacity: usize) -> &'static IncomingDiagConnection {
        let request = message(capacity);
        request.append(&[0x10, session]);
        request.set_payload_length(2);
        new_connection(request)
    }

    /// `process` of `10 <session>`, and the answer's bytes behind the identifier.
    fn process(cut: &'static DiagnosticSessionControl, session: u8) -> (DiagReturnCode, Vec<u8>) {
        let connection = connection(session, 8);
        // The service claimed its id already.
        connection.add_identifier();
        let result = cut.process(connection, cells(&[session]));
        let answer = connection
            .request_message()
            .map(|message| message.buffer()[2..6].iter().map(Cell::get).collect())
            .unwrap_or_default();
        (result, answer)
    }

    #[test]
    fn shutdown_and_get_active_session() {
        let _guard = serial();
        let (_mocks, cut) = fixture();
        assert!(core::ptr::eq(cut.active_session(), &APPLICATION_DEFAULT_SESSION));
        cut.shutdown();
        assert!(!cut.is_session_timeout_active());
    }

    #[test]
    fn listeners_are_added_and_removed() {
        let _guard = serial();
        let (mocks, cut) = fixture();
        // Removing a listener that was not added does nothing.
        cut.remove_diag_session_listener(mocks);
        cut.add_diag_session_listener(mocks);
        cut.reset_to_default_session();
        assert_eq!(*mocks.changed.lock().unwrap(), [0x01]);
        cut.remove_diag_session_listener(mocks);
        cut.reset_to_default_session();
        assert_eq!(mocks.changed.lock().unwrap().len(), 1);
    }

    #[test]
    fn response_sent_writes_the_session_only_for_a_requested_programming_session() {
        let _guard = serial();
        let (mocks, cut) = fixture();
        DiagJob::response_sent(cut, connection(0x01, 8), ResponseSendResult::ResponseSent);
        assert!(mocks.written.lock().unwrap().is_empty());
        // Into the extended session, then the programming session: the dispatcher is
        // switched off, the current session stays, and the session is written once the
        // answer went out.
        cut.set_diag_dispatcher(Some(mocks));
        assert_eq!(process(cut, 0x03).0, DiagReturnCode::Ok);
        assert_eq!(process(cut, 0x02), (DiagReturnCode::Ok, std::vec![0x00, 0x32, 0x13, 0x88]));
        assert!(!mocks.enabled.get());
        assert!(core::ptr::eq(cut.active_session(), &APPLICATION_EXTENDED_SESSION));
        DiagJob::response_sent(cut, connection(0x02, 8), ResponseSendResult::ResponseSent);
        assert_eq!(*mocks.written.lock().unwrap(), [0x02]);
        // Once only.
        DiagJob::response_sent(cut, connection(0x02, 8), ResponseSendResult::ResponseSent);
        assert_eq!(mocks.written.lock().unwrap().len(), 1);
    }

    #[test]
    fn process_refuses_malformed_and_impossible_requests() {
        let _guard = serial();
        let (_mocks, cut) = fixture();
        let connection = connection(0x01, 8);
        assert_eq!(cut.process(connection, cells(&[])), DiagReturnCode::IsoInvalidFormat);
        assert_eq!(cut.process(connection, cells(&[0x01, 0x00])), DiagReturnCode::IsoInvalidFormat);
        assert_eq!(process(cut, 0x00).0, DiagReturnCode::IsoSubfunctionNotSupported);
        assert_eq!(process(cut, 0x02).0, DiagReturnCode::IsoSubfunctionNotSupportedInActiveSession);
    }

    #[test]
    fn process_switches_between_the_default_and_the_extended_session() {
        let _guard = serial();
        let (mocks, cut) = fixture();
        cut.add_diag_session_listener(mocks);
        let timeouts = std::vec![0x00, 0x32, 0x01, 0xF4];
        assert_eq!(process(cut, 0x01), (DiagReturnCode::Ok, timeouts.clone()));
        assert!(core::ptr::eq(cut.active_session(), &APPLICATION_DEFAULT_SESSION));
        assert_eq!(process(cut, 0x03), (DiagReturnCode::Ok, timeouts.clone()));
        assert!(core::ptr::eq(cut.active_session(), &APPLICATION_EXTENDED_SESSION));
        assert!(MOCK_ASYNC.is_scheduled(&cut.timeout));
        // The extended session again: only the timeout is renewed.
        assert_eq!(process(cut, 0x03), (DiagReturnCode::Ok, timeouts.clone()));
        assert_eq!(process(cut, 0x01), (DiagReturnCode::Ok, timeouts));
        assert!(core::ptr::eq(cut.active_session(), &APPLICATION_DEFAULT_SESSION));
        assert!(!MOCK_ASYNC.is_scheduled(&cut.timeout));
        assert_eq!(*mocks.changed.lock().unwrap(), [0x01, 0x03, 0x03, 0x01]);
    }

    #[test]
    fn process_from_the_programming_session() {
        let _guard = serial();
        let (_mocks, cut) = fixture();
        cut.current_session.set(&PROGRAMMING_SESSION);
        assert_eq!(process(cut, 0x03).0, DiagReturnCode::IsoSubfunctionNotSupported);
        // Programming to programming: the session stays and is requested again.
        assert_eq!(process(cut, 0x02).0, DiagReturnCode::Ok);
        assert!(core::ptr::eq(cut.active_session(), &PROGRAMMING_SESSION));
        assert!(cut.request_programming_session.get());
        assert_eq!(process(cut, 0x01).0, DiagReturnCode::Ok);
        assert!(core::ptr::eq(cut.active_session(), &APPLICATION_DEFAULT_SESSION));
    }

    #[test]
    fn process_should_return_iso_response_too_long_if_the_response_is_too_short() {
        let _guard = serial();
        let (_mocks, cut) = fixture();
        let connection = connection(0x01, 5);
        connection.add_identifier();
        assert_eq!(cut.process(connection, cells(&[0x01])), DiagReturnCode::IsoResponseTooLong);
    }

    #[test]
    fn response_sent_starts_the_session_timeout_and_tells_the_listeners() {
        let _guard = serial();
        let (mocks, cut) = fixture();
        cut.add_diag_session_listener(mocks);
        let connection = connection(0x01, 8);
        // In the default session no timeout is set.
        DiagSessionManager::response_sent(cut, connection, DiagReturnCode::Ok, cells(&[]));
        assert!(!MOCK_ASYNC.is_scheduled(&cut.timeout));
        assert_eq!(*mocks.responses.lock().unwrap(), [0xFF]);
        // In the extended session it is, except after a response pending.
        cut.current_session.set(&APPLICATION_EXTENDED_SESSION);
        DiagSessionManager::response_sent(
            cut,
            connection,
            DiagReturnCode::IsoResponsePending,
            cells(&[]),
        );
        assert!(!MOCK_ASYNC.is_scheduled(&cut.timeout));
        DiagSessionManager::response_sent(cut, connection, DiagReturnCode::Ok, cells(&[]));
        assert!(MOCK_ASYNC.is_scheduled(&cut.timeout));
        assert_eq!(*mocks.responses.lock().unwrap(), [0xFF, 0x78, 0xFF]);
        // After a TesterPresent the listeners hear nothing.
        static TESTER_PRESENT: crate::services::TesterPresent =
            crate::services::TesterPresent::new();
        cut.init(&TESTER_PRESENT, &TESTER_PRESENT, cut, &TESTER_PRESENT, None);
        assert_eq!(
            cut.accepted_job(connection, TESTER_PRESENT.base(), cells(&[])),
            DiagReturnCode::Ok
        );
        assert!(cut.tester_present_received.get());
        DiagSessionManager::response_sent(cut, connection, DiagReturnCode::Ok, cells(&[]));
        assert_eq!(mocks.responses.lock().unwrap().len(), 3);
        assert!(!cut.tester_present_received.get());
        cut.shutdown();
    }

    #[test]
    fn stop_session_timeout_and_is_session_timeout_active() {
        let _guard = serial();
        let (_mocks, cut) = fixture();
        assert!(!cut.is_session_timeout_active());
        cut.stop_session_timeout();
        assert!(cut.is_session_timeout_active());
    }

    #[test]
    fn reset_to_default_session_should_switch_to_default_session() {
        let _guard = serial();
        let (_mocks, cut) = fixture();
        cut.current_session.set(&APPLICATION_EXTENDED_SESSION);
        cut.reset_to_default_session();
        assert!(core::ptr::eq(cut.active_session(), &APPLICATION_DEFAULT_SESSION));
    }

    #[test]
    fn expired_session_timeout() {
        let _guard = serial();
        let (_mocks, cut) = fixture();
        // Not allowed in the default session: nothing changes.
        Runnable::execute(cut);
        assert!(core::ptr::eq(cut.active_session(), &APPLICATION_DEFAULT_SESSION));
        cut.current_session.set(&APPLICATION_EXTENDED_SESSION);
        Runnable::execute(cut);
        assert!(core::ptr::eq(cut.active_session(), &APPLICATION_DEFAULT_SESSION));
    }

    #[test]
    fn session_read_and_session_written() {
        let _guard = serial();
        let (mocks, cut) = fixture();
        static INIT_COMPLETE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        static TESTER_PRESENT: crate::services::TesterPresent =
            crate::services::TesterPresent::new();
        fn init_complete() {
            INIT_COMPLETE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        // The persistence answers at once: the default session, and the callback.
        cut.init(&TESTER_PRESENT, &TESTER_PRESENT, cut, &TESTER_PRESENT, Some(&init_complete));
        assert_eq!(INIT_COMPLETE.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(!cut.initializing.get());
        cut.session_written(false);
        assert!(mocks.shutdowns.lock().unwrap().is_empty());
        cut.session_written(true);
        assert_eq!(*mocks.shutdowns.lock().unwrap(), [(ShutdownType::HardReset, 1000)]);
    }
}
