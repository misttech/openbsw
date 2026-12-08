// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Port of the reference application's `systems/UdsSystem.h` and `.cpp`: the lifecycle
//! component that owns the diagnostic dispatcher, the session control and every job the
//! application answers, and registers the dispatcher with the transport system.
//!
//! The C++ class names the application's `TransportSystem`, its bus ids, its
//! `TransportConfiguration` and its GLOBAL logger component. Those belong to the
//! application crate, so [`UdsSystem`] takes them as parameters: the transport system
//! through the [`TransportSystem`] trait, the rest as values. An application declares one
//! `static`:
//!
//! ```ignore
//! static UDS_SYSTEM: UdsSystem<LockType> = UdsSystem::new(
//!     &UDS_SYSTEM,
//!     &TRANSPORT_SYSTEM,
//!     TASK_UDS,
//!     LOGICAL_ADDRESS,
//!     busid::SELFDIAG,
//!     TransportConfiguration::REFERENCE_APP,
//!     &GLOBAL,
//! );
//! ```
//!
//! and adds it to the lifecycle manager at the level the C++ application does.
//!
//! With the `demo-services` feature (`PLATFORM_SUPPORT_UDS_DEMO_SERVICES`, on for the
//! reference boards) the demo jobs are registered and requests from any source are
//! accepted; without it the library's ClearDiagnosticInformation and ReadDTCInformation
//! are. Not ported: the `AsyncDiagHelper` member, which the application constructs and
//! never uses, and `etl::singleton_base`, which the `static` replaces.

#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

use core::cell::Cell;

use openbsw_async::{ContextType, QueueNode, Runnable, TimeUnit, Timeout};
use openbsw_lifecycle::{ComponentBase, LifecycleComponent};
use openbsw_timer::Lock;
use openbsw_transport::{ShutdownListener, TransportLayer};
use openbsw_uds::jobs::{ReadIdentifierFromMemory, WriteIdentifierToMemory};
#[cfg(not(feature = "demo-services"))]
use openbsw_uds::services::{ClearDiagnosticInformation, ReadDTCInformation};
use openbsw_uds::services::{
    CommunicationControl, DiagnosticSessionControl, ReadDataByIdentifier, RequestRoutineResults,
    RoutineControl, StartRoutine, StopRoutine, TesterPresent, WriteDataByIdentifier,
};
#[cfg(feature = "demo-services")]
use openbsw_uds::services::{ECUReset, HardReset};
use openbsw_uds::{
    DiagDispatcher, DiagJob, DiagJobRoot, DiagSessionManager, DiagnosisConfiguration,
    TransportConfiguration, set_default_diag_session_manager, set_diag_job_root,
};
use openbsw_uds_configuration::{
    ALL_SESSIONS, APPLICATION_EXTENDED_SESSION_MASK, DIAG_SESSIONS, DummySessionPersistence,
    UdsLifecycleConnector,
};
use openbsw_uds_demo_services::ReadIdentifierPot;
#[cfg(feature = "demo-services")]
use openbsw_uds_demo_services::{
    DemoClearDtc, DemoControlDtcSetting, DemoDtcManager, DemoReadDtcInfo, DemoRoutine,
    DemoSecurityAccess, DemoWriteVin,
};
use openbsw_util::logger::LoggerComponent;

/// What the UDS system asks of the application's transport system: the port of
/// `transport::ITransportSystem` (`application/include/transport/ITransportSystem.h`),
/// without `getTransportMessageProvider`, which the UDS system does not call. The
/// application's `TransportSystem` implements it by handing the layer to its router.
pub trait TransportSystem: Sync {
    /// Add a transport layer as a routing target.
    fn add_transport_layer(&'static self, layer: &'static dyn TransportLayer);
    /// Remove a transport layer as a routing target.
    fn remove_transport_layer(&'static self, layer: &'static dyn TransportLayer);
}

/// The response to ReadDataByIdentifier 0xCF01 (`responseData22Cf01`).
static RESPONSE_DATA_22CF01: [u8; 24] = [
    0x01, 0x02, 0x00, 0x02, 0x22, 0x02, 0x16, 0x0F, 0x01, 0x00, 0x00, 0x6D, 0x2F, 0x00, 0x00, 0x01,
    0x06, 0x00, 0x00, 0x8F, 0xE0, 0x00, 0x00, 0x01,
];

