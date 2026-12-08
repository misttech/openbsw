// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Extended addressing over a linear range of CAN ids, ported from
//! `addressing/DoCanRangeExtendedAddressingFilter.h`.

use core::cell::Cell;

use openbsw_cpp2can::can_id;
use openbsw_cpp2can::filter::{Filter, IntervalFilter, Merger};

use super::AddressConverter;
use super::extended::{ExtendedAddressing, format_extended_address};
use crate::codec::FrameCodec;
use crate::common::{Address, DataLinkAddressPair, INVALID_ADDRESS, TransportAddressPair};

/// Maps CAN addresses to transport addresses and back for extended addressing, for the
/// special (but common) case where a contiguous range of CAN identifiers maps
/// arithmetically onto a contiguous range of transport addresses:
/// `can id = base can id + (transport id - base transport id)`. The port of
/// `DoCanRangeExtendedAddressingFilter`.
///
/// Compared to [`ExtendedAddressingFilter`](super::extended::ExtendedAddressingFilter),
/// this needs no lookup table, at the cost of only supporting such a linear, single-range
/// mapping; an [`IntervalFilter`] matches the ids.
///
/// The transport target address reported upstream for a received request is always the raw
/// target address (the address extension byte) taken from the wire, unmodified; the
/// functional addresses passed to [`init`](Self::init) are used only to detect (and reject)
/// multi-frame requests aimed at a functional target, as required by ISO 15765-2.
pub struct RangeExtendedAddressingFilter {
    filter: IntervalFilter,
    base_can_id: Cell<Address>,
    base_transport_id: Cell<u16>,
    count: Cell<u16>,
    codec: Cell<Option<&'static FrameCodec>>,
    functional_addresses: Cell<&'static [u16]>,
}

// SAFETY: configured by `init` during startup; read afterwards (see `cpp2can::filter`).
unsafe impl Sync for RangeExtendedAddressingFilter {}

impl RangeExtendedAddressingFilter {
    /// An empty filter; call [`init`](Self::init) before use.
    pub const fn new() -> Self {
        Self {
            filter: IntervalFilter::new(),
            base_can_id: Cell::new(0),
            base_transport_id: Cell::new(0),
            count: Cell::new(0),
            codec: Cell::new(None),
            functional_addresses: Cell::new(&[]),
        }
    }

    /// A filter over a range.
    ///
    /// # Panics
    ///
    /// As [`init`](Self::init).
    pub fn with_range(
        base_can_id: Address,
        base_transport_id: u16,
        count: u16,
        functional_addresses: &'static [u16],
        codec: &'static FrameCodec,
    ) -> Self {
        let filter = Self::new();
        filter.init(base_can_id, base_transport_id, count, functional_addresses, codec);
        filter
    }

    /// Take a range of `count` consecutive CAN identifiers from `base_can_id` (raw, base),
    /// which corresponds to `base_transport_id`, and the codec of all of them.
    ///
    /// A request targeting one of `functional_addresses` is reported with an invalid
    /// transmission address, which makes `DoCanReceiver` reject it if it is a multi-frame
    /// request; single-frame requests are not affected.
    ///
    /// # Panics
    ///
    /// If the range is empty or does not fit into a base (11 bit) CAN identifier or into an
    /// address extension byte (the C++ asserts).
    pub fn init(
        &self,
        base_can_id: Address,
        base_transport_id: u16,
        count: u16,
        functional_addresses: &'static [u16],
        codec: &'static FrameCodec,
    ) {
        assert!(count != 0, "range must not be empty");
        // The C++ sum is unsigned 32-bit arithmetic.
        let last_can_id = base_can_id.wrapping_add(u32::from(count) - 1);
        assert!(
            last_can_id <= can_id::MAX_RAW_BASE_ID,
            "range must fit into a base (11 bit) CAN identifier"
        );
        assert!(
            u32::from(base_transport_id) + (u32::from(count) - 1) <= 0xff,
            "range must fit into an address extension byte"
        );
        self.base_can_id.set(base_can_id);
        self.base_transport_id.set(base_transport_id);
        self.count.set(count);
        self.codec.set(Some(codec));
        self.functional_addresses.set(functional_addresses);
        self.filter.add_range(base_can_id, last_can_id);
    }

    fn transport_id_to_can_id(&self, transport_id: u16) -> Option<Address> {
        let base = self.base_transport_id.get();
        if transport_id < base
            || u32::from(transport_id) >= u32::from(base) + u32::from(self.count.get())
        {
            return None;
        }
        Some(self.base_can_id.get() + u32::from(transport_id - base))
    }

    fn can_id_to_transport_id(&self, can_id: Address) -> Option<u16> {
        let base = self.base_can_id.get();
        if can_id < base || can_id >= base + u32::from(self.count.get()) {
            return None;
        }
        Some((u32::from(self.base_transport_id.get()) + (can_id - base)) as u16)
    }

