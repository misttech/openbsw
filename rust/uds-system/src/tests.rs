// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The UDS system end to end on the host: whole requests enter through the real
//! `TransportRouterSimple` as a CAN transport layer would hand them over, are dispatched,
//! and the answers come back to the "CAN" layer. The cases are those of the reference
//! application's integration tests (`test/pyTest/uds`) and of each demo service; where the
//! integration tests state no answer, it is derived from the C++ sources.

extern crate std;

use core::cell::Cell;
use std::string::String;
use std::sync::{Mutex, MutexGuard};
use std::vec::Vec;

use openbsw_async::mock::MockAsync;
use openbsw_timer::NoLock;
use openbsw_transport::logical_address::{LogicalAddress, LogicalAddressConverter};
use openbsw_transport::{
    LayerErrorCode, LayerNode, ProcessingResult, ProvidingListenerHelper, ReceiveResult,
    RouterBuffers, RouterConfig, TransportMessage, TransportMessageListener,
    TransportMessageProcessedListener, TransportMessageProvider, TransportRouterSimple,
};
use openbsw_uds::DispatcherControl;
use openbsw_util::format::{Arg, PrintfFormatter};
use openbsw_util::logger::{
    ComponentInfo, ComponentMapping, Level, LevelInfo, Logger, LoggerOutput,
};
use openbsw_util::stream::StringBufferOutputStream;

use super::*;

const CONTEXT: ContextType = 1;
const SELFDIAG: u8 = 1;
const CAN_0: u8 = 2;
const ETH_0: u8 = 3;
const ETH_1: u8 = 4;
const LOGICAL_ADDRESS: u16 = 0x002A;
const TESTER: u16 = 0x00F1;
const FUNCTIONAL: u16 = 0x00DF;

static GLOBAL: LoggerComponent = LoggerComponent::new();

// The reference application's `TransportConfiguration`.

const fn tester(address_2byte: u16, address_1byte: u16) -> LogicalAddress {
    LogicalAddress { address_2byte, address_1byte }
}

static TESTER_ADDRESS_RANGE: [LogicalAddress; 12] = [
    tester(0x0EF0, 0x00F0),
    tester(0x0EF1, 0x00F1),
    tester(0x0EF2, 0x00F2),
    tester(0x0EF3, 0x00F3),
    tester(0x0EF4, 0x00F4),
    tester(0x0EF5, 0x00F5),
    tester(0x0EF6, 0x00F6),
    tester(0x0EF7, 0x00F7),
    tester(0x0EF8, 0x00F8),
    tester(0x0EF9, 0x00F9),
    tester(0x0EFA, 0x00FA),
    tester(0x0EFB, 0x00FB),
];
static CONVERTER: LogicalAddressConverter = LogicalAddressConverter::new(&[&TESTER_ADDRESS_RANGE]);

fn is_1byte_diag_address_bus(bus_id: u8) -> bool {
    bus_id != ETH_0 && bus_id != ETH_1
}

fn convert_2byte_address_to_1byte(address: u16) -> u16 {
    if address & 0xFF00 != 0x0E00 {
        return address;
    }
    CONVERTER.convert_2byte_address_to_1byte(address)
}

fn convert_1byte_address_to_2byte(address: u16) -> u16 {
    if address & 0xFFF0 != 0x00F0 {
        return address;
    }
    CONVERTER.convert_1byte_address_to_2byte(address)
}

const ROUTER_CONFIG: RouterConfig = RouterConfig {
    selfdiag_bus_id: SELFDIAG,
    can_bus_id: CAN_0,
    eth_bus_id: None,
    functional_address: FUNCTIONAL,
    max_functional_payload: 6,
    is_1byte_diag_address_bus,
    convert_1byte_address_to_2byte,
    convert_2byte_address_to_1byte,
};

// The log, as the console shows it without the timestamp and the logger's name.

struct LogCapture(Mutex<Vec<String>>);

const COMPONENTS: [(&LoggerComponent, &str); 4] = [
    (&openbsw_uds::UDS, "UDS"),
    (&openbsw_transport::TPROUTER, "TPROUTER"),
    (&openbsw_transport::TRANSPORT, "TRANSPORT"),
    (&GLOBAL, "GLOBAL"),
];

impl ComponentMapping for LogCapture {
    fn is_enabled(&self, _component_index: u8, _level: Level) -> bool {
        true
    }

    fn level(&self, _component_index: u8) -> Level {
        Level::Debug
    }

    fn level_info(&self, level: Level) -> LevelInfo {
        LevelInfo::new(Some(&LevelInfo::default_table()[level as usize]))
    }

    fn component_info(&self, component_index: u8) -> ComponentInfo {
        ComponentInfo::new(component_index, None)
    }
}

