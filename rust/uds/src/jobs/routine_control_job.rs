// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! A routine below RoutineControl: the port of `jobs/RoutineControlJob.h` and `.cpp`.
//!
//! The C++ `RoutineControlJob` is an abstract job a routine derives from; it is the job
//! for startRoutine itself and owns two `RoutineControlJobNode`s, the jobs for stopRoutine
//! and requestRoutineResults, which hand their requests back to it. Here a routine holds a
//! [`RoutineControlJob`] (the base class's data), implements [`Routine`] (its virtual
//! functions) and [`DiagJob`] by delegating to the held job, and the nodes name the
//! routine.

use core::cell::Cell;

use crate::codes::DiagReturnCode;
use crate::connection::IncomingDiagConnection;
use crate::job::{DiagJob, JobBase, Request, compare};
use crate::session::DiagSessionMask;

/// What a routine overrides of `RoutineControlJob`.
pub trait Routine: DiagJob {
    /// The base class's data.
    fn routine_control_job(&self) -> &RoutineControlJob;

    /// startRoutine.
    fn start(
        &'static self,
        connection: &'static IncomingDiagConnection,
        request: Request<'_>,
    ) -> DiagReturnCode;

    /// stopRoutine; unless overridden, the conditions are not correct.
    fn stop(
        &'static self,
        _connection: &'static IncomingDiagConnection,
        _request: Request<'_>,
    ) -> DiagReturnCode {
        DiagReturnCode::IsoConditionsNotCorrect
    }

    /// requestRoutineResults; unless overridden, the conditions are not correct.
    fn request_results(
        &'static self,
        _connection: &'static IncomingDiagConnection,
        _request: Request<'_>,
    ) -> DiagReturnCode {
        DiagReturnCode::IsoConditionsNotCorrect
    }
}

/// The data of the C++ base class: the job for `31 01 <routine id>`, whether the routine
/// was started, and its stop and results nodes.
pub struct RoutineControlJob {
    base: JobBase,
    started: Cell<bool>,
    sequence_check_enabled: Cell<bool>,
    stop_routine: Option<&'static RoutineControlJobNode>,
    request_routine_results: Option<&'static RoutineControlJobNode>,
}

// SAFETY: the flags change on the diagnostic context, or while the system is built.
unsafe impl Sync for RoutineControlJob {}

impl RoutineControlJob {
    /// A job for `implemented_request` (service, startRoutine, routine id), of which the
    /// service and the subfunction are its parents' prefix, with its two nodes if any.
    pub const fn new(
        implemented_request: &[u8],
        stop_routine: Option<&'static RoutineControlJobNode>,
        request_routine_results: Option<&'static RoutineControlJobNode>,
        allowed_sessions: DiagSessionMask,
    ) -> Self {
        Self {
            base: JobBase::new(
                Some(implemented_request),
                implemented_request.len() as u8,
                2,
                allowed_sessions,
            ),
            started: Cell::new(false),
            sequence_check_enabled: Cell::new(true),
            stop_routine,
            request_routine_results,
        }
    }

    /// As [`new`](Self::new), with fixed request payload and response lengths.
    pub const fn with_lengths(
        implemented_request: &[u8],
        request_payload_length: u8,
        response_length: u8,
        stop_routine: Option<&'static RoutineControlJobNode>,
        request_routine_results: Option<&'static RoutineControlJobNode>,
        allowed_sessions: DiagSessionMask,
    ) -> Self {
        Self {
            base: JobBase::with_lengths(
                Some(implemented_request),
                implemented_request.len() as u8,
                2,
                request_payload_length,
                response_length,
                allowed_sessions,
            ),
            started: Cell::new(false),
            sequence_check_enabled: Cell::new(true),
            stop_routine,
            request_routine_results,
        }
    }

    /// This job with stopRoutine and requestRoutineResults let through without a
    /// startRoutine before: `disableSequenceCheck` called by a routine's constructor.
    pub const fn without_sequence_check(self) -> Self {
        Self { sequence_check_enabled: Cell::new(false), ..self }
    }

    /// The base.
    pub fn base(&self) -> &JobBase {
        &self.base
    }

