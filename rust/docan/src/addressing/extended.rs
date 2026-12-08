// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Extended addressing, ported from `addressing/DoCanExtendedAddressing.h` and
//! `DoCanExtendedAddressingFilter.h`.
//!
//! With extended addressing, the network address information is not (fully) contained in
//! the CAN identifier. Instead, the first payload byte of every frame (SF/FF/CF/FC) carries
//! an address extension byte that identifies the target of that specific frame, allowing
//! several logical connections to share the same CAN identifier. The address extension
//! byte and the (base, 11 bit) CAN identifier are packed into one data link address, so the
//! rest of DoCAN handles it like a plain CAN identifier.

use core::cell::Cell;

use openbsw_cpp2can::can_id;
use openbsw_cpp2can::filter::{BitFieldFilter, Filter, Merger};

use super::{AddressConverter, Addressing, format_address};
use crate::codec::FrameCodec;
use crate::common::{Address, DataLinkAddressPair, INVALID_ADDRESS, TransportAddressPair};

/// Extended addressing: the port of `DoCanExtendedAddressing`.
pub struct ExtendedAddressing;

impl ExtendedAddressing {
    /// Pack a raw (base, 11 bit) CAN identifier and an address extension byte into a single
    /// data link address.
    pub const fn pack(can_id: u32, address_extension: u8) -> Address {
        ((address_extension as u32) << can_id::BASE_ID_BITS) | (can_id & can_id::MAX_RAW_BASE_ID)
    }

    /// The raw (base, 11 bit) CAN identifier of a packed data link address.
    pub const fn can_id_of(packed_address: Address) -> u32 {
        packed_address & can_id::MAX_RAW_BASE_ID
    }

    /// The address extension byte of a packed data link address.
    pub const fn address_extension_of(packed_address: Address) -> u8 {
        (packed_address >> can_id::BASE_ID_BITS) as u8
    }
}

impl Addressing for ExtendedAddressing {
    /// The CAN identifier combined with the address extension byte carried in the first
    /// payload byte (zero for an empty payload).
    fn decode_reception_address(can_id: u32, payload: &[u8]) -> Address {
        Self::pack(can_id, payload.first().copied().unwrap_or(0))
    }

    /// Splits the packed address back into the raw CAN identifier and the address
    /// extension byte, written to the first payload byte.
    fn encode_transmission_address(transmission_address: Address, payload: &mut [u8]) -> u32 {
        if let Some(first) = payload.first_mut() {
            *first = Self::address_extension_of(transmission_address);
        }
        Self::can_id_of(transmission_address)
    }
}

/// One line of an extended addressing table, mapping a raw (base, 11 bit) CAN identifier to
/// the transport address of the node that transmits on it: the port of
/// `DoCanExtendedAddressingFilterAddressEntry`.
///
/// Since the address extension byte carried in a frame's payload always identifies the
/// target of that specific frame, a flat table of these entries is enough to resolve both
/// directions of any connection between the participating nodes: the byte itself gives the
/// target, and looking up its CAN identifier in the table gives the corresponding source
/// (and vice versa for the opposite direction).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtendedAddressEntry {
    /// The raw (base, 11 bit) CAN identifier `transport_id` transmits on.
    pub can_id: Address,
    /// The transport address of the node transmitting on `can_id`.
    pub transport_id: u16,
}

/// Maps CAN addresses to transport addresses and back for extended addressing: the port of
/// `DoCanExtendedAddressingFilter`.
///
/// The transport target address reported upstream for a received request is always the raw
/// target address (the address extension byte) taken from the wire, unmodified. Whether a
/// given target address is to be treated as a functional (broadcast) address is up to the
/// message receiver; the functional addresses passed to [`init`](Self::init) are used only
/// to detect (and reject) multi-frame requests aimed at a functional target, as required by
/// ISO 15765-2.
pub struct ExtendedAddressingFilter {
    filter: BitFieldFilter,
    entries: Cell<&'static [ExtendedAddressEntry]>,
    codec: Cell<Option<&'static FrameCodec>>,
    functional_addresses: Cell<&'static [u16]>,
}

// SAFETY: configured by `init` during startup; read afterwards (see `cpp2can::filter`).
unsafe impl Sync for ExtendedAddressingFilter {}

