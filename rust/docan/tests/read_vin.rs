// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! One `DoCanTransportLayer` per addressing scheme answering a UDS ReadDataByIdentifier for
//! the VIN (DID 0xF190): the request fits a single CAN frame, the positive response is
//! segmented and waits for the tester's flow control. Ported from
//! `docan/test/src/docan/integration/DoCanReadVinIntegrationTest{NA,EA,EARange,NFA}.cpp`.

mod support;

use std::sync::Mutex;

use openbsw_async::ContextType;
use openbsw_async::mock::MockAsync;
use openbsw_cpp2can::can_id;
use openbsw_docan::codec::{DefaultFrameSizeMapper, presets};
use openbsw_docan::{
    AddressEntry, Addressing, DoCanParameters, DoCanTransportLayer, DoCanTransportLayerConfig,
    ExtendedAddressEntry, ExtendedAddressing, ExtendedAddressingFilter, FlowStatus, FrameCodec,
    NormalAddressing, NormalAddressingFilter, NormalFixedAddressing, NormalFixedAddressingFilter,
    PhysicalCanTransceiver, RangeExtendedAddressingFilter, ReceiverPool, TickGenerator,
};
use openbsw_timer::NoLock;
use openbsw_transport::{LayerErrorCode, ProcessingResult, TransportLayer};
use openbsw_util::logger::LoggerComponent;
use support::{FakeCanTransceiver, Processed, Sent, Upstream, message_with};

// The UDS service ids and the DID of this example: ReadDataByIdentifier (0x22/0x62) for the
// VIN (DID 0xF190).
const SID_READ_DATA_BY_IDENTIFIER: u8 = 0x22;
const SID_READ_DATA_BY_IDENTIFIER_RESPONSE: u8 = 0x62;
const DID_VIN_HIGH: u8 = 0xF1;
const DID_VIN_LOW: u8 = 0x90;
/// A 17 character VIN, as mandated for ISO 3779 and UDS DID 0xF190.
const VIN: &[u8; 17] = b"WVWZZZ1JZXW000001";

/// N_SA of the tester.
const TESTER_ID: u16 = 0xF1;
/// N_TA of the ECU (also the address the ECU has in the referenceApp).
const ECU_ID: u16 = 0x2A;

const BUS_ID: u8 = 1;
const CONTEXT: ContextType = 1;

/// The layers share the async mock, so the tests run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());
static MOCK_ASYNC: MockAsync<2> = MockAsync::new([b"main" as &[u8], b"docan"]);
static UPSTREAM: Upstream = Upstream::new();
static PROCESSED: Processed = Processed::new();
static LOGGER: LoggerComponent = LoggerComponent::new();
static MAPPER: DefaultFrameSizeMapper = DefaultFrameSizeMapper;
/// Classic (8 byte) CAN frame sizing.
static CODEC: FrameCodec = FrameCodec::new(&presets::OPTIMIZED_CLASSIC, &MAPPER);
/// Classic sizing with one byte reserved for the address extension byte (N_TA) in front of
/// the protocol control information.
static EA_CODEC: FrameCodec = FrameCodec::new(&presets::EA_OPTIMIZED_CLASSIC, &MAPPER);

fn system_micro() -> u32 {
    0
}

/// Block size 0: all remaining frames are requested after the first flow control.
static PARAMETERS: DoCanParameters =
    DoCanParameters::new(&system_micro, 1000, 1000, 1000, 1000, 1, 1, 0, 0);

struct NoTicks;

impl TickGenerator for NoTicks {
    fn tick_needed(&self) {}
}

static TICK_GENERATOR: NoTicks = NoTicks;

/// One layer under test and how its frames look on the bus.
struct Wiring {
    layer: &'static DoCanTransportLayer<NoLock>,
    can: &'static FakeCanTransceiver,
    codec: &'static FrameCodec,
    request_can_id: u32,
    response_can_id: u32,
    /// With extended addressing every frame starts with the address of its target.
    extended: bool,
}