    /// The job for stopRoutine (`getStopRoutine`).
    ///
    /// # Panics
    ///
    /// When the routine has none, as the C++ asserts.
    pub fn stop_routine(&self) -> &'static dyn DiagJob {
        self.stop_routine.expect("stop routine must not be null")
    }

    /// The job for requestRoutineResults (`getRequestRoutineResults`).
    ///
    /// # Panics
    ///
    /// When the routine has none, as the C++ asserts.
    pub fn request_routine_results(&self) -> &'static dyn DiagJob {
        self.request_routine_results.expect("request routine results must not be null")
    }

    /// Whether the routine has a job for stopRoutine.
    pub fn has_stop_routine(&self) -> bool {
        self.stop_routine.is_some()
    }

    /// Whether the routine has a job for requestRoutineResults.
    pub fn has_request_results_routine(&self) -> bool {
        self.request_routine_results.is_some()
    }

    /// Let stopRoutine and requestRoutineResults through without a startRoutine before.
    pub fn disable_sequence_check(&self) {
        self.sequence_check_enabled.set(false);
    }

    /// Whether stop and results need a start first.
    pub fn is_sequence_check_enabled(&self) -> bool {
        self.sequence_check_enabled.get()
    }

    /// Whether the routine was started and not stopped since.
    pub fn is_started(&self) -> bool {
        self.started.get()
    }

    /// Mark the routine as started or not.
    pub fn set_started(&self, started: bool) {
        self.started.set(started);
    }

    /// `RoutineControlJob::verify`: the routine id must match.
    pub fn verify(&self, request: Request<'_>) -> DiagReturnCode {
        let length = usize::from(self.base.request_length()) - 2;
        let implemented = self.base.implemented_request().unwrap_or(&[]);
        let mut id = [0u8; crate::job::MAX_IMPLEMENTED_REQUEST_LENGTH];
        if request.len() < length {
            return DiagReturnCode::NotResponsible;
        }
        for (byte, cell) in id.iter_mut().zip(&request[..length]) {
            *byte = cell.get();
        }
        if !compare(Some(&id), implemented.get(2..), length) {
            return DiagReturnCode::NotResponsible;
        }
        DiagReturnCode::Ok
    }

    /// `RoutineControlJob::process`: the subfunction the request named (its second
    /// identifier) picks what `routine` does.
    pub fn process(
        &self,
        routine: &'static dyn Routine,
        connection: &'static IncomingDiagConnection,
        request: Request<'_>,
    ) -> DiagReturnCode {
        match connection.identifier(1) {
            0x01 => {
                self.started.set(true);
                routine.start(connection, request)
            }
            0x02 => {
                if self.started.get() || !self.sequence_check_enabled.get() {
                    let result = routine.stop(connection, request);
                    if result == DiagReturnCode::Ok {
                        // Only set started to false if stop was called successfully!
                        self.started.set(false);
                    }
                    return result;
                }
                DiagReturnCode::IsoRequestSequenceError
            }
            0x03 => {
                if self.started.get() || !self.sequence_check_enabled.get() {
                    return routine.request_results(connection, request);
                }
                DiagReturnCode::IsoRequestSequenceError
            }
            _ => DiagReturnCode::IsoSubfunctionNotSupported,
        }
    }
}

/// The job for a routine's stopRoutine or requestRoutineResults
/// (`RoutineControlJob::RoutineControlJobNode`): it asks the routine.
pub struct RoutineControlJobNode {
    base: JobBase,
    routine: &'static dyn Routine,
}

impl RoutineControlJobNode {
    /// A node for `implemented_request` (as long as the routine's own) of `routine`.
    pub const fn new(
        implemented_request: &[u8],
        routine: &'static dyn Routine,
        allowed_sessions: DiagSessionMask,
    ) -> Self {
        Self {
            base: JobBase::new(
                Some(implemented_request),
                implemented_request.len() as u8,
                2,
                allowed_sessions,
            ),
            routine,
        }
    }
}

impl DiagJob for RoutineControlJobNode {
    fn base(&self) -> &JobBase {
        &self.base
    }

