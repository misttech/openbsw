// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The simple router, ported from `routing/TransportRouterSimple.h` and `.cpp`: a request
//! from the CAN bus (or, where the application has one, the Ethernet bus) goes to the
//! diagnostic layer, and the answer from there goes back to the bus it came from. Addresses
//! travel in their 2-byte form inside the router and are converted at buses that use the
//! 1-byte form, as the application's `TransportConfiguration` says.

use core::cell::Cell;
use core::marker::PhantomData;

use openbsw_timer::Lock;
use openbsw_util::format::Arg;
use openbsw_util::{log_debug, log_error};

use crate::layer::{LayerErrorCode, TransportLayer};
use crate::message::{
    ProviderErrorCode, ReceiveResult, TransportMessage, TransportMessageListener,
    TransportMessageProcessedListener, TransportMessageProvider,
};
use crate::{TPROUTER, bus_name};

/// The number of full-size buffers.
pub const NUM_BUFFERS: usize = 3;
/// The number of buffers for functional requests.
pub const NUM_FUNCTIONAL_BUFFERS: usize = 8;
/// The size of a full-size buffer.
pub const BUFFER_SIZE: usize = 0xFFF;
/// The size of a functional buffer.
pub const FUNCTIONAL_BUFFER_SIZE: usize = 8;

/// The application's bus ids and addresses the router routes by (`busid` and
/// `TransportConfiguration`).
#[derive(Clone, Copy, Debug)]
pub struct RouterConfig {
    /// The diagnostic application's bus (`busid::SELFDIAG`).
    pub selfdiag_bus_id: u8,
    /// The CAN bus (`busid::CAN_0`).
    pub can_bus_id: u8,
    /// The Ethernet bus (`busid::ETH_0`), for an application built with
    /// `PLATFORM_SUPPORT_ETHERNET`.
    pub eth_bus_id: Option<u8>,
    /// The functional target address (`FUNCTIONAL_ALL_ISO14229`).
    pub functional_address: u16,
    /// The largest functional request (`MAX_FUNCTIONAL_MESSAGE_PAYLOAD_SIZE`).
    pub max_functional_payload: u16,
    /// Whether a bus uses 1-byte diagnostic addresses
    /// (`TransportConfiguration::is1ByteDiagAddressBus`).
    pub is_1byte_diag_address_bus: fn(u8) -> bool,
    /// `TransportConfiguration::convert1ByteAddressTo2Byte`.
    pub convert_1byte_address_to_2byte: fn(u16) -> u16,
    /// `TransportConfiguration::convert2ByteAddressTo1Byte`.
    pub convert_2byte_address_to_1byte: fn(u16) -> u16,
}

/// The bytes of a router's messages: three large and eight small buffers. They hold
/// nothing else, so a `static` of them is all zeros and takes RAM only; a router that
/// held them itself would make the whole static, its few non-zero fields with it, an
/// initial value the image stores in flash.
pub struct RouterBuffers {
    buffers: [[Cell<u8>; BUFFER_SIZE]; NUM_BUFFERS],
    functional_buffers: [[Cell<u8>; FUNCTIONAL_BUFFER_SIZE]; NUM_FUNCTIONAL_BUFFERS],
}

// SAFETY: a buffer is only reached through the message of the router using it, which
// the router hands to one user at a time under its lock.
unsafe impl Sync for RouterBuffers {}

impl RouterBuffers {
    /// Zeroed buffers.
    pub const fn new() -> Self {
        Self {
            buffers: [const { [const { Cell::new(0) }; BUFFER_SIZE] }; NUM_BUFFERS],
            functional_buffers: [const { [const { Cell::new(0) }; FUNCTIONAL_BUFFER_SIZE] };
                NUM_FUNCTIONAL_BUFFERS],
        }
    }
}

impl Default for RouterBuffers {
    fn default() -> Self {
        Self::new()
    }
}

/// Three large and eight small messages over a `RouterBuffers`, and the layers they
/// travel between.
pub struct TransportRouterSimple<L: Lock + 'static> {
    this: &'static Self,
    config: RouterConfig,
    locked: [Cell<bool>; NUM_BUFFERS],
    functional_locked: [Cell<bool>; NUM_FUNCTIONAL_BUFFERS],
    storage: &'static RouterBuffers,
    messages: [TransportMessage; NUM_BUFFERS],
    functional_messages: [TransportMessage; NUM_FUNCTIONAL_BUFFERS],
    layers: Cell<Option<&'static dyn TransportLayer>>,
    bus_id_to_reply: Cell<u8>,
    _lock: PhantomData<fn() -> L>,
}

