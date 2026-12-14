// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Two layers over one `DoCanTransportLayerConfig`, as the referenceApp's four layers are:
//! they share the pools of receivers and transmitters, and each keeps the list of its own
//! messages, as each C++ `DoCanReceiver` and `DoCanTransmitter` does.

mod support;

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use openbsw_async::ContextType;
use openbsw_async::mock::MockAsync;
use openbsw_docan::codec::{DefaultFrameSizeMapper, presets};
use openbsw_docan::{
    AddressEntry, DoCanParameters, DoCanTransportLayer, DoCanTransportLayerConfig, FrameCodec,
    NormalAddressing, NormalAddressingFilter, NormalFixedAddressing, NormalFixedAddressingFilter,
    PhysicalCanTransceiver, ReceiverPool, TickGenerator,
};
use openbsw_timer::NoLock;
use openbsw_transport::{LayerErrorCode, ProcessingResult, TransportLayer};
use openbsw_util::logger::LoggerComponent;
use support::{FakeCanTransceiver, Processed, Upstream, message_with};

const BUS_ID: u8 = 1;
const CONTEXT: ContextType = 1;
const TESTER: u16 = 0xF1;
const ECU: u16 = 0x2A;
const NA_REQUEST: u32 = 0x7E0;
const NA_RESPONSE: u32 = 0x7E8;
const NF_REQUEST: u32 = 0x98DA_2AF1;
const NF_RESPONSE: u32 = 0x98DA_F12A;

static SERIAL: Mutex<()> = Mutex::new(());
static MOCK_ASYNC: MockAsync<2> = MockAsync::new([b"main" as &[u8], b"docan"]);
static UPSTREAM: Upstream = Upstream::new();
static PROCESSED: Processed = Processed::new();
static LOGGER: LoggerComponent = LoggerComponent::new();
static MAPPER: DefaultFrameSizeMapper = DefaultFrameSizeMapper;
static CODEC: FrameCodec = FrameCodec::new(&presets::PADDED_CLASSIC, &MAPPER);
static CODECS: [Option<&FrameCodec>; 1] = [Some(&CODEC)];
static NOW_US: AtomicU32 = AtomicU32::new(0);

fn now_us() -> u32 {
    NOW_US.load(Ordering::Relaxed)
}

static PARAMETERS: DoCanParameters =
    DoCanParameters::new(&now_us, 1000, 1000, 1000, 1000, 1, 1, 0, 0);
/// The one config both layers are built over.
static RECEIVERS: ReceiverPool<4> = ReceiverPool::new();
static CONFIG: DoCanTransportLayerConfig<4, 4> =
    DoCanTransportLayerConfig::new(&PARAMETERS, &RECEIVERS);

struct NoTicks;

impl TickGenerator for NoTicks {
    fn tick_needed(&self) {}
}

static TICK_GENERATOR: NoTicks = NoTicks;
static CAN: FakeCanTransceiver = FakeCanTransceiver::new(BUS_ID);

static NA_ENTRIES: [AddressEntry; 1] = [AddressEntry {
    can_reception_id: NA_REQUEST,
    can_transmission_id: NA_RESPONSE,
    transport_source_id: TESTER,
    transport_target_id: ECU,
    reception_codec_idx: 0,
    transmission_codec_idx: 0,
}];
static NA_FILTER: NormalAddressingFilter = NormalAddressingFilter::new();
static NA_TRANSCEIVER: PhysicalCanTransceiver<NormalAddressing> =
    PhysicalCanTransceiver::new(&NA_TRANSCEIVER, &CAN, &NA_FILTER, &NA_FILTER);
static NA_LAYER: DoCanTransportLayer<NoLock> = DoCanTransportLayer::new(
    &NA_LAYER,
    BUS_ID,
    CONTEXT,
    &NA_FILTER,
    &NA_TRANSCEIVER,
    &TICK_GENERATOR,
    &CONFIG,
    &LOGGER,
);

static NF_FILTER: NormalFixedAddressingFilter = NormalFixedAddressingFilter::new();
static NF_TRANSCEIVER: PhysicalCanTransceiver<NormalFixedAddressing> =
    PhysicalCanTransceiver::new(&NF_TRANSCEIVER, &CAN, &NF_FILTER, &NF_FILTER);
static NF_LAYER: DoCanTransportLayer<NoLock> = DoCanTransportLayer::new(
    &NF_LAYER,
    BUS_ID,
    CONTEXT,
    &NF_FILTER,
    &NF_TRANSCEIVER,
    &TICK_GENERATOR,
    &CONFIG,
    &LOGGER,
);