    fn verify(&self, request: Request<'_>) -> DiagReturnCode {
        self.routine.routine_control_job().verify(request)
    }

    fn process(
        &'static self,
        connection: &'static IncomingDiagConnection,
        request: Request<'_>,
    ) -> DiagReturnCode {
        self.routine.routine_control_job().process(self.routine, connection, request)
    }
}

// Ported from RoutineControlJobTest.cpp.
#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::job::set_default_diag_session_manager;
    use crate::job::tests::{SESSION_MANAGER, cells, message, new_connection, serial};
    use crate::job::{VARIABLE_REQUEST_LENGTH, VARIABLE_RESPONSE_LENGTH};
    use crate::session::mock::APPLICATION_DEFAULT_SESSION;

    const ROUTINE_IDENTIFIER: [u8; 2] = [0xF0, 0x0A];
    const DEFAULT_START_ROUTINE_REQUEST: [u8; 4] = [0x31, 0x01, 0xF0, 0x0A];
    const DEFAULT_STOP_ROUTINE_REQUEST: [u8; 4] = [0x31, 0x02, 0xF0, 0x0A];
    const DEFAULT_REQUEST_ROUTINE_RESULTS_REQUEST: [u8; 4] = [0x31, 0x03, 0xF0, 0x0A];

    /// `TestableRoutineControlJob`, and `TestableStop` when `stop_result` is set.
    struct TestableRoutineControlJob {
        job: RoutineControlJob,
        stop_routine: RoutineControlJobNode,
        request_routine_results: RoutineControlJobNode,
        stop_result: Cell<Option<DiagReturnCode>>,
    }

    // SAFETY: a test fixture.
    unsafe impl Sync for TestableRoutineControlJob {}

    impl TestableRoutineControlJob {
        const fn new(this: &'static Self, null: bool, extended: bool) -> Self {
            let stop = if null { None } else { Some(&this.stop_routine) };
            let results = if null { None } else { Some(&this.request_routine_results) };
            Self {
                job: if extended {
                    RoutineControlJob::with_lengths(
                        &DEFAULT_START_ROUTINE_REQUEST,
                        VARIABLE_REQUEST_LENGTH,
                        VARIABLE_RESPONSE_LENGTH,
                        stop,
                        results,
                        DiagSessionMask::ALL_SESSIONS,
                    )
                } else {
                    RoutineControlJob::new(
                        &DEFAULT_START_ROUTINE_REQUEST,
                        stop,
                        results,
                        DiagSessionMask::ALL_SESSIONS,
                    )
                },
                stop_routine: RoutineControlJobNode::new(
                    &DEFAULT_STOP_ROUTINE_REQUEST,
                    this,
                    DiagSessionMask::ALL_SESSIONS,
                ),
                request_routine_results: RoutineControlJobNode::new(
                    &DEFAULT_REQUEST_ROUTINE_RESULTS_REQUEST,
                    this,
                    DiagSessionMask::ALL_SESSIONS,
                ),
                stop_result: Cell::new(None),
            }
        }
    }

    impl DiagJob for TestableRoutineControlJob {
        fn base(&self) -> &JobBase {
            self.job.base()
        }

        fn verify(&self, request: Request<'_>) -> DiagReturnCode {
            self.job.verify(request)
        }

        fn process(
            &'static self,
            connection: &'static IncomingDiagConnection,
            request: Request<'_>,
        ) -> DiagReturnCode {
            self.job.process(self, connection, request)
        }
    }

    impl Routine for TestableRoutineControlJob {
        fn routine_control_job(&self) -> &RoutineControlJob {
            &self.job
        }

        fn start(
            &'static self,
            _connection: &'static IncomingDiagConnection,
            _request: Request<'_>,
        ) -> DiagReturnCode {
            DiagReturnCode::Ok
        }

        fn stop(
            &'static self,
            _connection: &'static IncomingDiagConnection,
            _request: Request<'_>,
        ) -> DiagReturnCode {
            self.stop_result.get().unwrap_or(DiagReturnCode::IsoConditionsNotCorrect)
        }
    }

    /// A connection whose request names `subfunction` of the test routine.
    fn connection(subfunction: u8) -> &'static IncomingDiagConnection {
        set_default_diag_session_manager(Some(&SESSION_MANAGER));
        SESSION_MANAGER.reset(&APPLICATION_DEFAULT_SESSION);
        let request = message(6);
        request.append(&[0x31, subfunction, ROUTINE_IDENTIFIER[0], ROUTINE_IDENTIFIER[1]]);
        request.set_payload_length(4);
        new_connection(request)
    }

    #[test]
    fn call_constructors_and_expect_that_values_are_set_right() {
        static FIRST: TestableRoutineControlJob =
            TestableRoutineControlJob::new(&FIRST, false, false);
        static SECOND: TestableRoutineControlJob =
            TestableRoutineControlJob::new(&SECOND, false, true);
        for cut in [&FIRST, &SECOND] {
            assert_eq!(cut.base().request_id(), 0x3101_F00A);
            assert_eq!(cut.base().implemented_request(), Some(&DEFAULT_START_ROUTINE_REQUEST[..]));
            assert_eq!(cut.base().request_length(), 4);
        }
    }

    #[test]
    fn verify_routine_identifier() {
        let cut = {
            static CUT: TestableRoutineControlJob =
                TestableRoutineControlJob::new(&CUT, false, false);
            &CUT
        };
        assert_eq!(cut.verify(cells(&ROUTINE_IDENTIFIER)), DiagReturnCode::Ok);
        assert_eq!(cut.verify(cells(&[0xF1, 0x0A])), DiagReturnCode::NotResponsible);
        // The nodes ask the routine.
        assert_eq!(cut.stop_routine.verify(cells(&ROUTINE_IDENTIFIER)), DiagReturnCode::Ok);
        assert_eq!(
            cut.request_routine_results.verify(cells(&[0xF1, 0x0A])),
            DiagReturnCode::NotResponsible
        );
    }

    #[test]
    fn stop_and_request_results_should_return_iso_conditions_not_correct() {
        let _guard = serial();
        let cut = {
            static CUT: TestableRoutineControlJob =
                TestableRoutineControlJob::new(&CUT, false, false);
            &CUT
        };
        let connection = connection(0x02);
        let request = cells(&DEFAULT_START_ROUTINE_REQUEST);
        assert_eq!(cut.stop(connection, request), DiagReturnCode::IsoConditionsNotCorrect);
        assert_eq!(
            cut.request_results(connection, request),
            DiagReturnCode::IsoConditionsNotCorrect
        );
    }

    #[test]
    fn disable_sequence_check() {
        let cut = {
            static CUT: TestableRoutineControlJob =
                TestableRoutineControlJob::new(&CUT, false, false);
            &CUT
        };
        assert!(cut.job.is_sequence_check_enabled());
        cut.job.disable_sequence_check();
        assert!(!cut.job.is_sequence_check_enabled());
    }

    #[test]
    fn get_stop_routine_and_get_request_routine_results() {
        let cut = {
            static CUT: TestableRoutineControlJob =
                TestableRoutineControlJob::new(&CUT, false, false);
            &CUT
        };
        assert!(core::ptr::addr_eq(cut.job.stop_routine(), &cut.stop_routine));
        assert!(core::ptr::addr_eq(
            cut.job.request_routine_results(),
            &cut.request_routine_results
        ));
        assert!(cut.job.has_stop_routine());
        assert!(cut.job.has_request_results_routine());
        let null = {
            static CUT: TestableRoutineControlJob =
                TestableRoutineControlJob::new(&CUT, true, false);
            &CUT
        };
        assert!(!null.job.has_stop_routine());
        assert!(!null.job.has_request_results_routine());
    }

    #[test]
    #[should_panic(expected = "stop routine must not be null")]
    fn get_stop_routine_should_panic_if_the_node_is_null() {
        let _ = {
            static CUT: TestableRoutineControlJob =
                TestableRoutineControlJob::new(&CUT, true, false);
            &CUT
        }
        .job
        .stop_routine();
    }

    #[test]
    #[should_panic(expected = "request routine results must not be null")]
    fn get_request_routine_results_should_panic_if_the_node_is_null() {
        let _ = {
            static CUT: TestableRoutineControlJob =
                TestableRoutineControlJob::new(&CUT, true, false);
            &CUT
        }
        .job
        .request_routine_results();
    }

    #[test]
    fn process_should_return_ok_if_identifier_is_start_routine() {
        let _guard = serial();
        let cut = {
            static CUT: TestableRoutineControlJob =
                TestableRoutineControlJob::new(&CUT, false, true);
            &CUT
        };
        let connection = connection(0x01);
        assert_eq!(cut.execute(connection, cells(&ROUTINE_IDENTIFIER)), DiagReturnCode::Ok);
        assert!(cut.job.is_started());
        assert_eq!(SESSION_MANAGER.accepted_ids(), [0x3101_F00A]);
    }

    #[test]
    fn process_stop_routine() {
        let _guard = serial();
        let request = cells(&ROUTINE_IDENTIFIER);
        // Not started: a sequence error.
        let cut = {
            static CUT: TestableRoutineControlJob =
                TestableRoutineControlJob::new(&CUT, false, true);
            &CUT
        };
        assert_eq!(cut.execute(connection(0x02), request), DiagReturnCode::IsoRequestSequenceError);
        // Without the sequence check, stop is asked, and says no.
        cut.job.disable_sequence_check();
        assert_eq!(cut.execute(connection(0x02), request), DiagReturnCode::IsoConditionsNotCorrect);
        // Started, and stop fails: the routine stays started.
        let cut = {
            static CUT: TestableRoutineControlJob =
                TestableRoutineControlJob::new(&CUT, false, true);
            &CUT
        };
        cut.job.set_started(true);
        assert_eq!(cut.execute(connection(0x02), request), DiagReturnCode::IsoConditionsNotCorrect);
        assert!(cut.job.is_started());
        // Started, and stop succeeds: the routine is no longer started.
        cut.stop_result.set(Some(DiagReturnCode::Ok));
        assert_eq!(cut.execute(connection(0x02), request), DiagReturnCode::Ok);
        assert!(!cut.job.is_started());
    }

    #[test]
    fn process_request_routine_results() {
        let _guard = serial();
        let request = cells(&ROUTINE_IDENTIFIER);
        let cut = {
            static CUT: TestableRoutineControlJob =
                TestableRoutineControlJob::new(&CUT, false, true);
            &CUT
        };
        assert_eq!(cut.execute(connection(0x03), request), DiagReturnCode::IsoRequestSequenceError);
        cut.job.disable_sequence_check();
        assert_eq!(cut.execute(connection(0x03), request), DiagReturnCode::IsoConditionsNotCorrect);
        let cut = {
            static CUT: TestableRoutineControlJob =
                TestableRoutineControlJob::new(&CUT, false, true);
            &CUT
        };
        cut.job.set_started(true);
        assert_eq!(cut.execute(connection(0x03), request), DiagReturnCode::IsoConditionsNotCorrect);
    }

    #[test]
    fn process_should_return_iso_subfunction_not_supported_for_another_subfunction() {
        let _guard = serial();
        let cut = {
            static CUT: TestableRoutineControlJob =
                TestableRoutineControlJob::new(&CUT, false, true);
            &CUT
        };
        assert_eq!(
            cut.execute(connection(0xFF), cells(&ROUTINE_IDENTIFIER)),
            DiagReturnCode::IsoSubfunctionNotSupported
        );
    }

    #[test]
    fn the_nodes_process_through_the_routine() {
        let _guard = serial();
        let cut = {
            static CUT: TestableRoutineControlJob =
                TestableRoutineControlJob::new(&CUT, false, true);
            &CUT
        };
        cut.job.set_started(true);
        cut.stop_result.set(Some(DiagReturnCode::Ok));
        assert_eq!(
            cut.stop_routine.execute(connection(0x02), cells(&ROUTINE_IDENTIFIER)),
            DiagReturnCode::Ok
        );
        assert!(!cut.job.is_started());
        assert_eq!(SESSION_MANAGER.accepted_ids(), [0x3102_F00A]);
    }
}