/// VIN (DID F190) - 17-byte writable scratchpad (`vinData`), as it starts.
#[cfg(feature = "demo-services")]
const VIN_DATA: [u8; 17] = *b"OBSWSTM3200000001";
/// SW version (DID F195) - read-only.
#[cfg(feature = "demo-services")]
static SW_VERSION_DATA: [u8; 11] = *b"1.0.0-stm32";
/// ECU serial number (DID F18C).
#[cfg(feature = "demo-services")]
static ECU_SERIAL_DATA: [u8; 14] = *b"OBSW-STM32-001";
/// HW version (DID F193).
#[cfg(feature = "demo-services")]
static HW_VERSION_DATA: [u8; 6] = *b"HW-1.0";
/// Supplier ID (DID F18A).
#[cfg(feature = "demo-services")]
static SUPPLIER_ID_DATA: [u8; 12] = *b"Eclipse-OBSW";
/// Boot SW version (DID F180).
#[cfg(feature = "demo-services")]
static BOOT_SW_VERSION_DATA: [u8; 8] = *b"BOOT-1.0";

/// Memory a data identifier is written to and read from (the C++ file-scope arrays
/// `storedData2eCf03` and `vinData`).
struct DiagMemory<const N: usize>([Cell<u8>; N]);

// SAFETY: the jobs that read and write the memory run on the diagnostic context only, as
// in the C++ application.
unsafe impl<const N: usize> Sync for DiagMemory<N> {}

impl<const N: usize> DiagMemory<N> {
    const fn new(bytes: [u8; N]) -> Self {
        let mut cells = [const { Cell::new(0) }; N];
        let mut i = 0;
        while i < N {
            cells[i] = Cell::new(bytes[i]);
            i += 1;
        }
        Self(cells)
    }
}

/// Told when the dispatcher has shut down (`UdsSystem::shutdownComplete`).
struct ShutdownComplete<L: Lock + 'static> {
    owner: &'static UdsSystem<L>,
}

impl<L: Lock + 'static> ShutdownListener for ShutdownComplete<L> {
    fn shutdown_done(&self, _layer: &'static dyn TransportLayer) {
        self.owner.timeout.cancel();
        self.owner.transition_done();
    }
}

/// The UDS component; `L` is the platform's lock (`::async::LockType`).
pub struct UdsSystem<L: Lock + 'static> {
    base: ComponentBase,
    uds_lifecycle_connector: UdsLifecycleConnector,
    transport_system: &'static dyn TransportSystem,
    dummy_session_persistence: DummySessionPersistence,
    job_root: DiagJobRoot,
    diagnostic_session_control: DiagnosticSessionControl,
    #[cfg(not(feature = "demo-services"))]
    clear_diagnostic_information: ClearDiagnosticInformation,
    communication_control: CommunicationControl,
    /// `_udsConfiguration`, `_connectionPool` and `_sendJobQueue`.
    uds_configuration: DiagnosisConfiguration<5, 16>,
    uds_dispatcher: DiagDispatcher<L>,
    read_data_by_identifier: ReadDataByIdentifier,
    write_data_by_identifier: WriteDataByIdentifier,
    routine_control: RoutineControl,
    start_routine: StartRoutine,
    stop_routine: StopRoutine,
    request_routine_results: RequestRoutineResults,
    read_22cf01: ReadIdentifierFromMemory,
    read_22cf02: ReadIdentifierPot,
    stored_data_2ecf03: DiagMemory<3>,
    write_2ecf03: WriteIdentifierToMemory,
    #[cfg(feature = "demo-services")]
    vin_data: DiagMemory<17>,
    #[cfg(feature = "demo-services")]
    read_f190: ReadIdentifierFromMemory,
    #[cfg(feature = "demo-services")]
    write_f190: DemoWriteVin,
    #[cfg(feature = "demo-services")]
    read_f195: ReadIdentifierFromMemory,
    #[cfg(feature = "demo-services")]
    read_f18c: ReadIdentifierFromMemory,
    #[cfg(feature = "demo-services")]
    read_f193: ReadIdentifierFromMemory,
    #[cfg(feature = "demo-services")]
    read_f18a: ReadIdentifierFromMemory,
    #[cfg(feature = "demo-services")]
    read_f180: ReadIdentifierFromMemory,
    tester_present: TesterPresent,
    #[cfg(not(feature = "demo-services"))]
    read_dtc_information: ReadDTCInformation,
    #[cfg(feature = "demo-services")]
    ecu_reset: ECUReset,
    #[cfg(feature = "demo-services")]
    hard_reset: HardReset,
    #[cfg(feature = "demo-services")]
    security_access: DemoSecurityAccess,
    #[cfg(feature = "demo-services")]
    dtc_manager: DemoDtcManager,
    #[cfg(feature = "demo-services")]
    clear_dtc: DemoClearDtc,
    #[cfg(feature = "demo-services")]
    read_dtc_info: DemoReadDtcInfo,
    #[cfg(feature = "demo-services")]
    control_dtc_setting: DemoControlDtcSetting,
    #[cfg(feature = "demo-services")]
    routine_ff00: DemoRoutine,
    #[cfg(feature = "demo-services")]
    routine_ff01: DemoRoutine,
    #[cfg(feature = "demo-services")]
    routine_ff02: DemoRoutine,
    context: ContextType,
    shutdown_complete: ShutdownComplete<L>,
    timeout: Timeout,
    node: QueueNode<dyn Runnable>,
}