impl ExtendedAddressingFilter {
    /// An empty filter; call [`init`](Self::init) before use.
    pub const fn new() -> Self {
        Self {
            filter: BitFieldFilter::new(),
            entries: Cell::new(&[]),
            codec: Cell::new(None),
            functional_addresses: Cell::new(&[]),
        }
    }

    /// A filter over `entries`, `functional_addresses` and `codec`.
    ///
    /// # Panics
    ///
    /// As [`init`](Self::init).
    pub fn with_entries(
        entries: &'static [ExtendedAddressEntry],
        functional_addresses: &'static [u16],
        codec: &'static FrameCodec,
    ) -> Self {
        let filter = Self::new();
        filter.init(entries, functional_addresses, codec);
        filter
    }

    /// Take the entries and the (single, shared) codec used for all of them.
    ///
    /// `entries` are ordered (non-strictly) ascending by CAN id: several entries may share a
    /// CAN id (to let a functional target address resolve to the same, real CAN identifier
    /// as another entry's physical target address). A request targeting one of
    /// `functional_addresses` is reported with an invalid transmission address, which makes
    /// `DoCanReceiver` reject it if it is a multi-frame request; single-frame requests are
    /// not affected.
    ///
    /// # Panics
    ///
    /// If `entries` is empty or not in the required order (the C++ asserts).
    pub fn init(
        &self,
        entries: &'static [ExtendedAddressEntry],
        functional_addresses: &'static [u16],
        codec: &'static FrameCodec,
    ) {
        assert!(!entries.is_empty(), "list of addresses must not be empty");
        self.entries.set(entries);
        self.codec.set(Some(codec));
        self.functional_addresses.set(functional_addresses);
        let mut prev_can_id = 0;
        for (index, entry) in entries.iter().enumerate() {
            if index != 0 {
                assert!(
                    prev_can_id <= entry.can_id,
                    "can id must be ascending (duplicates allowed)"
                );
            }
            prev_can_id = entry.can_id;
            self.filter.add(entry.can_id);
        }
    }

    /// The first entry with `can_id` (the C++ `lower_bound`).
    fn find_entry_by_can_id(&self, can_id: Address) -> Option<&'static ExtendedAddressEntry> {
        let entries = self.entries.get();
        entries
            .get(entries.partition_point(|entry| entry.can_id < can_id))
            .filter(|entry| entry.can_id == can_id)
    }

    fn find_entry_by_transport_id(
        &self,
        transport_id: u16,
    ) -> Option<&'static ExtendedAddressEntry> {
        self.entries.get().iter().find(|entry| entry.transport_id == transport_id)
    }

    fn is_functional_address(&self, transport_id: u16) -> bool {
        self.functional_addresses.get().contains(&transport_id)
    }
}

impl Default for ExtendedAddressingFilter {
    fn default() -> Self {
        Self::new()
    }
}

impl AddressConverter for ExtendedAddressingFilter {
    fn transmission_parameters(
        &self,
        transport_address_pair: &TransportAddressPair,
    ) -> Option<(&'static FrameCodec, DataLinkAddressPair)> {
        let source_entry = self.find_entry_by_transport_id(transport_address_pair.source_id())?;
        let target_entry = self.find_entry_by_transport_id(transport_address_pair.target_id())?;
        // The C++ `pack` takes the address extension as a byte: a wider transport id is cut.
        let pair = DataLinkAddressPair::new(
            ExtendedAddressing::pack(target_entry.can_id, transport_address_pair.source_id() as u8),
            ExtendedAddressing::pack(source_entry.can_id, transport_address_pair.target_id() as u8),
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
        let source_entry = self.find_entry_by_can_id(can_id)?;
        let target_entry = self.find_entry_by_transport_id(target_id)?;
        let pair = TransportAddressPair::new(source_entry.transport_id, target_id);
        // ISO 15765-2 forbids multi-frame requests to a functional (broadcast) target, so such
        // a request deliberately reports an invalid transmission address rather than a real
        // one: DoCanReceiver rejects any multi-frame request whose transmission address is
        // invalid, while single-frame functional requests remain unaffected, since the actual
        // response is always addressed independently, once the request has been fully
        // received.
        let transmission_address = if self.is_functional_address(target_id) {
            INVALID_ADDRESS
        } else {
            ExtendedAddressing::pack(target_entry.can_id, source_entry.transport_id as u8)
        };
        forkpoint::assert_reachable!("docan: an extended addressing request is received");
        self.codec.get().map(|codec| (codec, pair, transmission_address))
    }

    fn format_data_link_address<'b>(&self, address: Address, buffer: &'b mut [u8]) -> &'b [u8] {
        format_extended_address(address, buffer)
    }
}

