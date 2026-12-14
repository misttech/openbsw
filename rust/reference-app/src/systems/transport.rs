// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The transport system, ported from `systems/TransportSystem.cpp` and
//! `transport/ITransportSystem.h`: owns the router the transport layers plug into.

use openbsw_async::ContextType;
use openbsw_async_freertos::LockType;
use openbsw_lifecycle::{ComponentBase, LifecycleComponent};
use openbsw_transport::{RouterBuffers, RouterConfig, TransportLayer, TransportRouterSimple};

use crate::config::{busid, transport_configuration};

/// The router's message bytes, apart from it so that they take no flash (see
/// `RouterBuffers`).
static ROUTER_BUFFERS: RouterBuffers = RouterBuffers::new();

/// The transport component.
pub struct TransportSystem {
    this: &'static Self,
    base: ComponentBase,
    transport_router: TransportRouterSimple<LockType>,
}

impl TransportSystem {
    /// A transport system whose transitions run on `transition_context`, given its own
    /// `'static` address (the router's messages are over its buffers).
    pub const fn new(this: &'static Self, transition_context: ContextType) -> Self {
        Self {
            this,
            base: ComponentBase::with_context(transition_context),
            transport_router: TransportRouterSimple::new(
                &this.transport_router,
                RouterConfig {
                    selfdiag_bus_id: busid::SELFDIAG,
                    can_bus_id: busid::CAN_0,
                    eth_bus_id: None,
                    functional_address: transport_configuration::FUNCTIONAL_ALL_ISO14229,
                    max_functional_payload:
                        transport_configuration::MAX_FUNCTIONAL_MESSAGE_PAYLOAD_SIZE,
                    is_1byte_diag_address_bus: transport_configuration::is_1byte_diag_address_bus,
                    convert_1byte_address_to_2byte:
                        transport_configuration::convert_1byte_address_to_2byte,
                    convert_2byte_address_to_1byte:
                        transport_configuration::convert_2byte_address_to_1byte,
                },
                &ROUTER_BUFFERS,
            ),
        }
    }

    /// The system's name (`getName`).
    pub fn name(&self) -> &'static [u8] {
        b"Transport"
    }

    /// The router, which is also the provider of transport messages
    /// (`getTransportRouterSimple`, `ITransportSystem::getTransportMessageProvider`).
    pub fn transport_router(&'static self) -> &'static TransportRouterSimple<LockType> {
        &self.transport_router
    }

    /// Route messages to and from `layer` (`ITransportSystem::addTransportLayer`).
    pub fn add_transport_layer(&'static self, layer: &'static dyn TransportLayer) {
        self.transport_router.add_transport_layer(layer);
    }

    /// Stop routing to `layer` (`ITransportSystem::removeTransportLayer`).
    pub fn remove_transport_layer(&self, layer: &'static dyn TransportLayer) {
        self.transport_router.remove_transport_layer(layer);
    }
}

/// `ITransportSystem`, as the DoCAN system asks for it.
impl openbsw_docan_configuration::TransportSystem for TransportSystem {
    fn add_transport_layer(&self, layer: &'static dyn TransportLayer) {
        self.this.transport_router.add_transport_layer(layer);
    }

    fn remove_transport_layer(&self, layer: &'static dyn TransportLayer) {
        self.transport_router.remove_transport_layer(layer);
    }
}

/// `ITransportSystem`, as the UDS system asks for it.
impl openbsw_uds_system::TransportSystem for TransportSystem {
    fn add_transport_layer(&'static self, layer: &'static dyn TransportLayer) {
        self.transport_router.add_transport_layer(layer);
    }

    fn remove_transport_layer(&'static self, layer: &'static dyn TransportLayer) {
        self.transport_router.remove_transport_layer(layer);
    }
}

impl LifecycleComponent for TransportSystem {
    fn base(&self) -> &ComponentBase {
        &self.base
    }

    fn init(&'static self) {
        self.transport_router.init();
        // Inform the lifecycle manager that the transition has been completed
        self.transition_done();
    }

    fn run(&'static self) {
        forkpoint::assert_reachable!("lifecycle: the transport system runs");
        self.transition_done();
    }

    fn shutdown(&'static self) {
        self.transition_done();
    }
}