fn setup() -> std::sync::MutexGuard<'static, ()> {
    let guard = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| {
        openbsw_async::set_binding(&MOCK_ASYNC);
        NA_FILTER.init(&NA_ENTRIES, &CODECS);
        NF_FILTER.init(&[], &[], &CODEC);
        for layer in [&NA_LAYER, &NF_LAYER] {
            layer.providing_listener_helper().set_provider(Some(&UPSTREAM));
            layer.providing_listener_helper().set_listener(Some(&UPSTREAM));
            assert_eq!(layer.init(), LayerErrorCode::Ok);
        }
    });
    CAN.reset();
    UPSTREAM.reset(&[]);
    PROCESSED.take();
    guard
}

fn settle() {
    loop {
        MOCK_ASYNC.run_runnables(CONTEXT);
        if !CAN.has_pending() {
            return;
        }
        CAN.flush();
    }
}

const RESPONSE: [u8; 10] = [0x62, 0xF1, 0x90, 1, 2, 3, 4, 5, 6, 7];

/// Each layer times out the response it sent, when its own cyclic task runs.
#[test]
fn each_layer_times_out_its_own_transmission() {
    let _guard = setup();
    assert_eq!(
        NA_LAYER.send(message_with(ECU, TESTER, &RESPONSE), Some(&PROCESSED)),
        LayerErrorCode::Ok
    );
    settle();
    assert_eq!(
        NF_LAYER.send(message_with(ECU, TESTER, &RESPONSE), Some(&PROCESSED)),
        LayerErrorCode::Ok
    );
    settle();
    // Both sent their first frame and wait for the tester's flow control.
    assert_eq!(
        CAN.take_written(),
        [
            (NA_RESPONSE, vec![0x10, 0x0A, 0x62, 0xF1, 0x90, 1, 2, 3]),
            (NF_RESPONSE, vec![0x10, 0x0A, 0x62, 0xF1, 0x90, 1, 2, 3]),
        ]
    );
    // The flow control timeout passes; only one layer looks.
    NOW_US.fetch_add(1_000_001, Ordering::Relaxed);
    NA_LAYER.cyclic_task(now_us());
    settle();
    assert_eq!(PROCESSED.take(), [ProcessingResult::ErrorTimeout]);
    // The other layer's response is still in flight and completes on its own bus ids.
    CAN.receive(NF_REQUEST, &[0x30, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    settle();
    assert_eq!(CAN.take_written(), [(NF_RESPONSE, vec![0x21, 4, 5, 6, 7, 0xCC, 0xCC, 0xCC])]);
    assert_eq!(PROCESSED.take(), [ProcessingResult::NoError]);
}

/// Each layer times out the request it is receiving, when its own cyclic task runs.
#[test]
fn each_layer_times_out_its_own_reception() {
    let _guard = setup();
    let first_frame = [0x10, 0x0A, 0x2E, 0xF1, 0x90, 1, 2, 3];
    CAN.receive(NA_REQUEST, &first_frame);
    CAN.receive(NF_REQUEST, &first_frame);
    settle();
    assert_eq!(
        CAN.take_written(),
        [
            (NA_RESPONSE, vec![0x30, 0x00, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC]),
            (NF_RESPONSE, vec![0x30, 0x00, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC]),
        ]
    );
    // The rx timeout passes; only one layer looks.
    NOW_US.fetch_add(1_000_001, Ordering::Relaxed);
    NF_LAYER.cyclic_task(now_us());
    settle();
    assert_eq!(UPSTREAM.released(), 1);
    // The other layer's request is still in flight and completes.
    CAN.receive(NA_REQUEST, &[0x21, 4, 5, 6, 7, 0, 0, 0]);
    settle();
    let received = UPSTREAM.take_received();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].payload, [0x2E, 0xF1, 0x90, 1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(UPSTREAM.released(), 2);
}

/// Two layers answering at once each get their own frame confirmed.
#[test]
fn layers_send_at_the_same_time() {
    let _guard = setup();
    assert_eq!(
        NA_LAYER.send(message_with(ECU, TESTER, &[0x7E, 0x00]), Some(&PROCESSED)),
        LayerErrorCode::Ok
    );
    assert_eq!(
        NF_LAYER.send(message_with(ECU, TESTER, &[0x7E, 0x00]), Some(&PROCESSED)),
        LayerErrorCode::Ok
    );
    settle();
    assert_eq!(
        CAN.take_written(),
        [
            (NA_RESPONSE, vec![0x02, 0x7E, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC]),
            (NF_RESPONSE, vec![0x02, 0x7E, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC]),
        ]
    );
    assert_eq!(PROCESSED.take(), [ProcessingResult::NoError, ProcessingResult::NoError]);
}