impl LoggerOutput for LogCapture {
    fn log_output(
        &self,
        component_info: &ComponentInfo,
        level_info: &LevelInfo,
        format: &[u8],
        args: &[Arg<'_>],
    ) {
        let mut buffer = [0u8; 300];
        let mut stream = StringBufferOutputStream::new(&mut buffer, b"", b"");
        PrintfFormatter::new(&mut stream, true).format_args(format, args);
        let component = COMPONENTS[usize::from(component_info.index())].1;
        let level = String::from_utf8_lossy(level_info.name().string()).into_owned();
        let text = String::from_utf8_lossy(stream.string()).into_owned();
        self.0.lock().unwrap().push(std::format!("{component}: {level}: {text}"));
    }
}

static LOG: LogCapture = LogCapture(Mutex::new(Vec::new()));

fn take_log() -> Vec<String> {
    core::mem::take(&mut *LOG.0.lock().unwrap())
}

/// The CAN transport layer as the router sees it: an answer handed to it is "sent" at
/// once.
struct CanLayer {
    helper: ProvidingListenerHelper,
    node: LayerNode,
    sent: Mutex<Vec<(u16, u16, Vec<u8>)>>,
}

impl TransportLayer for CanLayer {
    fn bus_id(&self) -> u8 {
        CAN_0
    }

    fn send(
        &'static self,
        message: &'static TransportMessage,
        notification: Option<&'static dyn TransportMessageProcessedListener>,
    ) -> LayerErrorCode {
        self.sent.lock().unwrap().push((
            message.source_id(),
            message.target_id(),
            message.payload().iter().map(Cell::get).collect(),
        ));
        if let Some(notification) = notification {
            notification.transport_message_processed(message, ProcessingResult::NoError);
        }
        LayerErrorCode::Ok
    }

    fn providing_listener_helper(&self) -> &ProvidingListenerHelper {
        &self.helper
    }

    fn node(&self) -> &LayerNode {
        &self.node
    }
}

/// The application's `TransportSystem`: its router takes the layer.
struct TestTransportSystem {
    router: &'static TransportRouterSimple<NoLock>,
}

impl TransportSystem for TestTransportSystem {
    fn add_transport_layer(&'static self, layer: &'static dyn TransportLayer) {
        self.router.add_transport_layer(layer);
    }

    fn remove_transport_layer(&'static self, layer: &'static dyn TransportLayer) {
        self.router.remove_transport_layer(layer);
    }
}

/// The CAN layer's side of a request: gives the message back to the router.
struct RequestListener {
    router: &'static TransportRouterSimple<NoLock>,
    results: Mutex<Vec<ProcessingResult>>,
}

impl TransportMessageProcessedListener for RequestListener {
    fn transport_message_processed(
        &self,
        message: &'static TransportMessage,
        result: ProcessingResult,
    ) {
        self.results.lock().unwrap().push(result);
        self.router.release_transport_message(message);
    }
}

/// One UDS system with its router, its CAN layer and its own clock and run queues.
struct Fixture {
    mock_async: &'static MockAsync<2>,
    router: &'static TransportRouterSimple<NoLock>,
    can: &'static CanLayer,
    listener: &'static RequestListener,
    system: &'static UdsSystem<NoLock>,
    _serial: MutexGuard<'static, ()>,
}

/// The logger, the async binding, the session manager and the job root are process-wide,
/// so the tests run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

/// A fresh system for one test, initialized and running as after the lifecycle's levels.
macro_rules! fixture {
    () => {{
        static MOCK_ASYNC: MockAsync<2> = MockAsync::new([b"main" as &[u8], b"uds"]);
        static BUFFERS: RouterBuffers = RouterBuffers::new();
        static ROUTER: TransportRouterSimple<NoLock> =
            TransportRouterSimple::new(&ROUTER, ROUTER_CONFIG, &BUFFERS);
        static CAN: CanLayer = CanLayer {
            helper: ProvidingListenerHelper::new(CAN_0),
            node: LayerNode::new(),
            sent: Mutex::new(Vec::new()),
        };
        static LISTENER: RequestListener =
            RequestListener { router: &ROUTER, results: Mutex::new(Vec::new()) };
        static TRANSPORT_SYSTEM: TestTransportSystem = TestTransportSystem { router: &ROUTER };
        static SYSTEM: UdsSystem<NoLock> = UdsSystem::new(
            &SYSTEM,
            &TRANSPORT_SYSTEM,
            CONTEXT,
            LOGICAL_ADDRESS,
            SELFDIAG,
            TransportConfiguration::REFERENCE_APP,
            &GLOBAL,
        );
        Fixture::start(&MOCK_ASYNC, &ROUTER, &CAN, &LISTENER, &SYSTEM)
    }};
}

impl Fixture {
    fn start(
        mock_async: &'static MockAsync<2>,
        router: &'static TransportRouterSimple<NoLock>,
        can: &'static CanLayer,
        listener: &'static RequestListener,
        system: &'static UdsSystem<NoLock>,
    ) -> Self {
        let serial = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        for (index, (component, _)) in COMPONENTS.iter().enumerate() {
            component.set_index(index as u8);
        }
        Logger::init(&LOG, &LOG);
        openbsw_async::set_binding(mock_async);
        take_log();
        router.init();
        router.add_transport_layer(can);
        system.init();
        system.run();
        Self { mock_async, router, can, listener, system, _serial: serial }
    }

    /// A request arrives on CAN for `target` and is dispatched; returns what was sent
    /// back, as (source, target, payload).
    fn request_to(&self, target: u16, payload: &[u8]) -> Vec<(u16, u16, Vec<u8>)> {
        let message = self
            .router
            .get_transport_message(CAN_0, TESTER, target, payload.len() as u16, &[])
            .expect("the router has a message");
        message.reset_valid_bytes();
        message.set_source_address(TESTER);
        message.set_target_address(target);
        message.set_payload_length(payload.len() as u16);
        let _ = message.append(payload);
        if self.router.message_received(CAN_0, message, Some(self.listener))
            != ReceiveResult::NoError
        {
            // The CAN layer gives a refused message back.
            self.router.release_transport_message(message);
        }
        self.mock_async.run_runnables(CONTEXT);
        core::mem::take(&mut *self.can.sent.lock().unwrap())
    }