/// A packed address as `0x<can id>/0x<address extension>`.
pub(super) fn format_extended_address(address: Address, buffer: &mut [u8]) -> &[u8] {
    format_address(
        buffer,
        b"0x%03x/0x%02x",
        &[
            ExtendedAddressing::can_id_of(address).into(),
            ExtendedAddressing::address_extension_of(address).into(),
        ],
    )
}

impl Filter for ExtendedAddressingFilter {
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
        merger.merge_with_bit_field(&self.filter);
    }
}

// Ported from docan/test/src/docan/addressing/DoCanExtendedAddressingTest.cpp and
// DoCanExtendedAddressingFilterTest.cpp.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{DefaultFrameSizeMapper, presets};

    const ARBITRARY_PAYLOAD_BYTE: u8 = 0x33;
    const ECU_LOGICAL_ADDRESS: u8 = 0x2A;

    static MAPPER: DefaultFrameSizeMapper = DefaultFrameSizeMapper;
    static CODEC: FrameCodec = FrameCodec::new(&presets::PADDED_CLASSIC, &MAPPER);

    const fn entry(can_id: Address, transport_id: u16) -> ExtendedAddressEntry {
        ExtendedAddressEntry { can_id, transport_id }
    }

    const fn pack(can_id: u32, address_extension: u8) -> Address {
        ExtendedAddressing::pack(can_id, address_extension)
    }

    // A flat table of three independent nodes and the (raw, base) CAN identifier each of
    // them transmits on.
    static TEST_ENTRIES: [ExtendedAddressEntry; 3] =
        [entry(0x513, 0x11), entry(0x638, 0x22), entry(0x745, 0x33)];
    static ENTRIES_WITH_DUPLICATE: [ExtendedAddressEntry; 4] =
        [entry(0x513, 0x11), entry(0x638, 0x22), entry(0x745, 0x33), entry(0x745, 0x44)];

    #[test]
    fn pack_combines_can_id_and_address_extension() {
        assert_eq!(
            pack(0x7F1, ECU_LOGICAL_ADDRESS),
            (u32::from(ECU_LOGICAL_ADDRESS) << 11) | 0x7F1
        );
        assert_eq!(pack(0, 0), 0);
    }

    #[test]
    fn can_id_of_and_address_extension_of_invert_pack() {
        let packed = pack(0x7F1, ECU_LOGICAL_ADDRESS);
        assert_eq!(ExtendedAddressing::can_id_of(packed), 0x7F1);
        assert_eq!(ExtendedAddressing::address_extension_of(packed), ECU_LOGICAL_ADDRESS);
    }

    #[test]
    fn decode_single_frame_with_address() {
        // The first payload byte is the address extension, the rest the (offset) frame.
        let payload = [ECU_LOGICAL_ADDRESS, 0x02, 0x12, 0x34];
        assert_eq!(
            ExtendedAddressing::decode_reception_address(0x7F1, &payload),
            pack(0x7F1, ECU_LOGICAL_ADDRESS)
        );
    }

    #[test]
    fn decode_ignores_qualifier_bits_of_can_id() {
        // Only the lower 11 bits of the given CAN identifier are relevant.
        assert_eq!(
            ExtendedAddressing::decode_reception_address(0xFFFF_F800 | 0x72A, &[0xF1]),
            pack(0x72A, 0xF1)
        );
    }

    #[test]
    fn decode_with_empty_payload_assumes_zero_address_extension() {
        assert_eq!(ExtendedAddressing::decode_reception_address(0x7F1, &[]), pack(0x7F1, 0));
    }

    #[test]
    fn encode_single_frame_with_address() {
        let mut payload = [0x00, ARBITRARY_PAYLOAD_BYTE];
        let can_id =
            ExtendedAddressing::encode_transmission_address(pack(0x72A, 0xF1), &mut payload);
        assert_eq!(can_id, 0x72A);
        // The address extension byte is written to the first payload byte, the rest of the
        // (already encoded) payload is left untouched.
        assert_eq!(payload, [0xF1, ARBITRARY_PAYLOAD_BYTE]);
    }

    #[test]
    fn encode_with_empty_payload_only_decodes_can_id() {
        let can_id = ExtendedAddressing::encode_transmission_address(
            pack(0x7F1, ECU_LOGICAL_ADDRESS),
            &mut [],
        );
        assert_eq!(can_id, 0x7F1);
    }

    #[test]
    #[should_panic(expected = "must not be empty")]
    fn init_asserts_if_entries_is_empty() {
        let _ = ExtendedAddressingFilter::with_entries(&[], &[], &CODEC);
    }

    #[test]
    #[should_panic(expected = "must not be empty")]
    fn init_asserts_if_entries_is_empty_after_default_construction() {
        ExtendedAddressingFilter::new().init(&[], &[], &CODEC);
    }

    #[test]
    fn transmission_params() {
        let cut1 = ExtendedAddressingFilter::with_entries(&TEST_ENTRIES, &[], &CODEC);
        let cut2 = ExtendedAddressingFilter::new();
        cut2.init(&TEST_ENTRIES, &[], &CODEC);
        for cut in [&cut1, &cut2] {
            let (codec, pair) =
                cut.transmission_parameters(&TransportAddressPair::new(0x11, 0x22)).unwrap();
            assert!(core::ptr::eq(codec, &CODEC));
            assert_eq!(pair, DataLinkAddressPair::new(pack(0x638, 0x11), pack(0x513, 0x22)));
            let (codec, pair) =
                cut.transmission_parameters(&TransportAddressPair::new(0x22, 0x33)).unwrap();
            assert!(core::ptr::eq(codec, &CODEC));
            assert_eq!(pair, DataLinkAddressPair::new(pack(0x745, 0x22), pack(0x638, 0x33)));
            // Unknown source id.
            assert!(cut.transmission_parameters(&TransportAddressPair::new(0x99, 0x22)).is_none());
            // Unknown target id.
            assert!(cut.transmission_parameters(&TransportAddressPair::new(0x11, 0x99)).is_none());
        }
    }

    #[test]
    fn reception_params() {
        let cut = ExtendedAddressingFilter::with_entries(&TEST_ENTRIES, &[], &CODEC);
        // A request from node 0x11 to node 0x22, arriving on node 0x11's CAN identifier
        // 0x513, carrying the target address (0x22) in the address extension byte.
        let (codec, pair, tx) = cut.reception_parameters(pack(0x513, 0x22)).unwrap();
        assert!(core::ptr::eq(codec, &CODEC));
        assert_eq!(tx, pack(0x638, 0x11));
        assert_eq!(pair, TransportAddressPair::new(0x11, 0x22));
        let (codec, pair, tx) = cut.reception_parameters(pack(0x638, 0x33)).unwrap();
        assert!(core::ptr::eq(codec, &CODEC));
        assert_eq!(tx, pack(0x745, 0x22));
        assert_eq!(pair, TransportAddressPair::new(0x22, 0x33));
        // The address extension byte does not correspond to any known node.
        assert!(cut.reception_parameters(pack(0x513, 0x99)).is_none());
        // Unknown CAN identifier.
        assert!(cut.reception_parameters(pack(0x2, 0x11)).is_none());
    }

    #[test]
    fn reception_address_is_matched_by_raw_can_id_only() {
        let cut = ExtendedAddressingFilter::with_entries(&TEST_ENTRIES, &[], &CODEC);
        // `matches` is asked with the raw (unpacked) CAN identifier, before the address
        // extension byte has even been read from the payload.
        assert!(!cut.matches(0x512));
        assert!(cut.matches(0x513));
        assert!(!cut.matches(0x514));
        assert!(!cut.matches(0x744));
        assert!(cut.matches(0x745));
        assert!(!cut.matches(0x746));
        // The merger sees the same ids.
        let merged = BitFieldFilter::new();
        cut.accept_merger(&merged);
        assert!(merged.matches(0x745));
        assert!(!merged.matches(0x746));
    }

    #[test]
    #[should_panic(expected = "must be ascending")]
    fn ascending_can_ids_expected() {
        static UNSORTED: [ExtendedAddressEntry; 3] =
            [entry(0x638, 0x22), entry(0x513, 0x11), entry(0x745, 0x33)];
        let _ = ExtendedAddressingFilter::with_entries(&UNSORTED, &[], &CODEC);
    }

    #[test]
    fn duplicate_can_ids_allowed() {
        // A second entry may share its predecessor's CAN id, e.g. to let a functional target
        // address (0x44) resolve to the same, real CAN identifier as another node's physical
        // target address (0x33), both transmitted by the node at 0x745.
        let cut = ExtendedAddressingFilter::with_entries(&ENTRIES_WITH_DUPLICATE, &[], &CODEC);
        let (codec, pair, tx) = cut.reception_parameters(pack(0x513, 0x44)).unwrap();
        assert!(core::ptr::eq(codec, &CODEC));
        assert_eq!(tx, pack(0x745, 0x11));
        assert_eq!(pair, TransportAddressPair::new(0x11, 0x44));
        // A frame on the shared CAN id comes from the first entry's node.
        let (_, pair, _) = cut.reception_parameters(pack(0x745, 0x11)).unwrap();
        assert_eq!(pair, TransportAddressPair::new(0x33, 0x11));
    }

    #[test]
    fn functional_target_reports_invalid_transmission_address() {
        static FUNCTIONAL_ADDRESSES: [u16; 1] = [0x44];
        let cut = ExtendedAddressingFilter::with_entries(
            &ENTRIES_WITH_DUPLICATE,
            &FUNCTIONAL_ADDRESSES,
            &CODEC,
        );
        // A request to the functional target (0x44) reports an invalid transmission address...
        let (codec, pair, tx) = cut.reception_parameters(pack(0x513, 0x44)).unwrap();
        assert!(core::ptr::eq(codec, &CODEC));
        assert_eq!(tx, INVALID_ADDRESS);
        assert_eq!(pair, TransportAddressPair::new(0x11, 0x44));
        // ...while a request to the real physical target (0x33) is unaffected.
        let (_, _, tx) = cut.reception_parameters(pack(0x513, 0x33)).unwrap();
        assert_eq!(tx, pack(0x745, 0x11));
    }

    #[test]
    fn multiple_functional_addresses_supported() {
        static ENTRIES: [ExtendedAddressEntry; 5] = [
            entry(0x513, 0x11),
            entry(0x638, 0x22),
            entry(0x745, 0x33),
            entry(0x745, 0x44),
            entry(0x745, 0x55),
        ];
        static FUNCTIONAL_ADDRESSES: [u16; 2] = [0x44, 0x55];
        let cut = ExtendedAddressingFilter::with_entries(&ENTRIES, &FUNCTIONAL_ADDRESSES, &CODEC);
        // Both configured functional targets report an invalid transmission address...
        let (_, _, tx) = cut.reception_parameters(pack(0x513, 0x44)).unwrap();
        assert_eq!(tx, INVALID_ADDRESS);
        let (_, _, tx) = cut.reception_parameters(pack(0x513, 0x55)).unwrap();
        assert_eq!(tx, INVALID_ADDRESS);
        // ...while a request to the real physical target (0x33) is unaffected.
        let (_, _, tx) = cut.reception_parameters(pack(0x513, 0x33)).unwrap();
        assert_eq!(tx, pack(0x745, 0x11));
    }

    #[test]
    fn format_data_link_address() {
        let cut = ExtendedAddressingFilter::with_entries(&TEST_ENTRIES, &[], &CODEC);
        let mut output = [0u8; 20];
        assert_eq!(cut.format_data_link_address(pack(0x7F1, 0x2A), &mut output), b"0x7f1/0x2a");
    }

    #[test]
    fn transport_ids_wider_than_a_byte_are_cut_as_the_cpp_pack_does() {
        static ENTRIES: [ExtendedAddressEntry; 2] = [entry(0x600, 0xF4), entry(0x601, 0x600)];
        let cut = ExtendedAddressingFilter::with_entries(&ENTRIES, &[], &CODEC);
        let (_, pair) =
            cut.transmission_parameters(&TransportAddressPair::new(0x600, 0xF4)).unwrap();
        assert_eq!(pair, DataLinkAddressPair::new(pack(0x600, 0x00), pack(0x601, 0xF4)));
    }
}
