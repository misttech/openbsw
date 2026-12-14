// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The DoCAN system, ported from `systems/DoCanSystem.h` and `.cpp`.

use openbsw_async::{ContextType, QueueNode, Runnable, TimeUnit, Timeout};
use openbsw_cpp2can::{CanTransceiver, can_id};
use openbsw_docan::codec::{FdFrameSizeMapper, presets};
use openbsw_docan::{
    AddressEntry, DOCAN, DoCanParameters, DoCanTransportLayer, DoCanTransportLayerConfig,
    DoCanTransportLayerContainer, ExtendedAddressEntry, ExtendedAddressing,
    ExtendedAddressingFilter, FrameCodec, NormalAddressing, NormalAddressingFilter,
    NormalFixedAddressing, NormalFixedAddressingFilter, PhysicalCanTransceiver,
    RangeExtendedAddressingFilter, ReceiverPool, TickGenerator,
};
use openbsw_lifecycle::{ComponentBase, LifecycleComponent};
use openbsw_timer::Lock;
use openbsw_transport::TransportLayer;

use crate::config;
use crate::multi_addressing::DoCanMultiAddressingTransportLayer;

/// The cyclic task's period, in milliseconds.
const TIMEOUT_DOCAN_SYSTEM: u32 = 10;
/// Ticks are `TICK_DELTA_TICKS` times 100 us apart.
const TICK_DELTA_TICKS: u32 = 2;
const ALLOCATE_TIMEOUT: u16 = 1000;
const RX_TIMEOUT: u16 = 1000;
const TX_CALLBACK_TIMEOUT: u16 = 1000;
const FLOW_CONTROL_TIMEOUT: u16 = 1000;
const ALLOCATE_RETRY_COUNT: u8 = 15;
const FLOW_CONTROL_WAIT_COUNT: u8 = 15;
const MIN_SEPARATION_TIME: u32 = 200;
const BLOCK_SIZE: u8 = 15;

/// How many transport layers the system holds, one per addressing scheme.
pub const NUM_CAN_TRANSPORT_LAYERS: usize = 4;
/// How many messages the layers can receive at once (the `DoCanTransportLayerConfig`).
const RX_COUNT: usize = 80;
/// How many messages the layers can send at once.
const TX_COUNT: usize = 15;
/// The receiver slots, apart from the system so that they take no flash (see
/// `ReceiverPool`).
static RECEIVER_POOL: ReceiverPool<RX_COUNT> = ReceiverPool::new();

// PLATFORM_SUPPORT_OBD_UDS_ADDRESSING (the feature `obd-uds-addressing`) switches the DoCAN
// channel to the ISO 15765-4 OBD tester addressing (0x7E0 request / 0x7E8 response, logical
// address 0x0600) so off-the-shelf UDS tester tools talk to the board without a custom
// channel configuration. Platforms without the option keep the original example addressing.
#[cfg(feature = "obd-uds-addressing")]
static NORMAL_ADDRESSING_ADDRESSES: [AddressEntry; 1] = [AddressEntry {
    can_reception_id: 0x7E0,
    can_transmission_id: 0x7E8,
    transport_source_id: config::NORMAL_ADDRESSING_TESTER_ID,
    transport_target_id: config::LOGICAL_ADDRESS,
    reception_codec_idx: 0,
    transmission_codec_idx: 0,
}];
#[cfg(not(feature = "obd-uds-addressing"))]
static NORMAL_ADDRESSING_ADDRESSES: [AddressEntry; 2] = [
    AddressEntry {
        can_reception_id: can_id::base(config::NORMAL_ADDRESSING_FUNCTIONAL_CAN_ID as u16),
        // ISO 15765-2 forbids multi-frame requests to a functional (broadcast) target, so
        // this entry deliberately reports an invalid transmission address rather than the
        // real response CAN id: DoCanReceiver rejects any multi-frame request whose
        // transmission address is invalid, while single-frame functional requests remain
        // unaffected, since the actual response is always addressed independently, using
        // the real physical entry below.
        can_transmission_id: openbsw_docan::INVALID_ADDRESS,
        transport_source_id: config::NORMAL_ADDRESSING_TESTER_ID,
        transport_target_id: config::FUNCTIONAL_ALL_ISO14229,
        reception_codec_idx: 0,
        transmission_codec_idx: 0,
    },
    AddressEntry {
        can_reception_id: can_id::base(config::NORMAL_ADDRESSING_REQUEST_CAN_ID as u16),
        can_transmission_id: can_id::base(config::NORMAL_ADDRESSING_RESPONSE_CAN_ID as u16),
        transport_source_id: config::NORMAL_ADDRESSING_TESTER_ID,
        transport_target_id: config::LOGICAL_ADDRESS,
        reception_codec_idx: 0,
        transmission_codec_idx: 0,
    },
];