// SAFETY: the buffer locks change under `L`, the platform lock; the layer list changes
// during lifecycle transitions; the reply bus on the receiving context.
unsafe impl<L: Lock + 'static> Sync for TransportRouterSimple<L> {}

impl<L: Lock + 'static> TransportRouterSimple<L> {
    /// A router, given its own `'static` address, whose messages are over `storage`, which
    /// it must be the only user of.
    pub const fn new(
        this: &'static Self,
        config: RouterConfig,
        storage: &'static RouterBuffers,
    ) -> Self {
        Self {
            this,
            config,
            locked: [const { Cell::new(false) }; NUM_BUFFERS],
            functional_locked: [const { Cell::new(false) }; NUM_FUNCTIONAL_BUFFERS],
            storage,
            messages: [
                TransportMessage::with_buffer(&storage.buffers[0]),
                TransportMessage::with_buffer(&storage.buffers[1]),
                TransportMessage::with_buffer(&storage.buffers[2]),
            ],
            functional_messages: [
                TransportMessage::with_buffer(&storage.functional_buffers[0]),
                TransportMessage::with_buffer(&storage.functional_buffers[1]),
                TransportMessage::with_buffer(&storage.functional_buffers[2]),
                TransportMessage::with_buffer(&storage.functional_buffers[3]),
                TransportMessage::with_buffer(&storage.functional_buffers[4]),
                TransportMessage::with_buffer(&storage.functional_buffers[5]),
                TransportMessage::with_buffer(&storage.functional_buffers[6]),
                TransportMessage::with_buffer(&storage.functional_buffers[7]),
            ],
            layers: Cell::new(None),
            bus_id_to_reply: Cell::new(config.selfdiag_bus_id),
            _lock: PhantomData,
        }
    }

    /// Forget every layer.
    pub fn init(&self) {
        self.layers.set(None);
    }

    /// Forget every layer.
    pub fn shutdown(&self) {
        self.layers.set(None);
    }

    /// Route the messages of `layer`; a second layer for the same bus is refused.
    pub fn add_transport_layer(&'static self, layer: &'static dyn TransportLayer) {
        let mut current = self.layers.get();
        let mut last: Option<&'static dyn TransportLayer> = None;
        while let Some(candidate) = current {
            if candidate.bus_id() == layer.bus_id() {
                log_error!(
                    TPROUTER,
                    b"TpLayer for bus %s must not be registered multiple times",
                    Arg::Str(Some(bus_name(candidate.bus_id())))
                );
                return;
            }
            last = Some(candidate);
            current = candidate.node().next.get();
        }
        layer.providing_listener_helper().set_listener(Some(self));
        layer.providing_listener_helper().set_provider(Some(self));
        layer.node().next.set(None);
        match last {
            None => self.layers.set(Some(layer)),
            Some(last) => last.node().next.set(Some(layer)),
        }
    }

    /// Stop routing the messages of `layer`.
    pub fn remove_transport_layer(&self, layer: &'static dyn TransportLayer) {
        let mut prev: Option<&'static dyn TransportLayer> = None;
        let mut current = self.layers.get();
        while let Some(candidate) = current {
            if core::ptr::addr_eq(candidate, layer) {
                layer.providing_listener_helper().set_listener(None);
                layer.providing_listener_helper().set_provider(None);
                let next = candidate.node().next.take();
                match prev {
                    None => self.layers.set(next),
                    Some(prev) => prev.node().next.set(next),
                }
                return;
            }
            prev = Some(candidate);
            current = candidate.node().next.get();
        }
    }

    fn forward_message_to_transport_layer(
        &self,
        message: &'static TransportMessage,
        dest_bus_id: u8,
        notification: Option<&'static dyn TransportMessageProcessedListener>,
    ) -> LayerErrorCode {
        if (self.config.is_1byte_diag_address_bus)(dest_bus_id) {
            message.set_source_address((self.config.convert_2byte_address_to_1byte)(
                message.source_id(),
            ));
            message.set_target_address((self.config.convert_2byte_address_to_1byte)(
                message.target_id(),
            ));
        }
        let mut current = self.layers.get();
        while let Some(layer) = current {
            if layer.bus_id() == dest_bus_id {
                return layer.send(message, notification);
            }
            current = layer.node().next.get();
        }
        LayerErrorCode::Ok
    }
}

