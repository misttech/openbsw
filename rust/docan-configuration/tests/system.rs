// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The DoCAN system end to end on the host: a fake CAN bus below, a fake transport router
//! above, and every frame the system writes compared byte for byte.
//!
//! The expected frames follow from the C++ sources: the padded classic codecs (`0xCC`
//! filler, one address extension byte in front with extended addressing), the tables of
//! `DoCanSystem.cpp`, the constants of `DoCanConfig.h`, and the flow control the receiver
//! sends (block size 15, a separation time of 200 us encoded as `0xF2`).
//!
//! With the OBD addressing (the default feature, as on the NUCLEO boards) the ECU's logical
//! address is 0x0600. Only normal addressing has a table entry that names it; the other
//! three schemes carry one-byte addresses, so they take functional requests only and their
//! responses fail or stall, exactly as in the C++ image. The tests of each mode state what
//! the C++ does in that mode; the scenarios of `test/pyTest/docan/test_docan_*.py`, which
//! upstream runs with the address 0x2A, are in the tests without the feature
//! (`cargo test -p openbsw-docan-configuration --no-default-features`).

#[path = "../../docan/tests/support/mod.rs"]
mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, Once};

use openbsw_async::mock::MockAsync;
use openbsw_async::{ContextType, NoLock};
use openbsw_docan_configuration::{DoCanSystem, TransportSystem, config};
use openbsw_lifecycle::{LifecycleComponent, LifecycleComponentCallback};
use openbsw_transport::{LayerErrorCode, ProcessingResult, TransportLayer};
use support::{FakeCanTransceiver, Processed, Received, Sent, Upstream, message_with};

/// `busid::CAN_0` of the referenceApp.
const BUS_ID: u8 = 2;
const CONTEXT: ContextType = 1;
const ECU: u16 = config::LOGICAL_ADDRESS;
const FUNCTIONAL: u16 = config::FUNCTIONAL_ALL_ISO14229;

const NA_TESTER: u16 = config::NORMAL_ADDRESSING_TESTER_ID;
const NA_REQUEST: u32 = 0x7E0;
const NA_RESPONSE: u32 = 0x7E8;
const EA_TESTER: u16 = config::EXTENDED_ADDRESSING_TESTER_ID;
const EA_REQUEST: u32 = 0x600;
const EA_RESPONSE: u32 = 0x601;
const REA_TESTER: u16 = config::RANGE_EXTENDED_ADDRESSING_TESTER_ID;
/// The tester's slot in the range: 0x680 + 0xF2.
const REA_REQUEST: u32 = 0x772;
const NF_TESTER: u16 = config::NORMAL_FIXED_ADDRESSING_TESTER_ID;
/// Tester 0xF3 to the functional group 0x33.
const NF_FUNCTIONAL_REQUEST: u32 = 0x98DB_33F3;

/// The response to ReadDataByIdentifier 0xCF01 the upstream integration tests expect
/// (`EXPECTED_CF01_PAYLOAD`): 27 bytes, so it is segmented.
const CF01: [u8; 27] = [
    0x62, 0xCF, 0x01, 0x01, 0x02, 0x00, 0x02, 0x22, 0x02, 0x16, 0x0F, 0x01, 0x00, 0x00, 0x6D, 0x2F,
    0x00, 0x00, 0x01, 0x06, 0x00, 0x00, 0x8F, 0xE0, 0x00, 0x00, 0x01,
];

/// The system is one `static`, so the tests run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());
static START: Once = Once::new();
static MOCK_ASYNC: MockAsync<2> = MockAsync::new([b"main" as &[u8], b"can"]);
static CAN: FakeCanTransceiver = FakeCanTransceiver::new(BUS_ID);
static UPSTREAM: Upstream = Upstream::new();
static PROCESSED: Processed = Processed::new();
static SYSTEM_US_CALLS: AtomicUsize = AtomicUsize::new(0);

/// The system's clock is the mock's.
fn system_us() -> u32 {
    SYSTEM_US_CALLS.fetch_add(1, Ordering::Relaxed);
    MOCK_ASYNC.now() as u32
}

/// What the system did to the transport system, with what was true at that moment.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    Added { bus_id: u8, transitions_done: usize, listening: bool },
    Removed { bus_id: u8 },
}

struct FakeTransportSystem {
    layer: Mutex<Option<&'static dyn TransportLayer>>,
    events: Mutex<Vec<Event>>,
}

impl FakeTransportSystem {
    fn layer(&self) -> &'static dyn TransportLayer {
        self.layer.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).expect("run")
    }

    fn take_events(&self) -> Vec<Event> {
        core::mem::take(&mut *self.events.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
    }
}

impl TransportSystem for FakeTransportSystem {
    /// As the router does: the layer hands its messages to the upstream from now on.
    fn add_transport_layer(&self, layer: &'static dyn TransportLayer) {
        layer.providing_listener_helper().set_listener(Some(&UPSTREAM));
        layer.providing_listener_helper().set_provider(Some(&UPSTREAM));
        *self.layer.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(layer);
        self.events.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(Event::Added {
            bus_id: layer.bus_id(),
            transitions_done: DONE.0.load(Ordering::Relaxed),
            listening: CAN.accepts(NA_REQUEST),
        });
    }

    fn remove_transport_layer(&self, layer: &'static dyn TransportLayer) {
        layer.providing_listener_helper().set_listener(None);
        layer.providing_listener_helper().set_provider(None);
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(Event::Removed { bus_id: layer.bus_id() });
    }
}