/// The frame the tester sends: `payload` with the ECU as the target of the frame.
fn from_tester(wiring: &Wiring, mut payload: Vec<u8>) -> Vec<u8> {
    if wiring.extended {
        payload[0] = ECU_ID as u8;
    }
    payload
}

fn execute() {
    MOCK_ASYNC.run_runnables(CONTEXT);
}

/// The scenario of every `SingleFrameRequestYieldsSegmentedResponse` test; returns the
/// frames the layer sent.
fn single_frame_request_yields_segmented_response(wiring: &Wiring) -> Vec<Sent> {
    openbsw_async::set_binding(&MOCK_ASYNC);
    wiring.can.reset();
    UPSTREAM.reset(&[]);
    PROCESSED.take();
    let layer = wiring.layer;
    layer.providing_listener_helper().set_provider(Some(&UPSTREAM));
    layer.providing_listener_helper().set_listener(Some(&UPSTREAM));
    assert_eq!(layer.init(), LayerErrorCode::Ok);

    UPSTREAM.respond_with(move |request| {
        // Verify the single-frame UDS request: ReadDataByIdentifier(VIN).
        assert_eq!(request.source, TESTER_ID);
        assert_eq!(request.target, ECU_ID);
        assert_eq!(request.payload, [SID_READ_DATA_BY_IDENTIFIER, DID_VIN_HIGH, DID_VIN_LOW]);
        // Build and send the (segmented) positive response.
        let mut response = vec![SID_READ_DATA_BY_IDENTIFIER_RESPONSE, DID_VIN_HIGH, DID_VIN_LOW];
        response.extend_from_slice(VIN);
        assert_eq!(
            layer.send(message_with(ECU_ID, TESTER_ID, &response), Some(&PROCESSED)),
            LayerErrorCode::Ok
        );
    });

    // The single-frame UDS request "22 F1 90" arrives on the request CAN identifier.
    let mut payload = [0u8; 8];
    let (length, _) = wiring
        .codec
        .encode_data_frame(
            &mut payload,
            &[SID_READ_DATA_BY_IDENTIFIER, DID_VIN_HIGH, DID_VIN_LOW],
            0,
            0,
        )
        .unwrap();
    wiring.can.receive(wiring.request_can_id, &from_tester(wiring, payload[..length].to_vec()));

    // Drive the reception and the resulting send of the segmented response until the first
    // frame has been written; then the transceiver confirms that it went out on the bus.
    execute();
    wiring.can.flush();
    assert_eq!(UPSTREAM.take_received().len(), 1);

    // The tester's flow control: "clear to send", no further flow control needed since block
    // size 0 means "send all remaining frames".
    let mut payload = [0u8; 8];
    let length =
        wiring.codec.encode_flow_control_frame(&mut payload, FlowStatus::Cts, 0, 0).unwrap();
    wiring.can.receive(wiring.request_can_id, &from_tester(wiring, payload[..length].to_vec()));

    // The remaining consecutive frames are sent back-to-back (block size 0, separation time
    // 0); flushing confirms each of them as it goes out.
    wiring.can.flush();
    execute();

    // A first frame followed by consecutive frames went to the tester with the expected
    // response CAN identifier (and address extension byte), and they reassemble into the
    // expected positive VIN response.
    let sent = wiring.can.take_written();
    assert!(sent.len() > 1);
    for (id, payload) in &sent {
        assert_eq!(*id, wiring.response_can_id);
        if wiring.extended {
            assert_eq!(payload[0], TESTER_ID as u8);
        }
    }
    let first = wiring.codec.decode_first_frame(&sent[0].1).unwrap();
    assert_eq!(first.message_size, 20);
    assert_eq!(usize::from(first.frame_count), sent.len());
    let mut reassembled = first.data.to_vec();
    for (expected_sequence_number, (_, payload)) in sent.iter().enumerate().skip(1) {
        let (sequence_number, data) = wiring.codec.decode_consecutive_frame(payload).unwrap();
        assert_eq!(usize::from(sequence_number), expected_sequence_number);
        reassembled.extend_from_slice(data);
    }
    let mut expected = vec![SID_READ_DATA_BY_IDENTIFIER_RESPONSE, DID_VIN_HIGH, DID_VIN_LOW];
    expected.extend_from_slice(VIN);
    assert_eq!(reassembled, expected);
    assert_eq!(PROCESSED.take(), [ProcessingResult::NoError]);
    sent
}

