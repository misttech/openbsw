// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The one transport layer registered for the CAN bus, dispatching to a layer per
//! addressing scheme: ported from `can/DoCanMultiAddressingTransportLayer.h` and `.cpp`.

use openbsw_docan::DoCanTransportLayer;
use openbsw_timer::Lock;
use openbsw_transport::{
    LayerErrorCode, LayerNode, ProviderErrorCode, ProvidingListenerHelper, ReceiveResult,
    TransportLayer, TransportMessage, TransportMessageListener, TransportMessageProcessedListener,
    TransportMessageProvider,
};

use crate::config;

/// Forwards incoming messages and buffer requests of the normal fixed addressing scheme
/// unchanged, except that a functional (broadcast) request's target address is remapped
/// from the legislated wire-level group address
/// ([`config::NORMAL_FIXED_FUNCTIONAL_ADDRESS`], 0x33) to the single, scheme-independent
/// functional address ([`config::FUNCTIONAL_ALL_ISO14229`], 0xDF) expected by the shared
/// upstream transport router and UDS dispatcher.
///
/// `NormalFixedAddressingFilter` deliberately reports the raw wire address unmodified, so
/// this remapping has to happen here instead, once per received message. It does not apply
/// to the other three (table-based) addressing schemes, whose functional target address is
/// already configured (in `DoCanSystem`) to equal `FUNCTIONAL_ALL_ISO14229` on the wire.
pub struct NormalFixedFunctionalAddressRemapper {
    /// The real upstream provider and listener to forward to (after remapping). The C++
    /// keeps two pointers; the helper holds the same pair and, where the C++ would follow a
    /// null pointer, warns as an unregistered layer does.
    upstream: ProvidingListenerHelper,
}

impl NormalFixedFunctionalAddressRemapper {
    /// A remapper for the layer of `bus_id`, bound to nothing.
    pub const fn new(bus_id: u8) -> Self {
        Self { upstream: ProvidingListenerHelper::new(bus_id) }
    }

    /// Bind the real upstream provider and listener to forward to.
    pub fn bind(
        &self,
        provider: Option<&'static dyn TransportMessageProvider>,
        listener: Option<&'static dyn TransportMessageListener>,
    ) {
        self.upstream.set_provider(provider);
        self.upstream.set_listener(listener);
    }

    const fn remap_target_address(target_address: u16) -> u16 {
        if target_address == config::NORMAL_FIXED_FUNCTIONAL_ADDRESS as u16 {
            config::FUNCTIONAL_ALL_ISO14229
        } else {
            target_address
        }
    }
}

impl TransportMessageProvider for NormalFixedFunctionalAddressRemapper {
    fn get_transport_message(
        &self,
        src_bus_id: u8,
        source_address: u16,
        target_address: u16,
        size: u16,
        peek: &[u8],
    ) -> Result<&'static TransportMessage, ProviderErrorCode> {
        self.upstream.get_transport_message(
            src_bus_id,
            source_address,
            Self::remap_target_address(target_address),
            size,
            peek,
        )
    }

    fn release_transport_message(&self, message: &'static TransportMessage) {
        self.upstream.release_transport_message(message);
    }

    fn dump(&self) {
        self.upstream.dump();
    }
}

impl TransportMessageListener for NormalFixedFunctionalAddressRemapper {
    fn message_received(
        &self,
        source_bus_id: u8,
        message: &'static TransportMessage,
        notification: Option<&'static dyn TransportMessageProcessedListener>,
    ) -> ReceiveResult {
        let remapped_target_address = Self::remap_target_address(message.target_id());
        if remapped_target_address != message.target_id() {
            message.set_target_address(remapped_target_address);
        }
        self.upstream.message_received(source_bus_id, message, notification)
    }
}