impl<L: Lock + 'static> TransportMessageProvider for TransportRouterSimple<L> {
    fn get_transport_message(
        &self,
        src_bus_id: u8,
        source_address: u16,
        target_address: u16,
        size: u16,
        _peek: &[u8],
    ) -> Result<&'static TransportMessage, ProviderErrorCode> {
        log_debug!(
            TPROUTER,
            b"TransportRouterSimple::getTransportMessage : sourceAddress 0x%x, targetId 0x%x",
            source_address,
            target_address
        );
        let _lock = L::lock();
        let this = self.this;
        let target_id_2byte = if (self.config.is_1byte_diag_address_bus)(src_bus_id) {
            (self.config.convert_1byte_address_to_2byte)(target_address)
        } else {
            target_address
        };
        if target_id_2byte == self.config.functional_address
            && size <= self.config.max_functional_payload
        {
            for (index, locked) in self.functional_locked.iter().enumerate() {
                if !locked.get() {
                    this.functional_messages[index].init(&this.storage.functional_buffers[index]);
                    locked.set(true);
                    return Ok(&this.functional_messages[index]);
                }
            }
        }
        if usize::from(size) > BUFFER_SIZE {
            return Err(ProviderErrorCode::SizeTooLarge);
        }
        for (index, locked) in self.locked.iter().enumerate() {
            if !locked.get() {
                this.messages[index].init(&this.storage.buffers[index]);
                locked.set(true);
                return Ok(&this.messages[index]);
            }
        }
        Err(ProviderErrorCode::NoMsgAvailable)
    }

    fn release_transport_message(&self, message: &'static TransportMessage) {
        let _lock = L::lock();
        for (index, candidate) in self.messages.iter().enumerate() {
            if core::ptr::eq(candidate, message) {
                self.locked[index].set(false);
                return;
            }
        }
        for (index, candidate) in self.functional_messages.iter().enumerate() {
            if core::ptr::eq(candidate, message) {
                self.functional_locked[index].set(false);
                return;
            }
        }
    }
}

impl<L: Lock + 'static> TransportMessageListener for TransportRouterSimple<L> {
    fn message_received(
        &self,
        source_bus_id: u8,
        message: &'static TransportMessage,
        notification: Option<&'static dyn TransportMessageProcessedListener>,
    ) -> ReceiveResult {
        if (self.config.is_1byte_diag_address_bus)(source_bus_id) {
            message.set_source_address((self.config.convert_1byte_address_to_2byte)(
                message.source_id(),
            ));
            message.set_target_address((self.config.convert_1byte_address_to_2byte)(
                message.target_id(),
            ));
        }
        let result = if source_bus_id == self.config.can_bus_id
            || Some(source_bus_id) == self.config.eth_bus_id
        {
            self.bus_id_to_reply.set(source_bus_id);
            self.forward_message_to_transport_layer(
                message,
                self.config.selfdiag_bus_id,
                notification,
            )
        } else if source_bus_id == self.config.selfdiag_bus_id
            && self.bus_id_to_reply.get() != self.config.selfdiag_bus_id
        {
            self.forward_message_to_transport_layer(
                message,
                self.bus_id_to_reply.get(),
                notification,
            )
        } else {
            LayerErrorCode::SendFail
        };
        if result == LayerErrorCode::Ok { ReceiveResult::NoError } else { ReceiveResult::Error }
    }
}

// Ported from transportRouterSimple/test/src/TransportRouterSimpleTest.cpp, with the unit
// test application's `TransportConfiguration`, plus the CAN round trip and the buffer
// bookkeeping.
#[cfg(test)]
mod tests {
    extern crate std;

    use std::sync::Mutex;

    use openbsw_timer::NoLock;

    use super::*;
    use crate::layer::tests::TestLayer;
    use crate::logical_address::{LogicalAddress, LogicalAddressConverter};