    fn is_functional_address(&self, transport_id: u16) -> bool {
        self.functional_addresses.get().contains(&transport_id)
    }
}

impl Default for RangeExtendedAddressingFilter {
    fn default() -> Self {
        Self::new()
    }
}

impl AddressConverter for RangeExtendedAddressingFilter {
    fn transmission_parameters(
        &self,
        transport_address_pair: &TransportAddressPair,
    ) -> Option<(&'static FrameCodec, DataLinkAddressPair)> {
        let source_can_id = self.transport_id_to_can_id(transport_address_pair.source_id())?;
        let target_can_id = self.transport_id_to_can_id(transport_address_pair.target_id())?;
        // Both ids are within the range, which fits an address extension byte.
        let pair = DataLinkAddressPair::new(
            ExtendedAddressing::pack(target_can_id, transport_address_pair.source_id() as u8),
            ExtendedAddressing::pack(source_can_id, transport_address_pair.target_id() as u8),
        );
        self.codec.get().map(|codec| (codec, pair))
    }

    fn reception_parameters(
        &self,
        reception_address: Address,
    ) -> Option<(&'static FrameCodec, TransportAddressPair, Address)> {
        let can_id = ExtendedAddressing::can_id_of(reception_address);
        // The address extension byte identifies the target of the received frame, i.e. this
        // node.
        let target_id = u16::from(ExtendedAddressing::address_extension_of(reception_address));
        let source_id = self.can_id_to_transport_id(can_id)?;
        let target_can_id = self.transport_id_to_can_id(target_id)?;
        let pair = TransportAddressPair::new(source_id, target_id);
        // ISO 15765-2 forbids multi-frame requests to a functional (broadcast) target, so such
        // a request deliberately reports an invalid transmission address rather than a real
        // one: DoCanReceiver rejects any multi-frame request whose transmission address is
        // invalid, while single-frame functional requests remain unaffected, since the actual
        // response is always addressed independently, once the request has been fully
        // received.
        let transmission_address = if self.is_functional_address(target_id) {
            INVALID_ADDRESS
        } else {
            ExtendedAddressing::pack(target_can_id, source_id as u8)
        };
        forkpoint::assert_reachable!("docan: a range extended addressing request is received");
        self.codec.get().map(|codec| (codec, pair, transmission_address))
    }

    fn format_data_link_address<'b>(&self, address: Address, buffer: &'b mut [u8]) -> &'b [u8] {
        format_extended_address(address, buffer)
    }
}

impl Filter for RangeExtendedAddressingFilter {
    fn add(&self, filter_id: u32) {
        self.filter.add(filter_id);
    }

    fn add_range(&self, from: u32, to: u32) {
        self.filter.add_range(from, to);
    }

    fn matches(&self, filter_id: u32) -> bool {
        self.filter.matches(filter_id)
    }

    fn clear(&self) {
        self.filter.clear();
    }

    fn open(&self) {
        self.filter.open();
    }

    fn accept_merger(&self, merger: &dyn Merger) {
        merger.merge_with_interval(&self.filter);
    }
}