/// The statics of one test: the bus, the DoCAN transceiver over it for addressing `$a` and
/// the layer, around the test's own `FILTER`.
macro_rules! wiring {
    ($a:ty, $codec:expr, $request:expr, $response:expr, $extended:expr) => {{
        static CAN: FakeCanTransceiver = FakeCanTransceiver::new(BUS_ID);
        static TRANSCEIVER: PhysicalCanTransceiver<$a> =
            PhysicalCanTransceiver::new(&TRANSCEIVER, &CAN, &FILTER, &FILTER);
        static RECEIVERS: ReceiverPool<1> = ReceiverPool::new();
        static CONFIG: DoCanTransportLayerConfig<1, 1> =
            DoCanTransportLayerConfig::new(&PARAMETERS, &RECEIVERS);
        static LAYER: DoCanTransportLayer<NoLock> = DoCanTransportLayer::new(
            &LAYER,
            BUS_ID,
            CONTEXT,
            &FILTER,
            &TRANSCEIVER,
            &TICK_GENERATOR,
            &CONFIG,
            &LOGGER,
        );
        Wiring {
            layer: &LAYER,
            can: &CAN,
            codec: $codec,
            request_can_id: $request,
            response_can_id: $response,
            extended: $extended,
        }
    }};
}

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Normal addressing: requests on 0x7E0, responses on 0x7E8.
#[test]
fn normal_addressing() {
    let _guard = serial();
    const REQUEST_CAN_ID: u32 = can_id::base(0x7E0);
    const RESPONSE_CAN_ID: u32 = can_id::base(0x7E8);
    static ENTRIES: [AddressEntry; 1] = [AddressEntry {
        can_reception_id: REQUEST_CAN_ID,
        can_transmission_id: RESPONSE_CAN_ID,
        transport_source_id: TESTER_ID,
        transport_target_id: ECU_ID,
        reception_codec_idx: 0,
        transmission_codec_idx: 0,
    }];
    static CODECS: [Option<&FrameCodec>; 1] = [Some(&CODEC)];
    static FILTER: NormalAddressingFilter = NormalAddressingFilter::new();
    FILTER.init(&ENTRIES, &CODECS);
    let wiring = wiring!(NormalAddressing, &CODEC, REQUEST_CAN_ID, RESPONSE_CAN_ID, false);
    let sent = single_frame_request_yields_segmented_response(&wiring);
    assert_eq!(
        sent,
        [
            (RESPONSE_CAN_ID, vec![0x10, 0x14, 0x62, 0xF1, 0x90, b'W', b'V', b'W']),
            (RESPONSE_CAN_ID, vec![0x21, b'Z', b'Z', b'Z', b'1', b'J', b'Z', b'X']),
            (RESPONSE_CAN_ID, vec![0x22, b'W', b'0', b'0', b'0', b'0', b'0', b'1']),
        ]
    );
}

/// Extended addressing: the tester (0xF1) transmits on 0x7F1, the ECU (0x2A) on 0x72A, and
/// the first byte of every frame names its target.
#[test]
fn extended_addressing() {
    let _guard = serial();
    const REQUEST_CAN_ID: u32 = 0x7F1;
    const RESPONSE_CAN_ID: u32 = 0x72A;
    // Ordered ascending by CAN identifier (0x72A < 0x7F1).
    static ENTRIES: [ExtendedAddressEntry; 2] = [
        ExtendedAddressEntry { can_id: RESPONSE_CAN_ID, transport_id: ECU_ID },
        ExtendedAddressEntry { can_id: REQUEST_CAN_ID, transport_id: TESTER_ID },
    ];
    static FILTER: ExtendedAddressingFilter = ExtendedAddressingFilter::new();
    FILTER.init(&ENTRIES, &[], &EA_CODEC);
    let wiring = wiring!(ExtendedAddressing, &EA_CODEC, REQUEST_CAN_ID, RESPONSE_CAN_ID, true);
    let sent = single_frame_request_yields_segmented_response(&wiring);
    assert_eq!(sent.len(), 4);
    assert_eq!(sent[0], (RESPONSE_CAN_ID, vec![0xF1, 0x10, 0x14, 0x62, 0xF1, 0x90, b'W', b'V']));
}