    const SELFDIAG: u8 = 1;
    const CAN_0: u8 = 2;
    const ETH_0: u8 = 3;
    const ETH_1: u8 = 4;

    const fn entry(address_2byte: u16, address_1byte: u16) -> LogicalAddress {
        LogicalAddress { address_2byte, address_1byte }
    }

    static ETHERNET: [LogicalAddress; 3] =
        [entry(0x0ECD, 0x00F0), entry(0x0E12, 0x00F1), entry(0x0EFF, 0x00F2)];
    static CAN: [LogicalAddress; 2] = [entry(0x0E10, 0x00F3), entry(0x0E01, 0x00F4)];
    static CONVERTER: LogicalAddressConverter = LogicalAddressConverter::new(&[&ETHERNET, &CAN]);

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

    const CONFIG: RouterConfig = RouterConfig {
        selfdiag_bus_id: SELFDIAG,
        can_bus_id: CAN_0,
        eth_bus_id: Some(ETH_0),
        functional_address: 0xDF,
        max_functional_payload: 6,
        is_1byte_diag_address_bus,
        convert_1byte_address_to_2byte,
        convert_2byte_address_to_1byte,
    };

    static BUFFERS: RouterBuffers = RouterBuffers::new();
    static ROUTER: TransportRouterSimple<NoLock> =
        TransportRouterSimple::new(&ROUTER, CONFIG, &BUFFERS);
    /// The router is one static, so the tests run one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn setup() -> (std::sync::MutexGuard<'static, ()>, &'static TestLayer, &'static TestLayer) {
        let guard = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        ROUTER.init();
        let can = TestLayer::new(CAN_0);
        let selfdiag = TestLayer::new(SELFDIAG);
        ROUTER.add_transport_layer(can);
        ROUTER.add_transport_layer(selfdiag);
        ROUTER.bus_id_to_reply.set(SELFDIAG);
        for locked in ROUTER.locked.iter().chain(ROUTER.functional_locked.iter()) {
            locked.set(false);
        }
        (guard, can, selfdiag)
    }

    #[test]
    fn request_from_eth_response_from_selfdiag_round_trip() {
        let (_serial, _can, selfdiag) = setup();
        let eth = TestLayer::new(ETH_0);
        ROUTER.add_transport_layer(eth);
        // Inbound: a 2-byte tester address is converted for the 1-byte SELFDIAG bus, the
        // ECU address has no mapping.
        let request = ROUTER.get_transport_message(ETH_0, 0x0ECD, 0x0006, 64, &[]).unwrap();
        request.set_source_address(0x0ECD);
        request.set_target_address(0x0006);
        assert_eq!(ROUTER.message_received(ETH_0, request, None), ReceiveResult::NoError);
        assert_eq!(selfdiag.sent.borrow().as_slice(), [(0x00F0, 0x0006)]);
        // Outbound: the ECU answers with 1-byte addresses, which become 2-byte ones and stay
        // so on the Ethernet bus.
        let response = ROUTER.get_transport_message(SELFDIAG, 0x0006, 0x00F0, 64, &[]).unwrap();
        response.set_source_address(0x0006);
        response.set_target_address(0x00F0);
        assert_eq!(ROUTER.message_received(SELFDIAG, response, None), ReceiveResult::NoError);
        assert_eq!(eth.sent.borrow().as_slice(), [(0x0006, 0x0ECD)]);
        ROUTER.release_transport_message(request);
        ROUTER.release_transport_message(response);
        ROUTER.remove_transport_layer(eth);
    }

    #[test]
    fn request_from_can_response_from_selfdiag_round_trip() {
        let (_serial, can, selfdiag) = setup();
        let request = ROUTER.get_transport_message(CAN_0, 0x00F0, 0x002A, 8, &[]).unwrap();
        request.set_source_address(0x00F0);
        request.set_target_address(0x002A);
        assert_eq!(ROUTER.message_received(CAN_0, request, None), ReceiveResult::NoError);
        assert_eq!(selfdiag.sent.borrow().as_slice(), [(0x00F0, 0x002A)]);
        assert!(can.sent.borrow().is_empty());
        assert!(core::ptr::eq(selfdiag.providing_listener_helper().provider().unwrap(), &ROUTER));
        let response = ROUTER.get_transport_message(SELFDIAG, 0x002A, 0x00F0, 8, &[]).unwrap();
        assert!(!core::ptr::eq(request, response));
        response.set_source_address(0x002A);
        response.set_target_address(0x00F0);
        assert_eq!(ROUTER.message_received(SELFDIAG, response, None), ReceiveResult::NoError);
        assert_eq!(can.sent.borrow().as_slice(), [(0x002A, 0x00F0)]);
        // A layer that fails to send fails the reception.
        can.result.set(LayerErrorCode::QueueFull);
        assert_eq!(ROUTER.message_received(SELFDIAG, response, None), ReceiveResult::Error);
        ROUTER.release_transport_message(request);
        ROUTER.release_transport_message(response);
        ROUTER.remove_transport_layer(can);
        ROUTER.remove_transport_layer(selfdiag);
        assert!(selfdiag.providing_listener_helper().provider().is_none());
        ROUTER.shutdown();
    }

    #[test]
    fn get_transport_message_from_can_functional_address() {
        let (_serial, _can, _selfdiag) = setup();
        let message = ROUTER.get_transport_message(CAN_0, 0x00F3, 0x00DF, 6, &[]).unwrap();
        assert_eq!(message.max_payload_length(), FUNCTIONAL_BUFFER_SIZE as u16);
        // Eight functional buffers, then the large ones.
        let mut taken = std::vec![message];
        for _ in 1..NUM_FUNCTIONAL_BUFFERS {
            taken.push(ROUTER.get_transport_message(CAN_0, 0x00F3, 0x00DF, 6, &[]).unwrap());
        }
        let large = ROUTER.get_transport_message(CAN_0, 0x00F3, 0x00DF, 6, &[]).unwrap();
        assert_eq!(large.max_payload_length(), BUFFER_SIZE as u16);
        // A functional request too long for the small buffers takes a large one.
        let long = ROUTER.get_transport_message(CAN_0, 0x00F3, 0x00DF, 7, &[]).unwrap();
        assert_eq!(long.max_payload_length(), BUFFER_SIZE as u16);
        for message in taken.into_iter().chain([large, long]) {
            ROUTER.release_transport_message(message);
        }
    }

    #[test]
    fn get_transport_message_size_too_large_and_exhausted() {
        let (_serial, _can, _selfdiag) = setup();
        assert_eq!(
            ROUTER.get_transport_message(CAN_0, 0x00F0, 0x002A, BUFFER_SIZE as u16 + 1, &[]),
            Err(ProviderErrorCode::SizeTooLarge)
        );
        let taken: std::vec::Vec<_> = (0..NUM_BUFFERS)
            .map(|_| ROUTER.get_transport_message(CAN_0, 0x00F0, 0x002A, 100, &[]).unwrap())
            .collect();
        assert_eq!(
            ROUTER.get_transport_message(CAN_0, 0x00F0, 0x002A, 100, &[]),
            Err(ProviderErrorCode::NoMsgAvailable)
        );
        ROUTER.release_transport_message(taken[1]);
        assert!(core::ptr::eq(
            ROUTER.get_transport_message(CAN_0, 0x00F0, 0x002A, 100, &[]).unwrap(),
            taken[1]
        ));
        for message in taken {
            ROUTER.release_transport_message(message);
        }
    }

    #[test]
    fn message_received_from_selfdiag_without_reply_target() {
        let (_serial, can, selfdiag) = setup();
        let message = ROUTER.get_transport_message(SELFDIAG, 0x002A, 0x00F0, 8, &[]).unwrap();
        assert_eq!(ROUTER.message_received(SELFDIAG, message, None), ReceiveResult::Error);
        assert!(can.sent.borrow().is_empty());
        // An unknown bus is refused too.
        assert_eq!(ROUTER.message_received(9, message, None), ReceiveResult::Error);
        // A second layer for a bus is refused.
        let other = TestLayer::new(CAN_0);
        ROUTER.add_transport_layer(other);
        assert!(other.providing_listener_helper().provider().is_none());
        ROUTER.release_transport_message(message);
        ROUTER.remove_transport_layer(can);
        ROUTER.remove_transport_layer(selfdiag);
    }
}