// Ported from docan/test/src/docan/addressing/DoCanRangeExtendedAddressingFilterTest.cpp.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{DefaultFrameSizeMapper, presets};

    static MAPPER: DefaultFrameSizeMapper = DefaultFrameSizeMapper;
    static CODEC: FrameCodec = FrameCodec::new(&presets::PADDED_CLASSIC, &MAPPER);

    const fn pack(can_id: u32, address_extension: u8) -> Address {
        ExtendedAddressing::pack(can_id, address_extension)
    }

    fn cut(functional_addresses: &'static [u16]) -> RangeExtendedAddressingFilter {
        RangeExtendedAddressingFilter::with_range(0x700, 0x00, 0x100, functional_addresses, &CODEC)
    }

    #[test]
    #[should_panic(expected = "range must not be empty")]
    fn init_asserts_if_range_is_empty() {
        let _ = RangeExtendedAddressingFilter::with_range(0x700, 0x00, 0, &[], &CODEC);
    }

    #[test]
    #[should_panic(expected = "range must not be empty")]
    fn init_asserts_if_range_is_empty_after_default_construction() {
        RangeExtendedAddressingFilter::new().init(0x700, 0x00, 0, &[], &CODEC);
    }

    #[test]
    #[should_panic(expected = "base (11 bit) CAN identifier")]
    fn init_asserts_if_can_id_range_exceeds_base_id() {
        // 0x700 + 0x100 - 1 = 0x7ff fits, but one more does not.
        let _ = RangeExtendedAddressingFilter::with_range(0x700, 0x00, 0x101, &[], &CODEC);
    }

    #[test]
    #[should_panic(expected = "address extension byte")]
    fn init_asserts_if_transport_id_range_exceeds_address_byte() {
        let _ = RangeExtendedAddressingFilter::with_range(0x700, 0x80, 0x81, &[], &CODEC);
    }

    #[test]
    fn transmission_params() {
        let cut1 = cut(&[]);
        let cut2 = RangeExtendedAddressingFilter::new();
        cut2.init(0x700, 0x00, 0x100, &[], &CODEC);
        for cut in [&cut1, &cut2] {
            let (codec, pair) =
                cut.transmission_parameters(&TransportAddressPair::new(0xF1, 0x2A)).unwrap();
            assert!(core::ptr::eq(codec, &CODEC));
            assert_eq!(pair, DataLinkAddressPair::new(pack(0x72A, 0xF1), pack(0x7F1, 0x2A)));
            // Out of range source and target transport ids.
            assert!(cut.transmission_parameters(&TransportAddressPair::new(0x101, 0x2A)).is_none());
            assert!(cut.transmission_parameters(&TransportAddressPair::new(0xF1, 0x101)).is_none());
        }
    }

    #[test]
    fn reception_params() {
        let cut = cut(&[]);
        // A request from node 0xF1 to node 0x2A, arriving on node 0xF1's CAN identifier
        // 0x7F1, carrying the target address (0x2A) in the address extension byte.
        let (codec, pair, tx) = cut.reception_parameters(pack(0x7F1, 0x2A)).unwrap();
        assert!(core::ptr::eq(codec, &CODEC));
        assert_eq!(tx, pack(0x72A, 0xF1));
        assert_eq!(pair, TransportAddressPair::new(0xF1, 0x2A));
        // A CAN identifier out of the configured range.
        assert!(cut.reception_parameters(pack(0x2, 0xF1)).is_none());
    }

    #[test]
    fn functional_target_reports_invalid_transmission_address() {
        static FUNCTIONAL_ADDRESSES: [u16; 1] = [0xDF];
        let cut = cut(&FUNCTIONAL_ADDRESSES);
        // A request to the functional target (0xDF) reports an invalid transmission address...
        let (codec, pair, tx) = cut.reception_parameters(pack(0x7F1, 0xDF)).unwrap();
        assert!(core::ptr::eq(codec, &CODEC));
        assert_eq!(tx, INVALID_ADDRESS);
        assert_eq!(pair, TransportAddressPair::new(0xF1, 0xDF));
        // ...while a request to a real physical target (0x2A) is unaffected.
        let (_, _, tx) = cut.reception_parameters(pack(0x7F1, 0x2A)).unwrap();
        assert_eq!(tx, pack(0x72A, 0xF1));
    }

    #[test]
    fn base_transport_id_offset() {
        // CAN ids 0x700-0x70F map to transport ids 0x10-0x1F.
        let cut = RangeExtendedAddressingFilter::with_range(0x700, 0x10, 0x10, &[], &CODEC);
        let (codec, pair, tx) = cut.reception_parameters(pack(0x700, 0x1F)).unwrap();
        assert!(core::ptr::eq(codec, &CODEC));
        assert_eq!(tx, pack(0x70F, 0x10));
        assert_eq!(pair, TransportAddressPair::new(0x10, 0x1F));
        // A transport id below the configured range.
        assert!(cut.reception_parameters(pack(0x700, 0x0F)).is_none());
    }

    #[test]
    fn multiple_functional_addresses_supported() {
        static FUNCTIONAL_ADDRESSES: [u16; 2] = [0xDF, 0xE0];
        let cut = cut(&FUNCTIONAL_ADDRESSES);
        let (_, _, tx) = cut.reception_parameters(pack(0x7F1, 0xDF)).unwrap();
        assert_eq!(tx, INVALID_ADDRESS);
        let (_, _, tx) = cut.reception_parameters(pack(0x7F1, 0xE0)).unwrap();
        assert_eq!(tx, INVALID_ADDRESS);
        let (_, _, tx) = cut.reception_parameters(pack(0x7F1, 0x2A)).unwrap();
        assert_eq!(tx, pack(0x72A, 0xF1));
    }

    #[test]
    fn match_uses_can_id_range_only() {
        let cut = cut(&[]);
        assert!(!cut.matches(0x6FF));
        assert!(cut.matches(0x700));
        assert!(cut.matches(0x7FF));
        assert!(!cut.matches(0x800));
    }

    #[test]
    fn format_data_link_address() {
        let cut = cut(&[]);
        let mut output = [0u8; 20];
        assert_eq!(cut.format_data_link_address(pack(0x7F1, 0x2A), &mut output), b"0x7f1/0x2a");
    }
}