static TRANSPORT_SYSTEM: FakeTransportSystem =
    FakeTransportSystem { layer: Mutex::new(None), events: Mutex::new(Vec::new()) };

/// Counts the transitions the system reports as done.
struct Done(AtomicUsize);

impl LifecycleComponentCallback for Done {
    fn transition_done(&self, _component: &dyn LifecycleComponent) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

static DONE: Done = Done(AtomicUsize::new(0));

/// The system under test: one `static`, as an application instantiates it.
static SYSTEM: DoCanSystem<NoLock> =
    DoCanSystem::new(&SYSTEM, &TRANSPORT_SYSTEM, &CAN, CONTEXT, BUS_ID, &system_us);

/// What `init` and `run` did, for `lifecycle_brings_the_stack_up_in_the_order_of_the_cpp`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Startup {
    done_after_init: usize,
    listening_after_init: bool,
    events_after_init: Vec<Event>,
    clock_reads_after_init: usize,
    events_after_run: Vec<Event>,
    done_after_run: usize,
}

static STARTUP: Mutex<Option<Startup>> = Mutex::new(None);

/// Bring the system up once, then start every test from a quiet bus.
fn setup() -> MutexGuard<'static, ()> {
    let guard = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    START.call_once(|| {
        openbsw_async::set_binding(&MOCK_ASYNC);
        CAN.reset();
        SYSTEM.init_callback(&DONE);
        let mut startup = Startup::default();
        SYSTEM.init();
        startup.done_after_init = DONE.0.load(Ordering::Relaxed);
        startup.listening_after_init = CAN.accepts(NA_REQUEST);
        startup.events_after_init = TRANSPORT_SYSTEM.take_events();
        startup.clock_reads_after_init = SYSTEM_US_CALLS.load(Ordering::Relaxed);
        SYSTEM.run();
        startup.events_after_run = TRANSPORT_SYSTEM.take_events();
        startup.done_after_run = DONE.0.load(Ordering::Relaxed);
        *STARTUP.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(startup);
    });
    settle();
    assert!(CAN.take_written().is_empty(), "a previous test left frames behind");
    // The upstream serves what the router of the application serves: the ECU and the
    // functional address.
    UPSTREAM.reset(&[ECU, FUNCTIONAL]);
    PROCESSED.take();
    guard
}

/// Run what is due on the system's context and confirm written frames until all is quiet.
fn settle() {
    loop {
        MOCK_ASYNC.run_all_due(CONTEXT);
        if !CAN.has_pending() {
            return;
        }
        CAN.flush();
    }
}

/// Let `us` microseconds pass in steps of 100, running what gets due.
fn elapse(us: u64) {
    for _ in 0..us / 100 {
        MOCK_ASYNC.elapse(100);
        settle();
    }
}

/// A frame from a tester arrives.
fn receive(id: u32, payload: &[u8]) {
    CAN.receive(id, payload);
    settle();
}

/// The application sends `payload` from `source` to `target` through the registered layer.
fn send(source: u16, target: u16, payload: &[u8]) -> LayerErrorCode {
    let result =
        TRANSPORT_SYSTEM.layer().send(message_with(source, target, payload), Some(&PROCESSED));
    settle();
    result
}

fn received(source: u16, target: u16, payload: &[u8]) -> Received {
    Received { bus_id: BUS_ID, source, target, payload: payload.to_vec() }
}

fn frame(id: u32, payload: [u8; 8]) -> Sent {
    (id, payload.to_vec())
}

/// Answer every request with `payload`, sent from the ECU to the request's source from
/// within the listener's callback, as the UDS dispatcher of the application does.
fn respond_with(payload: &'static [u8]) {
    UPSTREAM.respond_with(move |request| {
        assert_eq!(
            TRANSPORT_SYSTEM
                .layer()
                .send(message_with(ECU, request.source, payload), Some(&PROCESSED)),
            LayerErrorCode::Ok
        );
    });
}

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

#[test]
fn lifecycle_brings_the_stack_up_in_the_order_of_the_cpp() {
    let _guard = setup();
    let startup = STARTUP.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone().unwrap();
    // `init` configures the filters and reports; nothing listens or is registered yet, and
    // the clock was not read.
    assert_eq!(startup.done_after_init, 1);
    assert!(!startup.listening_after_init);
    assert_eq!(startup.events_after_init, []);
    assert_eq!(startup.clock_reads_after_init, 0);
    // `run` registers the one multi-addressing layer first, before the inner layers start
    // listening on the bus, and reports last.
    assert_eq!(
        startup.events_after_run,
        [Event::Added { bus_id: BUS_ID, transitions_done: 1, listening: false }]
    );
    assert_eq!(startup.done_after_run, 2);
    // Every scheme listens to its own identifiers now.
    for id in [NA_REQUEST, EA_REQUEST, EA_RESPONSE, 0x680, REA_REQUEST, 0x77F] {
        assert!(CAN.accepts(id), "{id:#x}");
    }
    for id in [NA_RESPONSE, 0x5FF, 0x602, 0x67F, 0x780, 0x7E1] {
        assert!(!CAN.accepts(id), "{id:#x}");
    }
    assert_eq!(CAN.accepts(0x7DF), cfg!(not(feature = "obd-uds-addressing")));
}

#[test]
fn cyclic_task_runs_every_ten_milliseconds() {
    let _guard = setup();
    let calls = || SYSTEM_US_CALLS.load(Ordering::Relaxed);
    // Let what earlier tests left scheduled run, then wait for a cyclic task: it reads the
    // clock once, and nothing else does on an idle bus.
    elapse(10_000);
    let idle = calls();
    while calls() == idle {
        elapse(100);
    }
    let before = calls();
    // The next one is 10 ms later, and so on.
    elapse(9_900);
    assert_eq!(calls() - before, 0);
    elapse(100);
    assert_eq!(calls() - before, 1);
    elapse(50_000);
    assert_eq!(calls() - before, 6);
}