/// The mapping of each participant's raw CAN identifier to its own transport address, as
/// needed by `ExtendedAddressingFilter`. Entries must be ordered ascending by CAN identifier
/// (duplicates allowed). The third entry deliberately reuses the ECU's own, real response
/// identifier rather than introducing a separate (and therefore incorrect) one, so that
/// even a (relatively unusual) multi-frame functional request would still cause any flow
/// control frame to go out on the right CAN identifier, addressed back to the true sender.
static EXTENDED_ADDRESSING_ADDRESSES: [ExtendedAddressEntry; 3] = [
    ExtendedAddressEntry {
        can_id: can_id::base(config::EXTENDED_ADDRESSING_REQUEST_CAN_ID as u16),
        transport_id: config::EXTENDED_ADDRESSING_TESTER_ID,
    },
    ExtendedAddressEntry {
        can_id: can_id::base(config::EXTENDED_ADDRESSING_RESPONSE_CAN_ID as u16),
        transport_id: config::LOGICAL_ADDRESS,
    },
    ExtendedAddressEntry {
        can_id: can_id::base(config::EXTENDED_ADDRESSING_RESPONSE_CAN_ID as u16),
        transport_id: config::FUNCTIONAL_ALL_ISO14229,
    },
];

/// The functional (broadcast) addresses valid for extended addressing.
static EXTENDED_ADDRESSING_FUNCTIONAL_ADDRESSES: [u16; 1] = [config::FUNCTIONAL_ALL_ISO14229];
/// The functional (broadcast) addresses valid for range extended addressing.
static RANGE_EXTENDED_ADDRESSING_FUNCTIONAL_ADDRESSES: [u16; 1] = [config::FUNCTIONAL_ALL_ISO14229];
/// The functional (group) addresses valid for normal fixed addressing.
static NORMAL_FIXED_FUNCTIONAL_ADDRESS: [u8; 1] = [config::NORMAL_FIXED_FUNCTIONAL_ADDRESS];
/// The allowed testers for normal fixed addressing.
static NORMAL_FIXED_ALLOWED_TESTERS: [u8; 1] = [config::NORMAL_FIXED_ADDRESSING_TESTER_ID as u8];

/// What the DoCAN system needs of the application's transport system: the part of
/// `transport::ITransportSystem` it calls. The application implements it on the system that
/// owns the transport router.
pub trait TransportSystem: Sync {
    /// Add a transport layer as a routing target.
    fn add_transport_layer(&self, layer: &'static dyn TransportLayer);
    /// Remove a transport layer as a routing target.
    fn remove_transport_layer(&self, layer: &'static dyn TransportLayer);
}

/// Asks for ticks while consecutive frames are being paced: the port of
/// `DoCanSystem::TickGeneratorRunnableAdapter` (without its unused `cancelTimeout`).
struct TickGeneratorRunnableAdapter<L: Lock + 'static> {
    this: &'static Self,
    layers: &'static DoCanTransportLayerContainer<L>,
    system_us: &'static (dyn Fn() -> u32 + Sync),
    tick_timeout: Timeout,
    context: ContextType,
    node: QueueNode<dyn Runnable>,
}

impl<L: Lock + 'static> TickGeneratorRunnableAdapter<L> {
    fn schedule_tick(&self) {
        openbsw_async::schedule(
            self.context,
            self.this,
            &self.this.tick_timeout,
            TICK_DELTA_TICKS * 100,
            TimeUnit::Microseconds,
        );
    }
}