    /// The one answer to `payload` sent to this ECU's address.
    fn answer(&self, payload: &[u8]) -> Vec<u8> {
        let responses = self.request_to(LOGICAL_ADDRESS, payload);
        assert_eq!(responses.len(), 1, "one answer to {payload:02X?}, got {responses:02X?}");
        assert_eq!((responses[0].0, responses[0].1), (LOGICAL_ADDRESS, TESTER));
        responses[0].2.clone()
    }

    /// Let `milliseconds` pass and run what is due on the diagnostic context.
    fn elapse(&self, milliseconds: u64) {
        self.mock_async.elapse(milliseconds * 1000);
        self.mock_async.run_all_due(CONTEXT);
    }
}

fn lines(expected: &[&str]) -> Vec<String> {
    expected.iter().map(|line| String::from(*line)).collect()
}

/// The log of one request answered at once: the router hands out the message, the
/// connection opens, `body` is what the jobs log, and the connection closes once the
/// answer went out. After a negative response the dispatcher asks the connection to
/// terminate while the answer is still on its way, which is logged too: that line ends
/// `body` then.
fn exchange_log(service: &str, body: &[&str], result: &str) -> Vec<String> {
    let mut log = lines(&[
        "TPROUTER: DEBUG: TransportRouterSimple::getTransportMessage : sourceAddress 0xf1, targetId 0x2a",
    ]);
    log.push(std::format!(
        "UDS: DEBUG: Opening incoming connection 0xf1 --> 0x2a, service 0x{service}"
    ));
    log.extend(lines(body));
    log.push(std::format!("UDS: DEBUG: Sent response 0x{result}, tp 0"));
    log.push(std::format!(
        "UDS: DEBUG: IncomingDiagConnection::terminate(): 0xf1 --> 0x2a, service 0x{service}"
    ));
    log
}

#[test]
fn init_adds_the_jobs_in_the_order_of_add_diag_jobs() {
    let f = fixture!();
    let expected: Vec<String> = [
        "22", "22CF01", "22CF02", "2E", "2ECF03", "31", "3101", "3102", "3103", "3E", "10", "28",
        "11", "1101", "14", "19", "22F190", "22F195", "22F18C", "22F193", "22F18A", "22F180", "27",
        "2EF190", "3101FF00", "3102FF00", "3103FF00", "3101FF01", "3102FF01", "3103FF01",
        "3101FF02", "3102FF02", "3103FF02", "85",
    ]
    .iter()
    .map(|id| std::format!("UDS: DEBUG: Add diag job successfully 0x{id}"))
    .collect();
    assert_eq!(expected.len(), 34);
    assert_eq!(take_log(), expected);
    assert!(f.system.uds_dispatcher().is_enabled());
    assert_eq!(f.system.diag_session_manager().active_session().session_byte(), 0x01);
    // The cyclic 10 ms runnable of `run` does nothing.
    f.elapse(30);
    assert!(take_log().is_empty());
}

#[test]
fn tester_present() {
    let f = fixture!();
    take_log();
    assert_eq!(f.answer(&[0x3E, 0x00]), [0x7E, 0x00]);
    assert_eq!(
        take_log(),
        exchange_log(
            "3e",
            &[
                "UDS: DEBUG: Accepted 0x3e, current session: 0x1",
                "UDS: DEBUG: Process diag job 0x3E"
            ],
            "ff"
        )
    );
    // The positive response is suppressed on request; another subfunction is not known.
    assert!(f.request_to(LOGICAL_ADDRESS, &[0x3E, 0x80]).is_empty());
    assert_eq!(f.answer(&[0x3E, 0x01]), [0x7F, 0x3E, 0x12]);
    assert_eq!(f.answer(&[0x3E]), [0x7F, 0x3E, 0x13]);
    // Every request message went back to the router.
    assert_eq!(f.listener.results.lock().unwrap().len(), 4);
}

#[test]
fn diagnostic_session_control() {
    let f = fixture!();
    take_log();
    assert_eq!(f.answer(&[0x10, 0x01]), [0x50, 0x01, 0x00, 0x32, 0x01, 0xF4]);
    assert_eq!(
        take_log(),
        exchange_log(
            "10",
            &[
                "UDS: DEBUG: Accepted 0x10, current session: 0x1",
                "UDS: DEBUG: Process diag job 0x10",
                "UDS: DEBUG: 1 -> 1",
                "UDS: DEBUG: DEFAULT SESSION TIMEOUTS",
                "UDS: DEBUG: switching from session 0x1 to 0x1 ",
                "UDS: DEBUG: Active Session 0x1",
            ],
            "ff"
        )
    );
    assert_eq!(f.answer(&[0x10, 0x03]), [0x50, 0x03, 0x00, 0x32, 0x01, 0xF4]);
    assert_eq!(
        take_log(),
        exchange_log(
            "10",
            &[
                "UDS: DEBUG: Accepted 0x10, current session: 0x1",
                "UDS: DEBUG: Process diag job 0x10",
                "UDS: DEBUG: 1 -> 3",
                "UDS: DEBUG: DEFAULT SESSION TIMEOUTS",
                "UDS: DEBUG: switching from session 0x1 to 0x3 ",
                "UDS: DEBUG: Active Session 0x3",
            ],
            "ff"
        )
    );
    assert_eq!(f.answer(&[0x10, 0x03]), [0x50, 0x03, 0x00, 0x32, 0x01, 0xF4]);
    assert_eq!(f.answer(&[0x10, 0x01]), [0x50, 0x01, 0x00, 0x32, 0x01, 0xF4]);
    // An unknown session, a request too long, and one too short.
    take_log();
    assert_eq!(f.answer(&[0x10, 0x05]), [0x7F, 0x10, 0x12]);
    assert_eq!(
        take_log(),
        exchange_log(
            "10",
            &[
                "UDS: DEBUG: Accepted 0x10, current session: 0x1",
                "UDS: DEBUG: Process diag job 0x10",
                "UDS: DEBUG: 1 -> 5",
                "UDS: DEBUG: IncomingDiagConnection::terminate(): 0xf1 --> 0x2a, service 0x10",
            ],
            "12"
        )
    );
    assert_eq!(f.answer(&[0x10, 0x01, 0x00]), [0x7F, 0x10, 0x13]);
    assert_eq!(f.answer(&[0x10]), [0x7F, 0x10, 0x13]);
    // The positive response is suppressed on request, the switch happens.
    assert!(f.request_to(LOGICAL_ADDRESS, &[0x10, 0x83]).is_empty());
    assert_eq!(f.system.diag_session_manager().active_session().session_byte(), 0x03);
}

#[test]
fn the_extended_session_times_out_back_to_the_default_session() {
    let f = fixture!();
    assert_eq!(f.answer(&[0x10, 0x03]), [0x50, 0x03, 0x00, 0x32, 0x01, 0xF4]);
    // A TesterPresent renews the five seconds.
    f.elapse(4000);
    assert_eq!(f.answer(&[0x3E, 0x00]), [0x7E, 0x00]);
    f.elapse(4999);
    assert_eq!(f.system.diag_session_manager().active_session().session_byte(), 0x03);
    take_log();
    f.elapse(2);
    assert_eq!(
        take_log(),
        lines(&[
            "UDS: WARN: Session timeout in session 0x3",
            "UDS: DEBUG: switching from session 0x3 to 0x1 ",
        ])
    );
    assert_eq!(f.system.diag_session_manager().active_session().session_byte(), 0x01);
    // In the default session nothing times out.
    f.elapse(10_000);
    assert!(take_log().is_empty());
}

#[test]
fn the_application_programming_session() {
    let f = fixture!();
    take_log();
    // From the default session: the programming session's timing, session byte 0x02.
    assert_eq!(f.answer(&[0x10, 0x02]), [0x50, 0x02, 0x00, 0x32, 0x13, 0x88]);
    assert_eq!(
        take_log(),
        exchange_log(
            "10",
            &[
                "UDS: DEBUG: Accepted 0x10, current session: 0x1",
                "UDS: DEBUG: Process diag job 0x10",
                "UDS: DEBUG: 1 -> 2",
                "UDS: DEBUG: PROGRAMMING TIMEOUTS",
                "UDS: DEBUG: switching from session 0x1 to 0x2 ",
                "UDS: DEBUG: Active Session 0x2",
            ],
            "ff"
        )
    );
    // It shares the extended session's index: the dispatcher stays on, jobs of the
    // extended session answer, and it can be requested again or left for either session.
    assert!(f.system.uds_dispatcher().is_enabled());
    assert_eq!(f.answer(&[0x28, 0x00, 0x01]), [0x68, 0x00]);
    assert_eq!(f.answer(&[0x10, 0x02]), [0x50, 0x02, 0x00, 0x32, 0x13, 0x88]);
    assert_eq!(f.answer(&[0x10, 0x03]), [0x50, 0x03, 0x00, 0x32, 0x01, 0xF4]);
    assert_eq!(f.system.diag_session_manager().active_session().session_byte(), 0x03);
    assert_eq!(f.answer(&[0x10, 0x02]), [0x50, 0x02, 0x00, 0x32, 0x13, 0x88]);
    assert_eq!(f.system.diag_session_manager().active_session().session_byte(), 0x02);
    // And it times out like the extended session.
    take_log();
    f.elapse(5001);
    assert_eq!(
        take_log(),
        lines(&[
            "UDS: WARN: Session timeout in session 0x2",
            "UDS: DEBUG: switching from session 0x2 to 0x1 ",
        ])
    );
    assert_eq!(f.answer(&[0x10, 0x02]), [0x50, 0x02, 0x00, 0x32, 0x13, 0x88]);
    assert_eq!(f.answer(&[0x10, 0x01]), [0x50, 0x01, 0x00, 0x32, 0x01, 0xF4]);
    assert_eq!(f.system.diag_session_manager().active_session().session_byte(), 0x01);
}

#[test]
fn read_data_by_identifier() {
    let f = fixture!();
    take_log();
    assert_eq!(
        f.answer(&[0x22, 0xCF, 0x01]),
        [
            0x62, 0xCF, 0x01, 0x01, 0x02, 0x00, 0x02, 0x22, 0x02, 0x16, 0x0F, 0x01, 0x00, 0x00,
            0x6D, 0x2F, 0x00, 0x00, 0x01, 0x06, 0x00, 0x00, 0x8F, 0xE0, 0x00, 0x00, 0x01
        ]
    );
    assert_eq!(
        take_log(),
        exchange_log(
            "22",
            &[
                "UDS: DEBUG: Accepted 0x22, current session: 0x1",
                "UDS: DEBUG: Process diag job 0x22",
                "UDS: DEBUG: Accepted 0x22cf01, current session: 0x1",
                "UDS: DEBUG: Process diag job 0x22CF01",
            ],
            "ff"
        )
    );
    // The potentiometer of a board without the input.
    assert_eq!(f.answer(&[0x22, 0xCF, 0x02]), [0x62, 0xCF, 0x02, 0x00, 0x00, 0x00, 0x02]);
    // An unknown identifier, a request too short, an unknown service.
    assert_eq!(f.answer(&[0x22, 0xFF, 0xFF]), [0x7F, 0x22, 0x31]);
    take_log();
    assert_eq!(f.answer(&[0x22, 0xF1]), [0x7F, 0x22, 0x13]);
    assert_eq!(
        take_log(),
        exchange_log(
            "22",
            &[
                "UDS: DEBUG: Accepted 0x22, current session: 0x1",
                "UDS: DEBUG: IncomingDiagConnection::terminate(): 0xf1 --> 0x2a, service 0x22",
            ],
            "13"
        )
    );
    assert_eq!(f.answer(&[0x21, 0xCF, 0x02]), [0x7F, 0x21, 0x11]);
    // The identification of the demo services.
    let read = |identifier: [u8; 2]| f.answer(&[0x22, identifier[0], identifier[1]])[3..].to_vec();
    assert_eq!(read([0xF1, 0x90]), b"OBSWSTM3200000001");
    assert_eq!(read([0xF1, 0x95]), b"1.0.0-stm32");
    assert_eq!(read([0xF1, 0x8C]), b"OBSW-STM32-001");
    assert_eq!(read([0xF1, 0x93]), b"HW-1.0");
    assert_eq!(read([0xF1, 0x8A]), b"Eclipse-OBSW");
    assert_eq!(read([0xF1, 0x80]), b"BOOT-1.0");
    assert_eq!(f.answer(&[0x22, 0xF1, 0x90])[..3], [0x62, 0xF1, 0x90]);
}

#[test]
fn write_data_by_identifier() {
    let f = fixture!();
    assert_eq!(f.answer(&[0x2E, 0xCF, 0x03, 0x55, 0x4A, 0xF2]), [0x6E, 0xCF, 0x03]);
    let stored: Vec<u8> = f.system.stored_data_2ecf03.0.iter().map(Cell::get).collect();
    assert_eq!(stored, [0x55, 0x4A, 0xF2]);
    // Not exactly three bytes, an unknown identifier, a request too short.
    assert_eq!(f.answer(&[0x2E, 0xCF, 0x03, 0x36, 0x1F]), [0x7F, 0x2E, 0x13]);
    assert_eq!(f.answer(&[0x2E, 0xF1, 0x91, 0x36, 0x1F, 0x12, 0x45]), [0x7F, 0x2E, 0x31]);
    assert_eq!(f.answer(&[0x2E, 0xCF]), [0x7F, 0x2E, 0x13]);
    assert_eq!(stored, [0x55, 0x4A, 0xF2]);
    // The VIN takes one to seventeen bytes; a short write zero-fills the rest.
    let mut vin = std::vec![0x2E, 0xF1, 0x90];
    vin.extend_from_slice(&[
        0xFF, 0x00, 0x12, 0x13, 0x12, 0x52, 0x63, 0x97, 0x56, 0x30, 0xFF, 0xBB, 0x56, 0x36, 0x41,
        0x00, 0x99,
    ]);
    assert_eq!(f.answer(&vin), [0x6E, 0xF1, 0x90]);
    assert_eq!(f.answer(&[0x22, 0xF1, 0x90])[3..], vin[3..]);
    assert_eq!(f.answer(&[0x2E, 0xF1, 0x90, b'A', b'B', b'C']), [0x6E, 0xF1, 0x90]);
    let mut expected = std::vec![0x62, 0xF1, 0x90, b'A', b'B', b'C'];
    expected.extend_from_slice(&[0; 14]);
    assert_eq!(f.answer(&[0x22, 0xF1, 0x90]), expected);
    vin.push(0x00);
    assert_eq!(f.answer(&vin), [0x7F, 0x2E, 0x13]);
    assert_eq!(f.answer(&[0x2E, 0xF1, 0x90]), [0x7F, 0x2E, 0x13]);
}

#[test]
fn ecu_reset_hard_reset_leaves_the_dispatcher_disabled() {
    let f = fixture!();
    assert_eq!(f.answer(&[0x11, 0x02]), [0x7F, 0x11, 0x12]);
    assert_eq!(f.answer(&[0x11, 0x01, 0x00]), [0x7F, 0x11, 0x13]);
    take_log();
    assert_eq!(f.answer(&[0x11, 0x01]), [0x51, 0x01]);
    assert_eq!(
        take_log(),
        exchange_log(
            "11",
            &[
                "UDS: DEBUG: Accepted 0x11, current session: 0x1",
                "UDS: DEBUG: Process diag job 0x11",
                "UDS: DEBUG: Accepted 0x1101, current session: 0x1",
                "UDS: DEBUG: Process diag job 0x1101",
            ],
            "ff"
        )
    );
    // The application's lifecycle connector accepts the reset and does nothing, so the
    // dispatcher stays off: requests are refused by the router's send and get no answer.
    assert!(!f.system.uds_dispatcher().is_enabled());
    assert!(f.request_to(LOGICAL_ADDRESS, &[0x3E, 0x00]).is_empty());
    assert!(f.request_to(LOGICAL_ADDRESS, &[0x11, 0x01]).is_empty());
    assert_eq!(
        take_log(),
        lines(&[
            "TPROUTER: DEBUG: TransportRouterSimple::getTransportMessage : sourceAddress 0xf1, targetId 0x2a",
            "TPROUTER: DEBUG: TransportRouterSimple::getTransportMessage : sourceAddress 0xf1, targetId 0x2a",
        ])
    );
    f.elapse(2000);
    assert!(!f.system.uds_dispatcher().is_enabled());
}

#[test]
fn ecu_reset_with_the_positive_response_suppressed() {
    let f = fixture!();
    assert!(f.request_to(LOGICAL_ADDRESS, &[0x11, 0x81]).is_empty());
    assert!(!f.system.uds_dispatcher().is_enabled());
}

#[test]
fn security_access_seed_and_key() {
    let f = fixture!();
    // A key without a seed, an unknown subfunction, no subfunction.
    assert_eq!(f.answer(&[0x27, 0x02, 0x99, 0x98]), [0x7F, 0x27, 0x24]);
    assert_eq!(f.answer(&[0x27, 0x03]), [0x7F, 0x27, 0x12]);
    assert_eq!(f.answer(&[0x27]), [0x7F, 0x27, 0x13]);
    // The first seed is 0x12345678 through the LCG, made odd; its key is the low 16 bits
    // of seed ^ 0xDEADBEEF.
    assert_eq!(f.answer(&[0x27, 0x01]), [0x67, 0x01, 0x75, 0x43, 0x27, 0x77]);
    assert_eq!(f.answer(&[0x27, 0x02, 0x99]), [0x7F, 0x27, 0x13]);
    assert_eq!(f.answer(&[0x27, 0x02, 0x99, 0x98]), [0x67, 0x02]);
    // Unlocked: a zero seed, and a key has no seed to answer.
    assert_eq!(f.answer(&[0x27, 0x01]), [0x67, 0x01, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(f.answer(&[0x27, 0x02, 0x99, 0x98]), [0x7F, 0x27, 0x24]);
}

#[test]
fn security_access_locks_after_three_wrong_keys() {
    let f = fixture!();
    assert_eq!(f.answer(&[0x27, 0x01]), [0x67, 0x01, 0x75, 0x43, 0x27, 0x77]);
    assert_eq!(f.answer(&[0x27, 0x02, 0x00, 0x00]), [0x7F, 0x27, 0x35]);
    // A wrong key spends the seed.
    assert_eq!(f.answer(&[0x27, 0x02, 0x99, 0x98]), [0x7F, 0x27, 0x24]);
    assert_eq!(f.answer(&[0x27, 0x01]), [0x67, 0x01, 0xCD, 0x30, 0x5E, 0x6B]);
    assert_eq!(f.answer(&[0x27, 0x02, 0x99, 0x98]), [0x7F, 0x27, 0x35]);
    assert_eq!(f.answer(&[0x27, 0x01]), [0x67, 0x01, 0x25, 0xF5, 0x60, 0xCF]);
    assert_eq!(f.answer(&[0x27, 0x02, 0x00, 0x00]), [0x7F, 0x27, 0x36]);
    // Locked until reset: neither a seed nor the right key helps.
    assert_eq!(f.answer(&[0x27, 0x01]), [0x7F, 0x27, 0x36]);
    assert_eq!(f.answer(&[0x27, 0x02, 0xDE, 0x20]), [0x7F, 0x27, 0x36]);
}

#[test]
fn routine_control() {
    let f = fixture!();
    take_log();
    assert_eq!(f.answer(&[0x31, 0x01, 0xFF, 0x00]), [0x71, 0x01, 0xFF, 0x00, 0x01, 0xFF, 0x00]);
    assert_eq!(
        take_log(),
        exchange_log(
            "31",
            &[
                "UDS: DEBUG: Accepted 0x31, current session: 0x1",
                "UDS: DEBUG: Process diag job 0x31",
                "UDS: DEBUG: Accepted 0x3101, current session: 0x1",
                "UDS: DEBUG: Process diag job 0x3101",
                "UDS: DEBUG: Accepted 0x3101ff00, current session: 0x1",
                "UDS: DEBUG: Process diag job 0x3101FF00",
            ],
            "ff"
        )
    );
    assert_eq!(f.answer(&[0x31, 0x02, 0xFF, 0x00]), [0x71, 0x02, 0xFF, 0x00, 0x02, 0xFF, 0x00]);
    assert_eq!(f.answer(&[0x31, 0x03, 0xFF, 0x00]), [0x71, 0x03, 0xFF, 0x00, 0x03, 0xFF, 0x00]);
    // The demo routines need no start before a stop or a result.
    assert_eq!(f.answer(&[0x31, 0x02, 0xFF, 0x01]), [0x71, 0x02, 0xFF, 0x01, 0x02, 0xFF, 0x01]);
    assert_eq!(f.answer(&[0x31, 0x03, 0xFF, 0x02]), [0x71, 0x03, 0xFF, 0x02, 0x03, 0xFF, 0x02]);
    assert_eq!(f.answer(&[0x31, 0x01, 0xFF, 0x01]), [0x71, 0x01, 0xFF, 0x01, 0x01, 0xFF, 0x01]);
    assert_eq!(f.answer(&[0x31, 0x01, 0xFF, 0x02]), [0x71, 0x01, 0xFF, 0x02, 0x01, 0xFF, 0x02]);
    // An unknown routine, an unknown subfunction, a request too short.
    assert_eq!(f.answer(&[0x31, 0x01, 0xFF, 0x03]), [0x7F, 0x31, 0x31]);
    assert_eq!(f.answer(&[0x31, 0x04, 0xFF, 0x00]), [0x7F, 0x31, 0x12]);
    assert_eq!(f.answer(&[0x31, 0x01, 0xFF]), [0x7F, 0x31, 0x13]);
    // The positive response is suppressed on request.
    assert!(f.request_to(LOGICAL_ADDRESS, &[0x31, 0x81, 0xFF, 0x00]).is_empty());
}

#[test]
fn dtc_services() {
    let f = fixture!();
    // No DTCs: a count of zero and empty lists behind the availability mask.
    assert_eq!(f.answer(&[0x19, 0x01, 0xFF]), [0x59, 0x01, 0xFF, 0x01, 0x00, 0x00]);
    assert_eq!(f.answer(&[0x19, 0x02, 0xFF]), [0x59, 0x02, 0xFF]);
    assert_eq!(f.answer(&[0x19, 0x0A]), [0x59, 0x0A, 0xFF]);
    assert_eq!(f.answer(&[0x19, 0x01]), [0x7F, 0x19, 0x13]);
    assert_eq!(f.answer(&[0x19, 0x02]), [0x7F, 0x19, 0x13]);
    assert_eq!(f.answer(&[0x19, 0x04, 0xFF]), [0x7F, 0x19, 0x12]);
    assert_eq!(f.answer(&[0x19]), [0x7F, 0x19, 0x13]);
    // Two faults: failed and confirmed.
    f.system.dtc_manager().report_fault(0x12_3456);
    f.system.dtc_manager().report_fault(0xAB_CDEF);
    assert_eq!(f.answer(&[0x19, 0x01, 0x08]), [0x59, 0x01, 0xFF, 0x01, 0x00, 0x02]);
    assert_eq!(f.answer(&[0x19, 0x01, 0x10]), [0x59, 0x01, 0xFF, 0x01, 0x00, 0x00]);
    assert_eq!(
        f.answer(&[0x19, 0x02, 0x01]),
        [0x59, 0x02, 0xFF, 0x12, 0x34, 0x56, 0x09, 0xAB, 0xCD, 0xEF, 0x09]
    );
    assert_eq!(f.answer(&[0x19, 0x02, 0x10]), [0x59, 0x02, 0xFF]);
    assert_eq!(
        f.answer(&[0x19, 0x0A]),
        [0x59, 0x0A, 0xFF, 0x12, 0x34, 0x56, 0x09, 0xAB, 0xCD, 0xEF, 0x09]
    );
    // ClearDiagnosticInformation: one DTC by its number, a number nobody has, all.
    assert_eq!(f.answer(&[0x14, 0x12, 0x34, 0x56]), [0x54]);
    assert_eq!(f.answer(&[0x19, 0x0A]), [0x59, 0x0A, 0xFF, 0xAB, 0xCD, 0xEF, 0x09]);
    assert_eq!(f.answer(&[0x14, 0x00, 0x00, 0x01]), [0x54]);
    assert_eq!(f.answer(&[0x14, 0xFF, 0xFF, 0xFF]), [0x54]);
    assert_eq!(f.answer(&[0x19, 0x01, 0xFF]), [0x59, 0x01, 0xFF, 0x01, 0x00, 0x00]);
    assert_eq!(f.answer(&[0x14, 0xFF, 0xFF]), [0x7F, 0x14, 0x13]);
    assert_eq!(f.answer(&[0x14, 0xFF, 0xFF, 0xFF, 0xFF]), [0x7F, 0x14, 0x13]);
    // ControlDTCSetting: off, and faults are not recorded; on again.
    assert_eq!(f.answer(&[0x85, 0x02]), [0xC5, 0x02]);
    f.system.dtc_manager().report_fault(0x12_3456);
    assert_eq!(f.answer(&[0x19, 0x0A]), [0x59, 0x0A, 0xFF]);
    assert_eq!(f.answer(&[0x85, 0x01]), [0xC5, 0x01]);
    f.system.dtc_manager().report_fault(0x12_3456);
    assert_eq!(f.answer(&[0x19, 0x0A]), [0x59, 0x0A, 0xFF, 0x12, 0x34, 0x56, 0x09]);
    assert_eq!(f.answer(&[0x85, 0x03]), [0x7F, 0x85, 0x12]);
    assert_eq!(f.answer(&[0x85]), [0x7F, 0x85, 0x13]);
    assert_eq!(f.answer(&[0x85, 0x01, 0x00]), [0x7F, 0x85, 0x13]);
}

#[test]
fn communication_control_wants_the_extended_session() {
    let f = fixture!();
    take_log();
    assert_eq!(f.answer(&[0x28, 0x00, 0x01]), [0x7F, 0x28, 0x7F]);
    assert_eq!(
        take_log(),
        exchange_log(
            "28",
            &[
                "UDS: DEBUG: Accepted 0x28, current session: 0x1",
                "UDS: DEBUG: IncomingDiagConnection::terminate(): 0xf1 --> 0x2a, service 0x28",
            ],
            "7f"
        )
    );
    assert_eq!(f.answer(&[0x10, 0x03]), [0x50, 0x03, 0x00, 0x32, 0x01, 0xF4]);
    take_log();
    assert_eq!(f.answer(&[0x28, 0x00, 0x01]), [0x68, 0x00]);
    assert_eq!(
        take_log(),
        exchange_log(
            "28",
            &[
                "UDS: DEBUG: Accepted 0x28, current session: 0x3",
                "UDS: DEBUG: Process diag job 0x28"
            ],
            "ff"
        )
    );
    assert_eq!(f.answer(&[0x28, 0x03, 0x01]), [0x68, 0x03]);
    assert_eq!(f.answer(&[0x10, 0x01]), [0x50, 0x01, 0x00, 0x32, 0x01, 0xF4]);
    assert_eq!(f.answer(&[0x28, 0x00, 0x01]), [0x7F, 0x28, 0x7F]);
}

#[test]
fn functional_requests() {
    let f = fixture!();
    take_log();
    // Answered from this ECU's address; the request is copied into a message of its own.
    assert_eq!(
        f.request_to(FUNCTIONAL, &[0x3E, 0x00]),
        [(LOGICAL_ADDRESS, TESTER, std::vec![0x7E, 0x00])]
    );
    assert_eq!(
        take_log(),
        lines(&[
            "TPROUTER: DEBUG: TransportRouterSimple::getTransportMessage : sourceAddress 0xf1, targetId 0xdf",
            "TPROUTER: DEBUG: TransportRouterSimple::getTransportMessage : sourceAddress 0xf1, targetId 0x2a",
            "UDS: DEBUG: Opening incoming connection 0xf1 --> 0xdf, service 0x3e",
            "UDS: DEBUG: Accepted 0x3e, current session: 0x1",
            "UDS: DEBUG: Process diag job 0x3E",
            "UDS: DEBUG: Sent response 0xff, tp 0",
            "UDS: DEBUG: IncomingDiagConnection::terminate(): 0xf1 --> 0xdf, service 0x3e",
        ])
    );
    // A suppressed TesterPresent, and the negative responses a functional request never
    // gets: an unknown service, an unknown subfunction, an unknown identifier.
    assert!(f.request_to(FUNCTIONAL, &[0x3E, 0x80]).is_empty());
    assert!(f.request_to(FUNCTIONAL, &[0x21, 0x00]).is_empty());
    assert!(f.request_to(FUNCTIONAL, &[0x3E, 0x05]).is_empty());
    assert!(f.request_to(FUNCTIONAL, &[0x22, 0xFF, 0xFF]).is_empty());
    // Another negative response is sent.
    assert_eq!(
        f.request_to(FUNCTIONAL, &[0x22, 0xF1]),
        [(LOGICAL_ADDRESS, TESTER, std::vec![0x7F, 0x22, 0x13])]
    );
    // Every message went back to the router: five more requests find a buffer each.
    for _ in 0..5 {
        assert_eq!(f.answer(&[0x3E, 0x00]), [0x7E, 0x00]);
    }
}

#[test]
fn shutdown_removes_the_jobs_and_stops_the_dispatcher() {
    let f = fixture!();
    assert_eq!(f.answer(&[0x10, 0x03]), [0x50, 0x03, 0x00, 0x32, 0x01, 0xF4]);
    take_log();
    f.system.shutdown();
    // A job is logged as removed when it is the first child of the one it is taken from:
    // the services, each removed while first below the root. Their children are no longer
    // below the root by the time their turn comes.
    let mut expected: Vec<String> =
        ["22", "2E", "31", "3E", "10", "28", "11", "14", "19", "27", "85"]
            .iter()
            .map(|id| std::format!("UDS: DEBUG: Remove diag job successfully 0x{id}"))
            .collect();
    expected.extend(lines(&[
        "UDS: DEBUG: DiagDispatcher::shutdown()",
        "UDS: DEBUG: DiagDispatcher incoming connection shutdown complete",
        "UDS: DEBUG: DiagDispatcher::connectionManagerShutdownComplete()",
    ]));
    assert_eq!(take_log(), expected);
    assert!(!f.system.uds_dispatcher().is_enabled());
    // The session timeout and the cyclic runnable are stopped, and the layer is gone
    // from the router: a request finds nobody.
    f.elapse(6000);
    assert!(take_log().is_empty());
    assert_eq!(f.system.diag_session_manager().active_session().session_byte(), 0x03);
    assert!(f.request_to(LOGICAL_ADDRESS, &[0x3E, 0x00]).is_empty());
}