/// How many jobs `addDiagJobs` adds.
#[cfg(feature = "demo-services")]
const JOB_COUNT: usize = 34;
/// How many jobs `addDiagJobs` adds.
#[cfg(not(feature = "demo-services"))]
const JOB_COUNT: usize = 14;

impl<L: Lock + 'static> UdsSystem<L> {
    /// A UDS system whose transitions and dispatcher run on `context`, answering as
    /// `uds_address` through `transport_system`, given its own `'static` address. The
    /// application's values the C++ class names directly come as parameters:
    /// `selfdiag_bus_id` is `busid::SELFDIAG`, `transport_configuration` what the library
    /// reads of `TransportConfiguration`, and `global` the GLOBAL logger component.
    pub const fn new(
        this: &'static Self,
        transport_system: &'static dyn TransportSystem,
        context: ContextType,
        uds_address: u16,
        selfdiag_bus_id: u8,
        transport_configuration: TransportConfiguration,
        global: &'static LoggerComponent,
    ) -> Self {
        Self {
            base: ComponentBase::with_context(context),
            uds_lifecycle_connector: UdsLifecycleConnector::new(),
            transport_system,
            dummy_session_persistence: DummySessionPersistence::new(),
            job_root: DiagJobRoot::new(),
            diagnostic_session_control: DiagnosticSessionControl::new(
                &this.uds_lifecycle_connector,
                context,
                &this.dummy_session_persistence,
                &DIAG_SESSIONS,
            ),
            #[cfg(not(feature = "demo-services"))]
            clear_diagnostic_information: ClearDiagnosticInformation::new(),
            communication_control: CommunicationControl::new(APPLICATION_EXTENDED_SESSION_MASK),
            uds_configuration: DiagnosisConfiguration::new(
                uds_address,
                transport_configuration.functional_address,
                transport_configuration.diag_payload_size,
                selfdiag_bus_id,
                true,                            // activate outgoing pending
                cfg!(feature = "demo-services"), // accept all requests
                true,                            // copy functional requests
                context,
                transport_configuration,
            ),
            uds_dispatcher: DiagDispatcher::new(
                &this.uds_dispatcher,
                &this.uds_configuration,
                selfdiag_bus_id,
                &this.diagnostic_session_control,
                &this.job_root,
                global,
            ),
            read_data_by_identifier: ReadDataByIdentifier::new(),
            write_data_by_identifier: WriteDataByIdentifier::new(),
            routine_control: RoutineControl::new(),
            start_routine: StartRoutine::new(),
            stop_routine: StopRoutine::new(),
            request_routine_results: RequestRoutineResults::new(),
            read_22cf01: ReadIdentifierFromMemory::new(0xCF01, &RESPONSE_DATA_22CF01, ALL_SESSIONS),
            read_22cf02: ReadIdentifierPot::new(ALL_SESSIONS),
            stored_data_2ecf03: DiagMemory::new([0; 3]),
            write_2ecf03: WriteIdentifierToMemory::new(
                0xCF03,
                &this.stored_data_2ecf03.0,
                ALL_SESSIONS,
            ),
            #[cfg(feature = "demo-services")]
            vin_data: DiagMemory::new(VIN_DATA),
            #[cfg(feature = "demo-services")]
            read_f190: ReadIdentifierFromMemory::with_memory(
                0xF190,
                &this.vin_data.0,
                ALL_SESSIONS,
            ),
            #[cfg(feature = "demo-services")]
            write_f190: DemoWriteVin::new(0xF190, &this.vin_data.0),
            #[cfg(feature = "demo-services")]
            read_f195: ReadIdentifierFromMemory::new(0xF195, &SW_VERSION_DATA, ALL_SESSIONS),
            #[cfg(feature = "demo-services")]
            read_f18c: ReadIdentifierFromMemory::new(0xF18C, &ECU_SERIAL_DATA, ALL_SESSIONS),
            #[cfg(feature = "demo-services")]
            read_f193: ReadIdentifierFromMemory::new(0xF193, &HW_VERSION_DATA, ALL_SESSIONS),
            #[cfg(feature = "demo-services")]
            read_f18a: ReadIdentifierFromMemory::new(0xF18A, &SUPPLIER_ID_DATA, ALL_SESSIONS),
            #[cfg(feature = "demo-services")]
            read_f180: ReadIdentifierFromMemory::new(0xF180, &BOOT_SW_VERSION_DATA, ALL_SESSIONS),
            tester_present: TesterPresent::new(),
            #[cfg(not(feature = "demo-services"))]
            read_dtc_information: ReadDTCInformation::new(),
            #[cfg(feature = "demo-services")]
            ecu_reset: ECUReset::new(),
            #[cfg(feature = "demo-services")]
            hard_reset: HardReset::new(&this.uds_lifecycle_connector, &this.uds_dispatcher),
            #[cfg(feature = "demo-services")]
            security_access: DemoSecurityAccess::new(),
            #[cfg(feature = "demo-services")]
            dtc_manager: DemoDtcManager::new(),
            #[cfg(feature = "demo-services")]
            clear_dtc: DemoClearDtc::new(&this.dtc_manager),
            #[cfg(feature = "demo-services")]
            read_dtc_info: DemoReadDtcInfo::new(&this.dtc_manager),
            #[cfg(feature = "demo-services")]
            control_dtc_setting: DemoControlDtcSetting::new(&this.dtc_manager),
            #[cfg(feature = "demo-services")]
            routine_ff00: DemoRoutine::new(&this.routine_ff00, 0xFF00),
            #[cfg(feature = "demo-services")]
            routine_ff01: DemoRoutine::new(&this.routine_ff01, 0xFF01),
            #[cfg(feature = "demo-services")]
            routine_ff02: DemoRoutine::new(&this.routine_ff02, 0xFF02),
            context,
            shutdown_complete: ShutdownComplete { owner: this },
            timeout: Timeout::new(),
            node: QueueNode::new(),
        }
    }

    /// The dispatcher (`getUdsDispatcher`).
    pub fn uds_dispatcher(&self) -> &DiagDispatcher<L> {
        &self.uds_dispatcher
    }

    /// The session manager (`getDiagSessionManager`).
    pub fn diag_session_manager(&'static self) -> &'static dyn DiagSessionManager {
        &self.diagnostic_session_control
    }

    /// The session control (`getDiagnosticSessionControl`).
    pub fn diagnostic_session_control(&self) -> &DiagnosticSessionControl {
        &self.diagnostic_session_control
    }

    /// CommunicationControl (`getCommunicationControl`).
    pub fn communication_control(&self) -> &CommunicationControl {
        &self.communication_control
    }

    /// ReadDataByIdentifier (`getReadDataByIdentifier`).
    pub fn read_data_by_identifier(&self) -> &ReadDataByIdentifier {
        &self.read_data_by_identifier
    }

    /// The DTC manager of the demo services, for whoever reports faults.
    #[cfg(feature = "demo-services")]
    pub fn dtc_manager(&self) -> &DemoDtcManager {
        &self.dtc_manager
    }

    /// The jobs, in the order `addDiagJobs` adds and `removeDiagJobs` removes them.
    #[cfg(feature = "demo-services")]
    fn jobs(&'static self) -> [&'static dyn DiagJob; JOB_COUNT] {
        [
            // 22 - ReadDataByIdentifier
            &self.read_data_by_identifier,
            &self.read_22cf01,
            &self.read_22cf02,
            // 2E - WriteDataByIdentifier
            &self.write_data_by_identifier,
            &self.write_2ecf03,
            // 31 - Routine Control
            &self.routine_control,
            &self.start_routine,
            &self.stop_routine,
            &self.request_routine_results,
            // Services
            &self.tester_present,
            &self.diagnostic_session_control,
            &self.communication_control,
            // 11 - ECUReset
            &self.ecu_reset,
            &self.hard_reset,
            // 14 - ClearDiagnosticInformation
            &self.clear_dtc,
            // 19 - ReadDTCInformation
            &self.read_dtc_info,
            // 22 - ReadDataByIdentifier (demo DIDs)
            &self.read_f190,
            &self.read_f195,
            &self.read_f18c,
            &self.read_f193,
            &self.read_f18a,
            &self.read_f180,
            // 27 - SecurityAccess
            &self.security_access,
            // 2E - WriteDataByIdentifier (demo DIDs)
            &self.write_f190,
            // 31 - Routine Control (demo routines)
            self.routine_ff00.start_routine(),
            self.routine_ff00.stop_routine(),
            self.routine_ff00.request_routine_results(),
            self.routine_ff01.start_routine(),
            self.routine_ff01.stop_routine(),
            self.routine_ff01.request_routine_results(),
            self.routine_ff02.start_routine(),
            self.routine_ff02.stop_routine(),
            self.routine_ff02.request_routine_results(),
            // 85 - ControlDTCSetting
            &self.control_dtc_setting,
        ]
    }

    /// The jobs, in the order `addDiagJobs` adds and `removeDiagJobs` removes them.
    #[cfg(not(feature = "demo-services"))]
    fn jobs(&'static self) -> [&'static dyn DiagJob; JOB_COUNT] {
        [
            // 14 - ClearDiagnosticInformation (the demo services register their
            // DTC-manager-backed 0x14/0x19 jobs instead)
            &self.clear_diagnostic_information,
            // 22 - ReadDataByIdentifier
            &self.read_data_by_identifier,
            &self.read_22cf01,
            &self.read_22cf02,
            // 2E - WriteDataByIdentifier
            &self.write_data_by_identifier,
            &self.write_2ecf03,
            // 31 - Routine Control
            &self.routine_control,
            &self.start_routine,
            &self.stop_routine,
            &self.request_routine_results,
            // Services
            &self.tester_present,
            &self.diagnostic_session_control,
            &self.communication_control,
            &self.read_dtc_information,
        ]
    }
}

