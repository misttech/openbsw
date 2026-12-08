// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The application's configuration, ported from `asyncCoreConfiguration`'s
//! `async/Config.h`, `asyncBinding`'s `async/AsyncBinding.h`, `app/appConfig.h`,
//! `busid/BusId.h` and `transport/TransportConfiguration.h`, with the options of the
//! NUCLEO-G474RE platform (CAN, transport and UDS; no Ethernet, storage or I/O).

use openbsw_async::ContextType;
use openbsw_async_freertos::Config;

/// The idle task (`AsyncAdapter::TASK_IDLE`).
pub const TASK_IDLE: ContextType = 0;
/// The background task.
pub const TASK_BACKGROUND: ContextType = 1;
/// The BSP task.
pub const TASK_BSP: ContextType = 2;
/// The UDS task.
pub const TASK_UDS: ContextType = 3;
/// The demo task.
pub const TASK_DEMO: ContextType = 4;
/// The Ethernet task.
pub const TASK_ETHERNET: ContextType = 5;
/// The CAN task.
pub const TASK_CAN: ContextType = 6;
/// The system administration task.
pub const TASK_SYSADMIN: ContextType = 7;
/// The safety task.
pub const TASK_SAFETY: ContextType = 8;
/// The number of contexts (`ASYNC_CONFIG_TASK_COUNT`); the timer task is the one after.
pub const ASYNC_CONFIG_TASK_COUNT: usize = 9;
/// The timer task (`AsyncAdapter::TASK_TIMER`).
pub const TASK_TIMER: ContextType = ASYNC_CONFIG_TASK_COUNT as ContextType;
/// The number of tasks in the system (`AsyncAdapter::OS_TASK_COUNT`).
pub const OS_TASK_COUNT: usize = ASYNC_CONFIG_TASK_COUNT + 1;

/// What every context of the application's binding shares: the system tick interval
/// (`ASYNC_CONFIG_TICK_IN_US`) and `AsyncBinding::WAIT_EVENTS_TICK_COUNT`.
pub const ASYNC_BINDING: Config = Config { tick_in_us: 1000, wait_events_tick_count: 100 };

/// The interrupt group of the CAN interrupts (`ISR_GROUP_CAN`).
pub const ISR_GROUP_CAN: usize = 1;
/// The number of interrupt groups (`ISR_GROUP_COUNT`: test, can, enet).
pub const ISR_GROUP_COUNT: usize = 3;
/// The interrupt group names, as `app.cpp` names them: only "test" has one, so `stats
/// cpu` leaves the other groups out.
pub const ISR_GROUP_NAMES: [Option<&[u8]>; ISR_GROUP_COUNT] = [Some(b"test"), None, None];

/// The bus ids, from `busid/BusId.h`.
pub mod busid {
    /// The diagnostics bus.
    pub const SELFDIAG: u8 = 1;
    /// The CAN bus.
    pub const CAN_0: u8 = 2;
    /// The first Ethernet bus.
    pub const ETH_0: u8 = 3;
    /// The second Ethernet bus.
    pub const ETH_1: u8 = 4;

    /// The name of a bus, as `BusIdTraits::getName`.
    pub const fn name(index: u8) -> &'static [u8] {
        match index {
            SELFDIAG => b"SELFDIAG",
            CAN_0 => b"CAN_0",
            ETH_0 => b"ETH_0",
            _ => b"INVALID",
        }
    }
}

/// This ECU's diagnostic address (`app/appConfig.h`, with OBD-style UDS addressing).
pub const LOGICAL_ADDRESS: u16 = openbsw_docan_configuration::config::LOGICAL_ADDRESS;

/// The transport addresses and sizes of `TransportConfiguration.h`.
pub mod transport_configuration {
    use openbsw_transport::logical_address::{LogicalAddress, LogicalAddressConverter};

    use super::busid;

    /// The functional address every ECU answers (`FUNCTIONAL_ALL_ISO14229`).
    pub const FUNCTIONAL_ALL_ISO14229: u16 = 0x00DF;
    /// The largest functional request (`MAX_FUNCTIONAL_MESSAGE_PAYLOAD_SIZE`).
    pub const MAX_FUNCTIONAL_MESSAGE_PAYLOAD_SIZE: u16 = 6;

    const fn tester(address_2byte: u16, address_1byte: u16) -> LogicalAddress {
        LogicalAddress { address_2byte, address_1byte }
    }

    /// The external testers, by their DoIP and their 1-byte address
    /// (`TESTER_ADDRESS_RANGE`).
    pub static TESTER_ADDRESS_RANGE: [LogicalAddress; 12] = [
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
    static CONVERTER: LogicalAddressConverter =
        LogicalAddressConverter::new(&[&TESTER_ADDRESS_RANGE]);

    /// True if the bus uses 1-byte diagnostic addresses (i.e. not a DoIP bus).
    pub fn is_1byte_diag_address_bus(bus_id: u8) -> bool {
        bus_id != busid::ETH_0 && bus_id != busid::ETH_1
    }

    /// `TransportConfiguration::convert2ByteAddressTo1Byte`.
    pub fn convert_2byte_address_to_1byte(address: u16) -> u16 {
        if address & 0xFF00 != 0x0E00 {
            return address;
        }
        CONVERTER.convert_2byte_address_to_1byte(address)
    }

    /// `TransportConfiguration::convert1ByteAddressTo2Byte`.
    pub fn convert_1byte_address_to_2byte(address: u16) -> u16 {
        if address & 0xFFF0 != 0x00F0 {
            return address;
        }
        CONVERTER.convert_1byte_address_to_2byte(address)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bus_names() {
        assert_eq!(busid::name(busid::SELFDIAG), b"SELFDIAG");
        assert_eq!(busid::name(busid::CAN_0), b"CAN_0");
        assert_eq!(busid::name(busid::ETH_0), b"ETH_0");
        assert_eq!(busid::name(4), b"INVALID");
    }

    #[test]
    fn tester_addresses_convert_between_their_two_forms() {
        use transport_configuration::*;
        assert_eq!(convert_2byte_address_to_1byte(0x0EF1), 0x00F1);
        assert_eq!(convert_1byte_address_to_2byte(0x00F1), 0x0EF1);
        // Anything else is left as it is.
        assert_eq!(convert_2byte_address_to_1byte(LOGICAL_ADDRESS), LOGICAL_ADDRESS);
        assert_eq!(convert_1byte_address_to_2byte(0x002A), 0x002A);
        assert!(is_1byte_diag_address_bus(busid::CAN_0));
        assert!(!is_1byte_diag_address_bus(busid::ETH_0));
        assert_eq!(LOGICAL_ADDRESS, 0x0600);
    }

    #[test]
    fn the_timer_task_follows_the_contexts() {
        assert_eq!(TASK_TIMER, 9);
        assert_eq!(OS_TASK_COUNT, 10);
    }
}