impl<L: Lock + 'static> TickGenerator for TickGeneratorRunnableAdapter<L> {
    fn tick_needed(&self) {
        self.schedule_tick();
    }
}

impl<L: Lock + 'static> Runnable for TickGeneratorRunnableAdapter<L> {
    fn execute(&self) {
        if self.layers.tick((self.system_us)()) {
            self.schedule_tick();
        }
    }

    fn node(&self) -> &QueueNode<dyn Runnable> {
        &self.node
    }
}

/// Showcases four ISO 15765-2 addressing schemes active at the same time on CAN_0: the port
/// of `DoCanSystem`.
///
/// - Normal addressing (tester 0xF1; physical request 0x7E0, response 0x7E8, and without
///   the OBD addressing the functional request 0x7DF - the legislative OBD functional
///   request identifier)
/// - Extended addressing (tester 0xF4, explicit CAN identifiers 0x600/0x601)
/// - Range extended addressing (tester 0xF2, CAN identifiers 0x680-0x77F mapped onto the
///   full 256 transport addresses 0x00-0xFF; anchored at 0x680 rather than 0x700 so the
///   range ends at 0x77F, staying clear of the legislative normal addressing identifiers)
/// - Normal fixed addressing (tester 0xF3, 29 bit CAN identifiers per ISO 15765-2)
///
/// Since the transport system only allows a single transport layer to be registered per bus
/// id, the four inner [`DoCanTransportLayer`]s (one per addressing scheme) are dispatched to
/// via a single [`DoCanMultiAddressingTransportLayer`] that is the only layer registered
/// for the bus.
///
/// A `'static` object built in one `static` item, generic over the platform's lock `L`:
///
/// ```text
/// static DOCAN_SYSTEM: DoCanSystem<Lock> = DoCanSystem::new(
///     &DOCAN_SYSTEM, &TRANSPORT_SYSTEM, &CAN_TRANSCEIVER, TASK_CAN, busid::CAN_0,
///     &system_time_us_32bit,
/// );
/// ```
///
/// The C++ constructor takes the CAN system and looks up the transceiver of CAN_0 while it
/// initializes, building the DoCAN transceivers and layers then; here they are built at
/// compile time over the transceiver the application names.
pub struct DoCanSystem<L: Lock + 'static> {
    base: ComponentBase,
    context: ContextType,
    cyclic_timeout: Timeout,
    transport_system: &'static dyn TransportSystem,
    system_us: &'static (dyn Fn() -> u32 + Sync),
    frame_size_mapper: FdFrameSizeMapper,
    classic_codec: FrameCodec,
    extended_addressing_classic_codec: FrameCodec,
    normal_addressing_filter: NormalAddressingFilter,
    extended_addressing_filter: ExtendedAddressingFilter,
    range_extended_addressing_filter: RangeExtendedAddressingFilter,
    normal_fixed_addressing_filter: NormalFixedAddressingFilter,
    parameters: DoCanParameters,
    transport_layer_config: DoCanTransportLayerConfig<RX_COUNT, TX_COUNT>,
    normal_addressing_transceiver: PhysicalCanTransceiver<NormalAddressing>,
    extended_addressing_transceiver: PhysicalCanTransceiver<ExtendedAddressing>,
    range_extended_addressing_transceiver: PhysicalCanTransceiver<ExtendedAddressing>,
    normal_fixed_addressing_transceiver: PhysicalCanTransceiver<NormalFixedAddressing>,
    normal_addressing_layer: DoCanTransportLayer<L>,
    extended_addressing_layer: DoCanTransportLayer<L>,
    range_extended_addressing_layer: DoCanTransportLayer<L>,
    normal_fixed_addressing_layer: DoCanTransportLayer<L>,
    layers: [&'static DoCanTransportLayer<L>; NUM_CAN_TRANSPORT_LAYERS],
    transport_layers: DoCanTransportLayerContainer<L>,
    tick_generator: TickGeneratorRunnableAdapter<L>,
    multi_addressing_transport_layer: DoCanMultiAddressingTransportLayer<L>,
    codecs: [Option<&'static FrameCodec>; 1],
    node: QueueNode<dyn Runnable>,
}

impl<L: Lock + 'static> DoCanSystem<L> {
    /// A DoCAN system given its own `'static` address: registered with `transport_system`,
    /// over the CAN `transceiver` of `bus_id` (`busid::CAN_0`), with its transitions and
    /// tasks on `context` and `system_us` as its clock (the 32-bit microsecond timestamp).
    pub const fn new(
        this: &'static Self,
        transport_system: &'static dyn TransportSystem,
        transceiver: &'static dyn CanTransceiver,
        context: ContextType,
        bus_id: u8,
        system_us: &'static (dyn Fn() -> u32 + Sync),
    ) -> Self {
        Self {
            base: ComponentBase::with_context(context),
            context,
            cyclic_timeout: Timeout::new(),
            transport_system,
            system_us,
            frame_size_mapper: FdFrameSizeMapper,
            classic_codec: FrameCodec::new(&presets::PADDED_CLASSIC, &this.frame_size_mapper),
            extended_addressing_classic_codec: FrameCodec::new(
                &presets::EA_PADDED_CLASSIC,
                &this.frame_size_mapper,
            ),
            normal_addressing_filter: NormalAddressingFilter::new(),
            extended_addressing_filter: ExtendedAddressingFilter::new(),
            range_extended_addressing_filter: RangeExtendedAddressingFilter::new(),
            normal_fixed_addressing_filter: NormalFixedAddressingFilter::new(),
            parameters: DoCanParameters::new(
                system_us,
                ALLOCATE_TIMEOUT,
                RX_TIMEOUT,
                TX_CALLBACK_TIMEOUT,
                FLOW_CONTROL_TIMEOUT,
                ALLOCATE_RETRY_COUNT,
                FLOW_CONTROL_WAIT_COUNT,
                MIN_SEPARATION_TIME,
                BLOCK_SIZE,
            ),
            transport_layer_config: DoCanTransportLayerConfig::new(
                &this.parameters,
                &RECEIVER_POOL,
            ),
            normal_addressing_transceiver: PhysicalCanTransceiver::new(
                &this.normal_addressing_transceiver,
                transceiver,
                &this.normal_addressing_filter,
                &this.normal_addressing_filter,
            ),
            extended_addressing_transceiver: PhysicalCanTransceiver::new(
                &this.extended_addressing_transceiver,
                transceiver,
                &this.extended_addressing_filter,
                &this.extended_addressing_filter,
            ),
            range_extended_addressing_transceiver: PhysicalCanTransceiver::new(
                &this.range_extended_addressing_transceiver,
                transceiver,
                &this.range_extended_addressing_filter,
                &this.range_extended_addressing_filter,
            ),
            normal_fixed_addressing_transceiver: PhysicalCanTransceiver::new(
                &this.normal_fixed_addressing_transceiver,
                transceiver,
                &this.normal_fixed_addressing_filter,
                &this.normal_fixed_addressing_filter,
            ),
            normal_addressing_layer: DoCanTransportLayer::with_parameters(
                &this.normal_addressing_layer,
                bus_id,
                context,
                &this.normal_addressing_filter,
                &this.normal_addressing_transceiver,
                &this.tick_generator,
                &this.transport_layer_config,
                &this.parameters,
                &RECEIVER_POOL,
                &DOCAN,
            ),
            extended_addressing_layer: DoCanTransportLayer::with_parameters(
                &this.extended_addressing_layer,
                bus_id,
                context,
                &this.extended_addressing_filter,
                &this.extended_addressing_transceiver,
                &this.tick_generator,
                &this.transport_layer_config,
                &this.parameters,
                &RECEIVER_POOL,
                &DOCAN,
            ),
            range_extended_addressing_layer: DoCanTransportLayer::with_parameters(
                &this.range_extended_addressing_layer,
                bus_id,
                context,
                &this.range_extended_addressing_filter,
                &this.range_extended_addressing_transceiver,
                &this.tick_generator,
                &this.transport_layer_config,
                &this.parameters,
                &RECEIVER_POOL,
                &DOCAN,
            ),
            normal_fixed_addressing_layer: DoCanTransportLayer::with_parameters(
                &this.normal_fixed_addressing_layer,
                bus_id,
                context,
                &this.normal_fixed_addressing_filter,
                &this.normal_fixed_addressing_transceiver,
                &this.tick_generator,
                &this.transport_layer_config,
                &this.parameters,
                &RECEIVER_POOL,
                &DOCAN,
            ),
            layers: [
                &this.normal_addressing_layer,
                &this.extended_addressing_layer,
                &this.range_extended_addressing_layer,
                &this.normal_fixed_addressing_layer,
            ],
            transport_layers: DoCanTransportLayerContainer::new(&this.layers),
            tick_generator: TickGeneratorRunnableAdapter {
                this: &this.tick_generator,
                layers: &this.transport_layers,
                system_us,
                tick_timeout: Timeout::new(),
                context,
                node: QueueNode::new(),
            },
            multi_addressing_transport_layer: DoCanMultiAddressingTransportLayer::new(
                bus_id,
                &this.normal_addressing_layer,
                &this.extended_addressing_layer,
                &this.range_extended_addressing_layer,
                &this.normal_fixed_addressing_layer,
            ),
            codecs: [Some(&this.classic_codec)],
            node: QueueNode::new(),
        }
    }

    /// The layer registered with the transport system.
    pub fn multi_addressing_transport_layer(
        &'static self,
    ) -> &'static DoCanMultiAddressingTransportLayer<L> {
        &self.multi_addressing_transport_layer
    }
}