#[test]
fn cyclic_task_times_a_stalled_request_out_on_the_systems_clock() {
    let _guard = setup();
    // A first frame whose consecutive frame never comes.
    receive(NA_REQUEST, &[0x10, 0x0A, 0x2E, 0xF1, 0x90, 0x01, 0x02, 0x03]);
    assert_eq!(
        CAN.take_written(),
        [frame(NA_RESPONSE, [0x30, 0x0F, 0xF2, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC])]
    );
    elapse(990_000);
    assert_eq!(UPSTREAM.released(), 0);
    // The rx timeout is 1000 ms.
    elapse(20_000);
    assert_eq!(UPSTREAM.released(), 1);
    assert_eq!(UPSTREAM.take_received(), []);
    // The consecutive frame is late now.
    receive(NA_REQUEST, &[0x21, 0x04, 0x05, 0x06, 0x07, 0x00, 0x00, 0x00]);
    assert_eq!(UPSTREAM.take_received(), []);
}

#[test]
fn shutdown_removes_the_layer_and_stops_the_cyclic_task() {
    let _guard = setup();
    let done = DONE.0.load(Ordering::Relaxed);
    SYSTEM.shutdown();
    assert_eq!(TRANSPORT_SYSTEM.take_events(), [Event::Removed { bus_id: BUS_ID }]);
    assert_eq!(DONE.0.load(Ordering::Relaxed), done + 1);
    let before = SYSTEM_US_CALLS.load(Ordering::Relaxed);
    elapse(50_000);
    assert_eq!(SYSTEM_US_CALLS.load(Ordering::Relaxed), before);
    // The C++ shutdown leaves the inner layers listening, with the provider and listener
    // they were given: a request still reaches the upstream.
    receive(NA_REQUEST, &[0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(UPSTREAM.take_received(), [received(NA_TESTER, ECU, &[0x3E, 0x00])]);
    // Up again for the other tests.
    SYSTEM.run();
    assert_eq!(
        TRANSPORT_SYSTEM.take_events(),
        [Event::Added { bus_id: BUS_ID, transitions_done: done + 1, listening: true }]
    );
    assert_eq!(DONE.0.load(Ordering::Relaxed), done + 2);
}

// ---------------------------------------------------------------------------
// Normal addressing: the same in both modes, 0x7E0 in and 0x7E8 out.
// ---------------------------------------------------------------------------

#[test]
fn na_single_frame_request_reaches_the_listener() {
    let _guard = setup();
    receive(NA_REQUEST, &[0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(UPSTREAM.take_allocations(), [(BUS_ID, NA_TESTER, ECU, 2)]);
    assert_eq!(UPSTREAM.take_received(), [received(NA_TESTER, ECU, &[0x3E, 0x00])]);
    assert_eq!(UPSTREAM.released(), 1);
    assert_eq!(CAN.take_written(), []);
}

#[test]
fn na_single_frame_response_goes_out_on_7e8() {
    let _guard = setup();
    assert_eq!(send(ECU, NA_TESTER, &[0x7E, 0x00]), LayerErrorCode::Ok);
    assert_eq!(
        CAN.take_written(),
        [frame(NA_RESPONSE, [0x02, 0x7E, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC])]
    );
    assert_eq!(PROCESSED.take(), [ProcessingResult::NoError]);
}

/// The scenario of `test_tester_present_representative` and
/// `test_default_session_representative`: a single frame in, a single frame out.
#[test]
fn na_single_frame_request_and_response() {
    let _guard = setup();
    respond_with(&[0x50, 0x01, 0x00, 0x32, 0x01, 0xF4]);
    receive(NA_REQUEST, &[0x02, 0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(UPSTREAM.take_received(), [received(NA_TESTER, ECU, &[0x10, 0x01])]);
    assert_eq!(
        CAN.take_written(),
        [frame(NA_RESPONSE, [0x06, 0x50, 0x01, 0x00, 0x32, 0x01, 0xF4, 0xCC])]
    );
    assert_eq!(PROCESSED.take(), [ProcessingResult::NoError]);
}

/// The scenario of `test_rdbi_cf01_representative`: the 27 byte response is a first frame,
/// then, after the tester's flow control, three consecutive frames.
#[test]
fn na_segmented_response() {
    let _guard = setup();
    respond_with(&CF01);
    receive(NA_REQUEST, &[0x03, 0x22, 0xCF, 0x01, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(UPSTREAM.take_received(), [received(NA_TESTER, ECU, &[0x22, 0xCF, 0x01])]);
    assert_eq!(
        CAN.take_written(),
        [frame(NA_RESPONSE, [0x10, 0x1B, 0x62, 0xCF, 0x01, 0x01, 0x02, 0x00])]
    );
    assert_eq!(PROCESSED.take(), []);
    // Clear to send, no block size, no separation time: the rest follows at once.
    receive(NA_REQUEST, &[0x30, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(
        CAN.take_written(),
        [
            frame(NA_RESPONSE, [0x21, 0x02, 0x22, 0x02, 0x16, 0x0F, 0x01, 0x00]),
            frame(NA_RESPONSE, [0x22, 0x00, 0x6D, 0x2F, 0x00, 0x00, 0x01, 0x06]),
            frame(NA_RESPONSE, [0x23, 0x00, 0x00, 0x8F, 0xE0, 0x00, 0x00, 0x01]),
        ]
    );
    assert_eq!(PROCESSED.take(), [ProcessingResult::NoError]);
}

/// The tester's block size and separation time are honoured: two consecutive frames per
/// flow control, a millisecond apart, sent by the 200 us tick and not by the 10 ms cyclic
/// task.
#[test]
fn na_segmented_response_with_block_size_and_separation_time() {
    let _guard = setup();
    assert_eq!(send(ECU, NA_TESTER, &CF01), LayerErrorCode::Ok);
    assert_eq!(
        CAN.take_written(),
        [frame(NA_RESPONSE, [0x10, 0x1B, 0x62, 0xCF, 0x01, 0x01, 0x02, 0x00])]
    );
    let cf1 = frame(NA_RESPONSE, [0x21, 0x02, 0x22, 0x02, 0x16, 0x0F, 0x01, 0x00]);
    let cf2 = frame(NA_RESPONSE, [0x22, 0x00, 0x6D, 0x2F, 0x00, 0x00, 0x01, 0x06]);
    let cf3 = frame(NA_RESPONSE, [0x23, 0x00, 0x00, 0x8F, 0xE0, 0x00, 0x00, 0x01]);

    // Block size 2, separation time 1 ms: the first consecutive frame follows at once.
    receive(NA_REQUEST, &[0x30, 0x02, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(CAN.take_written(), [cf1]);
    // The second one a millisecond later, on a tick.
    elapse(900);
    assert_eq!(CAN.take_written(), []);
    elapse(300);
    assert_eq!(CAN.take_written(), [cf2]);
    // The block is complete: nothing more without another flow control.
    elapse(30_000);
    assert_eq!(CAN.take_written(), []);
    assert_eq!(PROCESSED.take(), []);
    receive(NA_REQUEST, &[0x30, 0x02, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(CAN.take_written(), [cf3]);
    assert_eq!(PROCESSED.take(), [ProcessingResult::NoError]);
}

#[test]
fn na_segmented_request_gets_the_ecus_flow_control_on_7e8() {
    let _guard = setup();
    receive(NA_REQUEST, &[0x10, 0x0A, 0x2E, 0xF1, 0x90, 0x01, 0x02, 0x03]);
    assert_eq!(UPSTREAM.take_allocations(), [(BUS_ID, NA_TESTER, ECU, 10)]);
    // Block size 15, separation time 200 us.
    assert_eq!(
        CAN.take_written(),
        [frame(NA_RESPONSE, [0x30, 0x0F, 0xF2, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC])]
    );
    assert_eq!(UPSTREAM.take_received(), []);
    receive(NA_REQUEST, &[0x21, 0x04, 0x05, 0x06, 0x07, 0x00, 0x00, 0x00]);
    assert_eq!(
        UPSTREAM.take_received(),
        [received(NA_TESTER, ECU, &[0x2E, 0xF1, 0x90, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07])]
    );
    assert_eq!(CAN.take_written(), []);
}

/// A request longer than a block: the ECU sends a second flow control after 15 consecutive
/// frames.
#[test]
fn na_segmented_request_longer_than_a_block() {
    let _guard = setup();
    // 6 bytes in the first frame and 16 consecutive frames of 7.
    let request: Vec<u8> = (0..118u8).collect();
    let flow_control = frame(NA_RESPONSE, [0x30, 0x0F, 0xF2, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC]);
    let mut first = vec![0x10, 118];
    first.extend_from_slice(&request[..6]);
    receive(NA_REQUEST, &first);
    assert_eq!(CAN.take_written(), std::slice::from_ref(&flow_control));
    for (index, data) in request[6..].chunks(7).enumerate() {
        let sequence_number = (index + 1) as u8;
        let mut consecutive = vec![0x20 | (sequence_number & 0x0F)];
        consecutive.extend_from_slice(data);
        receive(NA_REQUEST, &consecutive);
        if sequence_number == 15 {
            assert_eq!(CAN.take_written(), std::slice::from_ref(&flow_control));
        } else {
            assert_eq!(CAN.take_written(), [], "after consecutive frame {sequence_number}");
        }
    }
    assert_eq!(UPSTREAM.take_received(), [received(NA_TESTER, ECU, &request)]);
}

/// `test_invalid_pair_7e1_to_7e8_timeout`: a request on 0x7E1 is nobody's.
#[test]
fn na_request_on_another_id_is_not_received() {
    let _guard = setup();
    receive(0x7E1, &[0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(UPSTREAM.take_allocations(), []);
    assert_eq!(CAN.take_written(), []);
}

#[test]
fn response_to_an_unknown_tester_fails_to_send() {
    let _guard = setup();
    for tester in [0x00F0, 0x00F5, 0x07E8, FUNCTIONAL] {
        assert_eq!(send(ECU, tester, &[0x7E, 0x00]), LayerErrorCode::SendFail, "{tester:#x}");
    }
    assert_eq!(CAN.take_written(), []);
    assert_eq!(PROCESSED.take(), []);
}

#[test]
fn response_from_an_address_the_scheme_does_not_know_fails_to_send() {
    let _guard = setup();
    assert_eq!(send(0x0123, NA_TESTER, &[0x7E, 0x00]), LayerErrorCode::SendFail);
    assert_eq!(CAN.take_written(), []);
}

// ---------------------------------------------------------------------------
// Functional requests the C++ supports in both modes.
// ---------------------------------------------------------------------------

/// Extended addressing: the request id with the functional address as the target byte.
#[test]
fn ea_functional_single_frame_request() {
    let _guard = setup();
    receive(EA_REQUEST, &[0xDF, 0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(UPSTREAM.take_allocations(), [(BUS_ID, EA_TESTER, FUNCTIONAL, 2)]);
    assert_eq!(UPSTREAM.take_received(), [received(EA_TESTER, FUNCTIONAL, &[0x3E, 0x00])]);
    assert_eq!(CAN.take_written(), []);
}

#[test]
fn ea_functional_multi_frame_request_is_rejected() {
    let _guard = setup();
    receive(EA_REQUEST, &[0xDF, 0x10, 0x14, 0x3E, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(UPSTREAM.take_allocations(), []);
    assert_eq!(CAN.take_written(), []);
}

#[test]
fn rea_functional_single_frame_request() {
    let _guard = setup();
    receive(REA_REQUEST, &[0xDF, 0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(UPSTREAM.take_allocations(), [(BUS_ID, REA_TESTER, FUNCTIONAL, 2)]);
    assert_eq!(UPSTREAM.take_received(), [received(REA_TESTER, FUNCTIONAL, &[0x3E, 0x00])]);
    assert_eq!(CAN.take_written(), []);
}

#[test]
fn rea_functional_multi_frame_request_is_rejected() {
    let _guard = setup();
    receive(REA_REQUEST, &[0xDF, 0x10, 0x14, 0x3E, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(UPSTREAM.take_allocations(), []);
    assert_eq!(CAN.take_written(), []);
}

/// Normal fixed addressing: the group address 0x33 on the wire is 0xDF upstream, both when
/// the buffer is asked for and in the message handed up.
#[test]
fn nf_functional_single_frame_request_is_remapped() {
    let _guard = setup();
    receive(NF_FUNCTIONAL_REQUEST, &[0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(UPSTREAM.take_allocations(), [(BUS_ID, NF_TESTER, FUNCTIONAL, 2)]);
    assert_eq!(UPSTREAM.take_received(), [received(NF_TESTER, FUNCTIONAL, &[0x3E, 0x00])]);
    assert_eq!(UPSTREAM.released(), 1);
    assert_eq!(CAN.take_written(), []);
}

/// `test_functional_multiframe_is_discarded` (normal fixed): no flow control, no response.
#[test]
fn nf_functional_multi_frame_request_is_rejected() {
    let _guard = setup();
    receive(NF_FUNCTIONAL_REQUEST, &[0x10, 0x14, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(UPSTREAM.take_allocations(), []);
    assert_eq!(CAN.take_written(), []);
}

#[test]
fn nf_requests_the_filter_drops() {
    let _guard = setup();
    let tester_present = [0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    // A tester that is not allowed, physical and functional.
    receive(0x98DA_2AF7, &tester_present);
    receive(0x98DB_33F7, &tester_present);
    // The functional address as a physical target, and a functional request to a target
    // that is not a functional address.
    receive(0x98DA_33F3, &tester_present);
    receive(0x98DB_2AF3, &tester_present);
    // `TestJ1939LeakProof`: every other PGN.
    for id in [
        0x98EF_2AF3,
        0x98EA_2AF3,
        0x98EC_2AF3,
        0x98EB_2AF3,
        0x98FE_F32A,
        0x8CF0_0400,
        0x98D9_2AF3,
        0x98DC_2AF3,
    ] {
        receive(id, &tester_present);
    }
    assert_eq!(UPSTREAM.take_allocations(), []);
    assert_eq!(CAN.take_written(), []);
}

/// A frame of one scheme is not another scheme's (`test_*_request_not_answered_by_*`).
#[test]
fn schemes_do_not_take_each_others_frames() {
    let _guard = setup();
    // An extended addressing frame layout on the normal addressing id is a single frame
    // with a size its payload does not have; a 29-bit id with the 11 bits of 0x7E0 is not
    // 0x7E0.
    receive(NA_REQUEST, &[0xDF, 0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
    receive(0x8000_07E0, &[0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    receive(0x8000_0600, &[0xDF, 0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(UPSTREAM.take_allocations(), []);
    assert_eq!(CAN.take_written(), []);
}

// ---------------------------------------------------------------------------
// With the OBD addressing: what the C++ image of the NUCLEO boards does.
// ---------------------------------------------------------------------------

#[cfg(feature = "obd-uds-addressing")]
mod obd {
    use super::*;

    /// The legislative functional id is not in the table of this mode.
    #[test]
    fn na_functional_id_is_not_received() {
        let _guard = setup();
        receive(0x7DF, &[0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(UPSTREAM.take_allocations(), []);
    }

    /// The response to a functional request over extended addressing goes out on 0x601
    /// with the tester as the target byte.
    #[test]
    fn ea_single_frame_response_goes_out_on_601() {
        let _guard = setup();
        respond_with(&[0x7E, 0x00]);
        receive(EA_REQUEST, &[0xDF, 0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(
            CAN.take_written(),
            [frame(EA_RESPONSE, [0xF4, 0x02, 0x7E, 0x00, 0xCC, 0xCC, 0xCC, 0xCC])]
        );
        assert_eq!(PROCESSED.take(), [ProcessingResult::NoError]);
    }

    /// The address extension byte cannot name the ECU's address 0x0600: no target byte makes
    /// a physical request.
    #[test]
    fn ea_physical_request_cannot_name_the_ecu() {
        let _guard = setup();
        for target in [0x00, 0x06, 0x2A, 0x60] {
            receive(EA_REQUEST, &[target, 0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
        }
        assert_eq!(UPSTREAM.take_allocations(), []);
        // The only other target byte in the table is the tester itself, which the router
        // does not serve.
        receive(EA_REQUEST, &[0xF4, 0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(UPSTREAM.take_allocations(), [(BUS_ID, EA_TESTER, EA_TESTER, 2)]);
        assert_eq!(UPSTREAM.take_received(), []);
        assert_eq!(CAN.take_written(), []);
    }

    /// A segmented response starts, but the tester's flow control cannot be addressed to
    /// 0x0600 either (the C++ expects the target byte 0x00, which is in no table entry), so
    /// the response ends with the flow control timeout.
    #[test]
    fn ea_segmented_response_stalls_after_the_first_frame() {
        let _guard = setup();
        assert_eq!(send(ECU, EA_TESTER, &CF01), LayerErrorCode::Ok);
        assert_eq!(
            CAN.take_written(),
            [frame(EA_RESPONSE, [0xF4, 0x10, 0x1B, 0x62, 0xCF, 0x01, 0x01, 0x02])]
        );
        for target in [0x00, 0xDF, 0xF4] {
            receive(EA_REQUEST, &[target, 0x30, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        }
        assert_eq!(CAN.take_written(), []);
        assert_eq!(PROCESSED.take(), []);
        // The flow control timeout is 1000 ms.
        elapse(1_020_000);
        assert_eq!(CAN.take_written(), []);
        assert_eq!(PROCESSED.take(), [ProcessingResult::ErrorTimeout]);
    }

    /// Range extended addressing hands every target byte up as it is; the router serves
    /// none of them but the functional address.
    #[test]
    fn rea_physical_request_cannot_name_the_ecu() {
        let _guard = setup();
        receive(REA_REQUEST, &[0x2A, 0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(UPSTREAM.take_allocations(), [(BUS_ID, REA_TESTER, 0x2A, 2)]);
        assert_eq!(UPSTREAM.take_received(), []);
        assert_eq!(CAN.take_written(), []);
    }

    /// 0x0600 is outside the range's transport addresses: the response cannot be sent.
    #[test]
    fn rea_response_fails_to_send() {
        let _guard = setup();
        assert_eq!(send(ECU, REA_TESTER, &[0x7E, 0x00]), LayerErrorCode::SendFail);
        assert_eq!(CAN.take_written(), []);
        assert_eq!(PROCESSED.take(), []);
    }

    /// Normal fixed addressing hands the target byte up as it is, too.
    #[test]
    fn nf_physical_request_cannot_name_the_ecu() {
        let _guard = setup();
        receive(0x98DA_2AF3, &[0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(UPSTREAM.take_allocations(), [(BUS_ID, NF_TESTER, 0x2A, 2)]);
        assert_eq!(UPSTREAM.take_received(), []);
        assert_eq!(CAN.take_written(), []);
    }

    /// 0x0600 does not fit the source byte of a 29-bit id: the response cannot be sent.
    #[test]
    fn nf_response_fails_to_send() {
        let _guard = setup();
        assert_eq!(send(ECU, NF_TESTER, &[0x7E, 0x00]), LayerErrorCode::SendFail);
        assert_eq!(CAN.take_written(), []);
        assert_eq!(PROCESSED.take(), []);
    }
}

// ---------------------------------------------------------------------------
// Without the OBD addressing (ECU 0x2A): every scheme end to end, with the scenarios of
// test/pyTest/docan.
// ---------------------------------------------------------------------------

#[cfg(not(feature = "obd-uds-addressing"))]
mod example {
    use super::*;

    const REA_RESPONSE: u32 = 0x6AA;
    const NF_REQUEST: u32 = 0x98DA_2AF3;
    const NF_RESPONSE: u32 = 0x98DA_F32A;

    // -- Normal addressing: the functional id 0x7DF ---------------------------------------

    /// `test_functional_replies_physical`: a functional single frame is answered on the
    /// physical response id.
    #[test]
    fn na_functional_single_frame_request_is_answered_physically() {
        let _guard = setup();
        respond_with(&[0x7E, 0x00]);
        receive(0x7DF, &[0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(UPSTREAM.take_received(), [received(NA_TESTER, FUNCTIONAL, &[0x3E, 0x00])]);
        assert_eq!(
            CAN.take_written(),
            [frame(NA_RESPONSE, [0x02, 0x7E, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC])]
        );
    }

    /// `test_functional_multiframe_is_discarded` (normal): no flow control, no response.
    #[test]
    fn na_functional_multi_frame_request_is_rejected() {
        let _guard = setup();
        receive(0x7DF, &[0x10, 0x14, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(UPSTREAM.take_allocations(), []);
        assert_eq!(CAN.take_written(), []);
    }

    /// `test_na_functional_sf_rdbi_cf01_physical_mf_response`: a functional single frame
    /// request, a segmented physical response whose flow control comes on 0x7E0.
    #[test]
    fn na_functional_request_with_segmented_physical_response() {
        let _guard = setup();
        respond_with(&CF01);
        receive(0x7DF, &[0x03, 0x22, 0xCF, 0x01, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(
            CAN.take_written(),
            [frame(NA_RESPONSE, [0x10, 0x1B, 0x62, 0xCF, 0x01, 0x01, 0x02, 0x00])]
        );
        receive(NA_REQUEST, &[0x30, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(CAN.take_written().len(), 3);
        assert_eq!(PROCESSED.take(), [ProcessingResult::NoError]);
    }

    // -- Extended addressing: 0x600 in, 0x601 out, the target in the first byte -----------

    /// `test_positive_tester_present` and `test_positive_default_session`.
    #[test]
    fn ea_single_frame_request_and_response() {
        let _guard = setup();
        respond_with(&[0x7E, 0x00]);
        receive(EA_REQUEST, &[0x2A, 0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(UPSTREAM.take_received(), [received(EA_TESTER, ECU, &[0x3E, 0x00])]);
        assert_eq!(
            CAN.take_written(),
            [frame(EA_RESPONSE, [0xF4, 0x02, 0x7E, 0x00, 0xCC, 0xCC, 0xCC, 0xCC])]
        );
        assert_eq!(PROCESSED.take(), [ProcessingResult::NoError]);
    }

    /// `test_positive_rdbi_cf01`: first frame, flow control, four consecutive frames of six
    /// bytes.
    #[test]
    fn ea_segmented_response() {
        let _guard = setup();
        respond_with(&CF01);
        receive(EA_REQUEST, &[0x2A, 0x03, 0x22, 0xCF, 0x01, 0x00, 0x00, 0x00]);
        assert_eq!(
            CAN.take_written(),
            [frame(EA_RESPONSE, [0xF4, 0x10, 0x1B, 0x62, 0xCF, 0x01, 0x01, 0x02])]
        );
        receive(EA_REQUEST, &[0x2A, 0x30, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(
            CAN.take_written(),
            [
                frame(EA_RESPONSE, [0xF4, 0x21, 0x00, 0x02, 0x22, 0x02, 0x16, 0x0F]),
                frame(EA_RESPONSE, [0xF4, 0x22, 0x01, 0x00, 0x00, 0x6D, 0x2F, 0x00]),
                frame(EA_RESPONSE, [0xF4, 0x23, 0x00, 0x01, 0x06, 0x00, 0x00, 0x8F]),
                frame(EA_RESPONSE, [0xF4, 0x24, 0xE0, 0x00, 0x00, 0x01, 0xCC, 0xCC]),
            ]
        );
        assert_eq!(PROCESSED.take(), [ProcessingResult::NoError]);
    }

    #[test]
    fn ea_segmented_request_gets_the_ecus_flow_control_on_601() {
        let _guard = setup();
        receive(EA_REQUEST, &[0x2A, 0x10, 0x0A, 0x2E, 0xF1, 0x90, 0x01, 0x02]);
        assert_eq!(
            CAN.take_written(),
            [frame(EA_RESPONSE, [0xF4, 0x30, 0x0F, 0xF2, 0xCC, 0xCC, 0xCC, 0xCC])]
        );
        receive(EA_REQUEST, &[0x2A, 0x21, 0x03, 0x04, 0x05, 0x06, 0x07, 0x00]);
        assert_eq!(
            UPSTREAM.take_received(),
            [received(
                EA_TESTER,
                ECU,
                &[0x2E, 0xF1, 0x90, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07]
            )]
        );
    }

    /// `test_negative_wrong_nl_ta`, `test_negative_can_id_outside_reserved_range` and
    /// `test_negative_zero_length_payload_dropped`.
    #[test]
    fn ea_requests_the_filter_drops() {
        let _guard = setup();
        receive(EA_REQUEST, &[0x2B, 0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
        receive(0x602, &[0x2A, 0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
        receive(EA_REQUEST, &[]);
        assert_eq!(UPSTREAM.take_allocations(), []);
        assert_eq!(CAN.take_written(), []);
    }

    // -- Range extended addressing: the tester on 0x772, the ECU on 0x6AA ------------------

    /// `test_range_extended_basic_request_response`.
    #[test]
    fn rea_single_frame_request_and_response() {
        let _guard = setup();
        respond_with(&[0x50, 0x01, 0x00, 0x32, 0x01]);
        receive(REA_REQUEST, &[0x2A, 0x02, 0x10, 0x01, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(UPSTREAM.take_received(), [received(REA_TESTER, ECU, &[0x10, 0x01])]);
        assert_eq!(
            CAN.take_written(),
            [frame(REA_RESPONSE, [0xF2, 0x05, 0x50, 0x01, 0x00, 0x32, 0x01, 0xCC])]
        );
        assert_eq!(PROCESSED.take(), [ProcessingResult::NoError]);
    }

    /// `test_range_extended_wrong_target_address_dropped`: the layer hands the target byte
    /// up as it is, and the router has no buffer for 0x2B.
    #[test]
    fn rea_wrong_target_address_gets_no_buffer() {
        let _guard = setup();
        respond_with(&[0x7E, 0x00]);
        receive(REA_REQUEST, &[0x2B, 0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(UPSTREAM.take_allocations(), [(BUS_ID, REA_TESTER, 0x2B, 2)]);
        assert_eq!(UPSTREAM.take_received(), []);
        assert_eq!(CAN.take_written(), []);
    }

    #[test]
    fn rea_segmented_response() {
        let _guard = setup();
        respond_with(&CF01);
        receive(REA_REQUEST, &[0x2A, 0x03, 0x22, 0xCF, 0x01, 0x00, 0x00, 0x00]);
        assert_eq!(
            CAN.take_written(),
            [frame(REA_RESPONSE, [0xF2, 0x10, 0x1B, 0x62, 0xCF, 0x01, 0x01, 0x02])]
        );
        receive(REA_REQUEST, &[0x2A, 0x30, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(
            CAN.take_written(),
            [
                frame(REA_RESPONSE, [0xF2, 0x21, 0x00, 0x02, 0x22, 0x02, 0x16, 0x0F]),
                frame(REA_RESPONSE, [0xF2, 0x22, 0x01, 0x00, 0x00, 0x6D, 0x2F, 0x00]),
                frame(REA_RESPONSE, [0xF2, 0x23, 0x00, 0x01, 0x06, 0x00, 0x00, 0x8F]),
                frame(REA_RESPONSE, [0xF2, 0x24, 0xE0, 0x00, 0x00, 0x01, 0xCC, 0xCC]),
            ]
        );
        assert_eq!(PROCESSED.take(), [ProcessingResult::NoError]);
    }

    #[test]
    fn rea_segmented_request_gets_the_ecus_flow_control_on_6aa() {
        let _guard = setup();
        receive(REA_REQUEST, &[0x2A, 0x10, 0x0A, 0x2E, 0xF1, 0x90, 0x01, 0x02]);
        assert_eq!(
            CAN.take_written(),
            [frame(REA_RESPONSE, [0xF2, 0x30, 0x0F, 0xF2, 0xCC, 0xCC, 0xCC, 0xCC])]
        );
        receive(REA_REQUEST, &[0x2A, 0x21, 0x03, 0x04, 0x05, 0x06, 0x07, 0x00]);
        assert_eq!(
            UPSTREAM.take_received(),
            [received(
                REA_TESTER,
                ECU,
                &[0x2E, 0xF1, 0x90, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07]
            )]
        );
    }

    // -- Normal fixed addressing: 0x18DA2AF3 in, 0x18DAF32A out ---------------------------

    #[test]
    fn nf_single_frame_request_and_response() {
        let _guard = setup();
        respond_with(&[0x7E, 0x00]);
        receive(NF_REQUEST, &[0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(UPSTREAM.take_received(), [received(NF_TESTER, ECU, &[0x3E, 0x00])]);
        assert_eq!(
            CAN.take_written(),
            [frame(NF_RESPONSE, [0x02, 0x7E, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC])]
        );
        assert_eq!(PROCESSED.take(), [ProcessingResult::NoError]);
    }

    /// `test_physical_rdbi_cf01_payload`.
    #[test]
    fn nf_segmented_response() {
        let _guard = setup();
        respond_with(&CF01);
        receive(NF_REQUEST, &[0x03, 0x22, 0xCF, 0x01, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(
            CAN.take_written(),
            [frame(NF_RESPONSE, [0x10, 0x1B, 0x62, 0xCF, 0x01, 0x01, 0x02, 0x00])]
        );
        receive(NF_REQUEST, &[0x30, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(
            CAN.take_written(),
            [
                frame(NF_RESPONSE, [0x21, 0x02, 0x22, 0x02, 0x16, 0x0F, 0x01, 0x00]),
                frame(NF_RESPONSE, [0x22, 0x00, 0x6D, 0x2F, 0x00, 0x00, 0x01, 0x06]),
                frame(NF_RESPONSE, [0x23, 0x00, 0x00, 0x8F, 0xE0, 0x00, 0x00, 0x01]),
            ]
        );
        assert_eq!(PROCESSED.take(), [ProcessingResult::NoError]);
    }

    #[test]
    fn nf_segmented_request_gets_the_ecus_flow_control_on_the_swapped_id() {
        let _guard = setup();
        receive(NF_REQUEST, &[0x10, 0x0A, 0x2E, 0xF1, 0x90, 0x01, 0x02, 0x03]);
        assert_eq!(
            CAN.take_written(),
            [frame(NF_RESPONSE, [0x30, 0x0F, 0xF2, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC])]
        );
        receive(NF_REQUEST, &[0x21, 0x04, 0x05, 0x06, 0x07, 0x00, 0x00, 0x00]);
        assert_eq!(
            UPSTREAM.take_received(),
            [received(
                NF_TESTER,
                ECU,
                &[0x2E, 0xF1, 0x90, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07]
            )]
        );
    }

    /// The functional request 0x18DB33F3 is answered physically on 0x18DAF32A.
    #[test]
    fn nf_functional_single_frame_request_is_answered_physically() {
        let _guard = setup();
        respond_with(&[0x7E, 0x00]);
        receive(NF_FUNCTIONAL_REQUEST, &[0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(UPSTREAM.take_received(), [received(NF_TESTER, FUNCTIONAL, &[0x3E, 0x00])]);
        assert_eq!(
            CAN.take_written(),
            [frame(NF_RESPONSE, [0x02, 0x7E, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC])]
        );
    }

    /// `test_all_three_schemes_sf_tester_present_sequential` and
    /// `test_r16_true_concurrent_burst_all_schemes`: one request per scheme, each answered on
    /// its own identifier.
    #[test]
    fn every_scheme_answers_on_its_own_identifier() {
        let _guard = setup();
        respond_with(&[0x7E, 0x00]);
        CAN.receive(NA_REQUEST, &[0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        CAN.receive(EA_REQUEST, &[0x2A, 0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
        CAN.receive(REA_REQUEST, &[0x2A, 0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
        CAN.receive(NF_REQUEST, &[0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        settle();
        let mut written = CAN.take_written();
        written.sort();
        assert_eq!(
            written,
            [
                frame(EA_RESPONSE, [0xF4, 0x02, 0x7E, 0x00, 0xCC, 0xCC, 0xCC, 0xCC]),
                frame(REA_RESPONSE, [0xF2, 0x02, 0x7E, 0x00, 0xCC, 0xCC, 0xCC, 0xCC]),
                frame(NA_RESPONSE, [0x02, 0x7E, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC]),
                frame(NF_RESPONSE, [0x02, 0x7E, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC]),
            ]
        );
        assert_eq!(PROCESSED.take().len(), 4);
    }
}