/// A composite transport layer that showcases how a single application can support several
/// ISO 15765-2 addressing schemes for the same bus (CAN_0) at the same time: the port of
/// `DoCanMultiAddressingTransportLayer`.
///
/// The transport system (and, transitively, the router) only allows a single transport
/// layer to be registered per bus id, so this is that single registered layer; it
/// dispatches to one of four inner [`DoCanTransportLayer`]s - one per addressing scheme -
/// based on the tester address:
/// - normal addressing: tester address 0xF1
/// - extended addressing: tester address 0xF4
/// - range extended addressing: tester address 0xF2
/// - normal fixed addressing: tester address 0xF3
///
/// Dispatch on the `send` (outbound, ECU-to-tester) path looks at the target address of the
/// message to send, since for an outbound message the target address is exactly the
/// tester's address, which is scheme-specific by construction. Dispatch on the receive path
/// needs no special handling here: each inner layer only reacts to the CAN identifiers
/// configured for its own addressing scheme, so incoming requests are routed to the right
/// instance for free at the CAN filter level.
///
/// Since only this composite is registered with the router, only its own providing listener
/// helper gets wired up to the actual upstream provider and listener.
/// [`propagate_providing_listener`](Self::propagate_providing_listener) must be called
/// once, after this instance has been registered, to forward those into each inner layer so
/// that each of them can independently allocate buffers for, and hand up, received messages
/// exactly as if it had been registered directly.
///
/// The C++ binds the four inner layers with `bind()` after constructing them; here they are
/// `'static` objects named at construction, so nothing can be used unbound.
pub struct DoCanMultiAddressingTransportLayer<L: Lock + 'static> {
    bus_id: u8,
    helper: ProvidingListenerHelper,
    node: LayerNode,
    normal_addressing_layer: &'static DoCanTransportLayer<L>,
    extended_addressing_layer: &'static DoCanTransportLayer<L>,
    range_extended_addressing_layer: &'static DoCanTransportLayer<L>,
    normal_fixed_addressing_layer: &'static DoCanTransportLayer<L>,
    normal_fixed_functional_address_remapper: NormalFixedFunctionalAddressRemapper,
}

impl<L: Lock + 'static> DoCanMultiAddressingTransportLayer<L> {
    /// The layer of `bus_id`, dispatching to the inner layers, one per addressing scheme.
    pub const fn new(
        bus_id: u8,
        normal_addressing_layer: &'static DoCanTransportLayer<L>,
        extended_addressing_layer: &'static DoCanTransportLayer<L>,
        range_extended_addressing_layer: &'static DoCanTransportLayer<L>,
        normal_fixed_addressing_layer: &'static DoCanTransportLayer<L>,
    ) -> Self {
        Self {
            bus_id,
            helper: ProvidingListenerHelper::new(bus_id),
            node: LayerNode::new(),
            normal_addressing_layer,
            extended_addressing_layer,
            range_extended_addressing_layer,
            normal_fixed_addressing_layer,
            normal_fixed_functional_address_remapper: NormalFixedFunctionalAddressRemapper::new(
                bus_id,
            ),
        }
    }

    /// Forward this instance's provider and listener (set up when the transport system
    /// added this layer) to all four inner transport layers. Must be called once, after
    /// this instance has been registered with the transport system.
    pub fn propagate_providing_listener(&'static self) {
        let direct_layers = [
            self.normal_addressing_layer,
            self.extended_addressing_layer,
            self.range_extended_addressing_layer,
        ];
        for layer in direct_layers {
            layer.providing_listener_helper().set_provider(self.helper.provider());
            layer.providing_listener_helper().set_listener(self.helper.listener());
        }
        let remapper = &self.normal_fixed_functional_address_remapper;
        remapper.bind(self.helper.provider(), self.helper.listener());
        let helper = self.normal_fixed_addressing_layer.providing_listener_helper();
        helper.set_provider(Some(remapper));
        helper.set_listener(Some(remapper));
    }

    fn transport_layer_for_tester_id(
        &self,
        tester_id: u16,
    ) -> Option<&'static DoCanTransportLayer<L>> {
        match tester_id {
            config::NORMAL_ADDRESSING_TESTER_ID => Some(self.normal_addressing_layer),
            config::EXTENDED_ADDRESSING_TESTER_ID => Some(self.extended_addressing_layer),
            config::RANGE_EXTENDED_ADDRESSING_TESTER_ID => {
                Some(self.range_extended_addressing_layer)
            }
            config::NORMAL_FIXED_ADDRESSING_TESTER_ID => Some(self.normal_fixed_addressing_layer),
            _ => None,
        }
    }
}

impl<L: Lock + 'static> TransportLayer for DoCanMultiAddressingTransportLayer<L> {
    fn bus_id(&self) -> u8 {
        self.bus_id
    }

    fn send(
        &'static self,
        message: &'static TransportMessage,
        notification: Option<&'static dyn TransportMessageProcessedListener>,
    ) -> LayerErrorCode {
        match self.transport_layer_for_tester_id(message.target_id()) {
            Some(layer) => layer.send(message, notification),
            None => LayerErrorCode::SendFail,
        }
    }

    fn providing_listener_helper(&self) -> &ProvidingListenerHelper {
        &self.helper
    }

    fn node(&self) -> &LayerNode {
        &self.node
    }
}