impl<L: Lock + 'static> LifecycleComponent for UdsSystem<L> {
    fn base(&self) -> &ComponentBase {
        &self.base
    }

    fn init(&'static self) {
        let _ = self.uds_dispatcher.init();
        set_default_diag_session_manager(Some(&self.diagnostic_session_control));
        // The C++ root registers itself when constructed.
        set_diag_job_root(Some(&self.job_root));
        self.diagnostic_session_control.set_diag_dispatcher(Some(&self.uds_dispatcher));
        self.transport_system.add_transport_layer(&self.uds_dispatcher);
        for job in self.jobs() {
            let _ = self.job_root.base().add_abstract_diag_job(job);
        }
        self.transition_done();
    }

    fn run(&'static self) {
        forkpoint::assert_reachable!("lifecycle: the uds system runs");
        openbsw_async::schedule_at_fixed_rate(
            self.context,
            self,
            &self.timeout,
            10,
            TimeUnit::Milliseconds,
        );
        self.transition_done();
    }

    fn shutdown(&'static self) {
        for job in self.jobs() {
            self.job_root.base().remove_abstract_diag_job(job);
        }
        self.diagnostic_session_control.set_diag_dispatcher(None);
        self.diagnostic_session_control.shutdown();
        self.transport_system.remove_transport_layer(&self.uds_dispatcher);
        let _ = self.uds_dispatcher.shutdown(&self.shutdown_complete);
    }
}

impl<L: Lock + 'static> Runnable for UdsSystem<L> {
    fn execute(&self) {}

    fn node(&self) -> &QueueNode<dyn Runnable> {
        &self.node
    }
}

#[cfg(all(test, feature = "demo-services"))]
mod tests;