impl<L: Lock + 'static> LifecycleComponent for DoCanSystem<L> {
    fn base(&self) -> &ComponentBase {
        &self.base
    }

    fn init(&'static self) {
        self.normal_addressing_filter.init(&NORMAL_ADDRESSING_ADDRESSES, &self.codecs);
        self.extended_addressing_filter.init(
            &EXTENDED_ADDRESSING_ADDRESSES,
            &EXTENDED_ADDRESSING_FUNCTIONAL_ADDRESSES,
            &self.extended_addressing_classic_codec,
        );
        self.range_extended_addressing_filter.init(
            config::RANGE_EXTENDED_ADDRESSING_BASE_CAN_ID,
            config::RANGE_EXTENDED_ADDRESSING_BASE_TRANSPORT_ID,
            config::RANGE_EXTENDED_ADDRESSING_COUNT,
            &RANGE_EXTENDED_ADDRESSING_FUNCTIONAL_ADDRESSES,
            &self.extended_addressing_classic_codec,
        );
        self.normal_fixed_addressing_filter.init(
            &NORMAL_FIXED_FUNCTIONAL_ADDRESS,
            &NORMAL_FIXED_ALLOWED_TESTERS,
            &self.classic_codec,
        );
        self.transition_done();
    }

    /// Adds the multi-addressing transport layer as the single routing target into the
    /// transport system for the bus, then propagates its provider and listener wiring to the
    /// individual inner (per-addressing-scheme) transport layers.
    fn run(&'static self) {
        forkpoint::assert_reachable!("lifecycle: the docan system runs");
        self.transport_system.add_transport_layer(&self.multi_addressing_transport_layer);
        self.multi_addressing_transport_layer.propagate_providing_listener();
        self.transport_layers.init();
        openbsw_async::schedule_at_fixed_rate(
            self.context,
            self,
            &self.cyclic_timeout,
            TIMEOUT_DOCAN_SYSTEM,
            TimeUnit::Milliseconds,
        );
        self.transition_done();
    }

    /// Removes the multi-addressing transport layer and stops running the DoCAN stack.
    fn shutdown(&'static self) {
        self.cyclic_timeout.cancel();
        self.transport_system.remove_transport_layer(&self.multi_addressing_transport_layer);
        self.transition_done();
    }
}

impl<L: Lock + 'static> Runnable for DoCanSystem<L> {
    fn execute(&self) {
        self.transport_layers.cyclic_task((self.system_us)());
    }

    fn node(&self) -> &QueueNode<dyn Runnable> {
        &self.node
    }
}