/// Range extended addressing: CAN id 0x700 + transport address.
#[test]
fn range_extended_addressing() {
    let _guard = serial();
    const BASE_CAN_ID: u32 = 0x700;
    const REQUEST_CAN_ID: u32 = BASE_CAN_ID + TESTER_ID as u32;
    const RESPONSE_CAN_ID: u32 = BASE_CAN_ID + ECU_ID as u32;
    static FILTER: RangeExtendedAddressingFilter = RangeExtendedAddressingFilter::new();
    FILTER.init(BASE_CAN_ID, 0x00, 0x100, &[], &EA_CODEC);
    let wiring = wiring!(ExtendedAddressing, &EA_CODEC, REQUEST_CAN_ID, RESPONSE_CAN_ID, true);
    let sent = single_frame_request_yields_segmented_response(&wiring);
    assert_eq!(sent.len(), 4);
    assert_eq!(sent[0], (RESPONSE_CAN_ID, vec![0xF1, 0x10, 0x14, 0x62, 0xF1, 0x90, b'W', b'V']));
}

/// Normal fixed addressing: 29-bit identifiers carrying target and source.
#[test]
fn normal_fixed_addressing() {
    let _guard = serial();
    const PHYSICAL: u32 = NormalFixedAddressing::PHYSICAL_ADDRESSING_ID_BASE;
    const REQUEST_CAN_ID: u32 =
        NormalFixedAddressing::pack(PHYSICAL, ECU_ID as u8, TESTER_ID as u8);
    const RESPONSE_CAN_ID: u32 =
        NormalFixedAddressing::pack(PHYSICAL, TESTER_ID as u8, ECU_ID as u8);
    static FUNCTIONAL_ADDRESSES: [u8; 1] = [0x33];
    static ALLOWED_TESTERS: [u8; 1] = [TESTER_ID as u8];
    static FILTER: NormalFixedAddressingFilter = NormalFixedAddressingFilter::new();
    FILTER.init(&FUNCTIONAL_ADDRESSES, &ALLOWED_TESTERS, &CODEC);
    let wiring = wiring!(NormalFixedAddressing, &CODEC, REQUEST_CAN_ID, RESPONSE_CAN_ID, false);
    let sent = single_frame_request_yields_segmented_response(&wiring);
    assert_eq!(sent.len(), 3);
    assert_eq!(RESPONSE_CAN_ID, 0x98DA_F12A);
    assert_eq!(sent[0], (RESPONSE_CAN_ID, vec![0x10, 0x14, 0x62, 0xF1, 0x90, b'W', b'V', b'W']));
}

/// Every scheme decodes and encodes through the same interface.
#[test]
fn addressing_schemes_share_one_interface() {
    fn round_trip<A: Addressing>(address: u32) -> u32 {
        let mut payload = [0u8; 8];
        let can_id = A::encode_transmission_address(address, &mut payload);
        A::decode_reception_address(can_id, &payload)
    }
    assert_eq!(round_trip::<NormalAddressing>(0x7E8), 0x7E8);
    assert_eq!(
        round_trip::<ExtendedAddressing>(ExtendedAddressing::pack(0x601, 0xF4)),
        ExtendedAddressing::pack(0x601, 0xF4)
    );
    assert_eq!(round_trip::<NormalFixedAddressing>(0x98DA_F32A), 0x98DA_F32A);
}
