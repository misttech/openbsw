// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The port of `DemoRoutine.h` and `.cpp`.

use openbsw_uds::jobs::{Routine, RoutineControlJob, RoutineControlJobNode};
use openbsw_uds::{
    DiagJob, DiagReturnCode, DiagSessionMask, IncomingDiagConnection, JobBase, Request, ServiceId,
};

/// Demo routine for the diagnostic demo. Handles start/stop/requestResults for a single
/// routine ID. Answers each with the subfunction and the routine ID, and needs no start
/// before a stop or a result.
pub struct DemoRoutine {
    job: RoutineControlJob,
    /// The routine ID, high byte first.
    routine_id: [u8; 2],
    stop_node: RoutineControlJobNode,
    results_node: RoutineControlJobNode,
}

impl DemoRoutine {
    /// The routine `routine_id`, given its own `'static` address (its nodes name it).
    pub const fn new(this: &'static Self, routine_id: u16) -> Self {
        let [high, low] = routine_id.to_be_bytes();
        Self {
            // Start routine: [0x31, 0x01, routineId_hi, routineId_lo].
            job: RoutineControlJob::new(
                &[ServiceId::ROUTINE_CONTROL, 0x01, high, low],
                Some(&this.stop_node),
                Some(&this.results_node),
                DiagSessionMask::ALL_SESSIONS,
            )
            .without_sequence_check(),
            routine_id: [high, low],
            // Stop routine: [0x31, 0x02, routineId_hi, routineId_lo].
            stop_node: RoutineControlJobNode::new(
                &[ServiceId::ROUTINE_CONTROL, 0x02, high, low],
                this,
                DiagSessionMask::ALL_SESSIONS,
            ),
            // Request results: [0x31, 0x03, routineId_hi, routineId_lo].
            results_node: RoutineControlJobNode::new(
                &[ServiceId::ROUTINE_CONTROL, 0x03, high, low],
                this,
                DiagSessionMask::ALL_SESSIONS,
            ),
        }
    }

    /// The job for startRoutine: the routine itself (`getStartRoutine`).
    pub fn start_routine(&'static self) -> &'static dyn DiagJob {
        self
    }

    /// The job for stopRoutine (`getStopRoutine`).
    pub fn stop_routine(&self) -> &'static dyn DiagJob {
        self.job.stop_routine()
    }

    /// The job for requestRoutineResults (`getRequestRoutineResults`).
    pub fn request_routine_results(&self) -> &'static dyn DiagJob {
        self.job.request_routine_results()
    }

    fn answer(
        &'static self,
        connection: &'static IncomingDiagConnection,
        sub_function: u8,
    ) -> DiagReturnCode {
        let response = connection.release_request_get_response();
        let _ = response.append_u8(sub_function);
        let _ = response.append_u8(self.routine_id[0]);
        let _ = response.append_u8(self.routine_id[1]);
        let _ = connection.send_positive_response_internal(response.length() as u16, self);
        forkpoint::assert_reachable!("uds: a routine is controlled");
        DiagReturnCode::Ok
    }
}

impl DiagJob for DemoRoutine {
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

impl Routine for DemoRoutine {
    fn routine_control_job(&self) -> &RoutineControlJob {
        &self.job
    }

    fn start(
        &'static self,
        connection: &'static IncomingDiagConnection,
        _request: Request<'_>,
    ) -> DiagReturnCode {
        self.answer(connection, 0x01)
    }

    fn stop(
        &'static self,
        connection: &'static IncomingDiagConnection,
        _request: Request<'_>,
    ) -> DiagReturnCode {
        self.answer(connection, 0x02)
    }

    fn request_results(
        &'static self,
        connection: &'static IncomingDiagConnection,
        _request: Request<'_>,
    ) -> DiagReturnCode {
        self.answer(connection, 0x03)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static CUT: DemoRoutine = DemoRoutine::new(&CUT, 0xFF01);

    #[test]
    fn the_three_jobs_name_the_routine() {
        assert_eq!(CUT.start_routine().base().request_id(), 0x3101_FF01);
        assert_eq!(CUT.stop_routine().base().request_id(), 0x3102_FF01);
        assert_eq!(CUT.request_routine_results().base().request_id(), 0x3103_FF01);
        assert!(!CUT.job.is_sequence_check_enabled());
        assert_eq!(CUT.base().prefix_length(), 2);
    }
}
