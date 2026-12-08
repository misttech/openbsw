// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Normal fixed addressing, ported from `addressing/DoCanNormalFixedAddressing.h` and
//! `DoCanNormalFixedAddressingFilter.h`.
//!
//! With normal fixed addressing, the network address information is fully contained in the
//! (29 bit, extended) CAN identifier:
//!
//! ```text
//! bit 28-16: fixed to 0x18DA (physical) or 0x18DB (functional), see ISO 15765-2
//! bit 15-8:  target address (physical) or functional address (functional)
//! bit 7-0:   source address
//! ```

use core::cell::Cell;

use openbsw_cpp2can::can_id;
use openbsw_cpp2can::filter::{Filter, MaskFilter, Merger};

use super::{AddressConverter, Addressing, format_address};
use crate::codec::FrameCodec;
use crate::common::{Address, DataLinkAddressPair, INVALID_ADDRESS, TransportAddressPair};

/// Normal fixed addressing: the port of `DoCanNormalFixedAddressing`. A data link address is
/// the fully qualified CAN identifier, carrying the extended id qualifier bit.
pub struct NormalFixedAddressing;

impl NormalFixedAddressing {
    /// The fixed bits 28-16 identifying a physical (1:1) request or response.
    pub const PHYSICAL_ADDRESSING_ID_BASE: u32 = 0x18DA_0000;
    /// The fixed bits 28-16 identifying a functional (1:n) request.
    pub const FUNCTIONAL_ADDRESSING_ID_BASE: u32 = 0x18DB_0000;

    /// Pack an addressing id base ([`Self::PHYSICAL_ADDRESSING_ID_BASE`] or
    /// [`Self::FUNCTIONAL_ADDRESSING_ID_BASE`]), a target (physical) or group (functional)
    /// address and a source address into a single (fully qualified, extended) CAN identifier.
    pub const fn pack(addressing_id_base: u32, target_address: u8, source_address: u8) -> Address {
        can_id::extended(
            addressing_id_base | ((target_address as u32) << 8) | source_address as u32,
        )
    }

    /// The addressing id base of a packed CAN identifier: bits 28-16, without the extended id
    /// qualifier bit and the target and source addresses.
    pub const fn addressing_id_base_of(can_id: Address) -> u32 {
        can_id & 0x1FFF_0000
    }

    /// The target (physical) or group (functional) address byte of a packed CAN identifier.
    pub const fn target_address_of(can_id: Address) -> u8 {
        (can_id >> 8) as u8
    }

    /// The source address byte of a packed CAN identifier.
    pub const fn source_address_of(can_id: Address) -> u8 {
        can_id as u8
    }
}

impl Addressing for NormalFixedAddressing {
    /// The identifier itself: it carries the complete addressing information.
    fn decode_reception_address(can_id: u32, _payload: &[u8]) -> Address {
        can_id
    }

    /// The address is the identifier; the payload is not touched.
    fn encode_transmission_address(transmission_address: Address, _payload: &mut [u8]) -> u32 {
        transmission_address
    }
}

/// Maps CAN addresses to transport addresses and back for normal fixed addressing: the port
/// of `DoCanNormalFixedAddressingFilter`.
///
/// Since the source and target address are directly encoded in the CAN identifier, no
/// address lookup table is required; the raw source and target address bytes (0-255) are
/// used directly as transport addresses. The filter does not need to know its "own"
/// address: it merely extracts the target address (N_TA) from a received frame and passes
/// it on.
///
/// A physical (1:1) request is valid unless its target address happens to be one of the
/// configured functional addresses (that value is reserved for functional addressing). A
/// functional (1:n) request is valid only if its target address is one of the configured
/// functional addresses. Responses (and flow control frames) are always sent using physical
/// addressing, since ISO 14229 requires functional requests to be single-frame only.
///
/// The transport target address reported upstream for a functional request is always the
/// raw functional address byte taken from the wire, unmodified; whether it is a functional
/// (broadcast) address is up to the message receiver to decide.
pub struct NormalFixedAddressingFilter {
    filter: MaskFilter,
    functional_addresses: Cell<&'static [u8]>,
    /// The allowed tester (source) addresses. Empty means no restriction.
    allowed_testers: Cell<&'static [u8]>,
    codec: Cell<Option<&'static FrameCodec>>,
}

// SAFETY: configured by `init` during startup; read afterwards (see `cpp2can::filter`).
unsafe impl Sync for NormalFixedAddressingFilter {}

impl NormalFixedAddressingFilter {
    /// An empty filter; call [`init`](Self::init) before use.
    pub const fn new() -> Self {
        Self {
            filter: MaskFilter::new(),
            functional_addresses: Cell::new(&[]),
            allowed_testers: Cell::new(&[]),
            codec: Cell::new(None),
        }
    }

    /// A filter over `functional_addresses`, `allowed_testers` and `codec`.
    pub fn with_addresses(
        functional_addresses: &'static [u8],
        allowed_testers: &'static [u8],
        codec: &'static FrameCodec,
    ) -> Self {
        let filter = Self::new();
        filter.init(functional_addresses, allowed_testers, codec);
        filter
    }

    /// Whether `tester_address`, the source address of a received frame, is in the list of
    /// allowed testers.
    pub fn is_allowed_tester(&self, tester_address: u8) -> bool {
        self.allowed_testers.get().contains(&tester_address)
    }

    /// Take the addresses used for functional addressing, the valid source addresses and the
    /// (single, shared) codec of all connections. An empty `allowed_testers` is a valid
    /// configuration meaning "no restriction - accept any tester".
    pub fn init(
        &self,
        functional_addresses: &'static [u8],
        allowed_testers: &'static [u8],
        codec: &'static FrameCodec,
    ) {
        self.functional_addresses.set(functional_addresses);
        self.allowed_testers.set(allowed_testers);
        self.codec.set(Some(codec));
        let physical_base =
            NormalFixedAddressing::pack(NormalFixedAddressing::PHYSICAL_ADDRESSING_ID_BASE, 0, 0);
        let functional_base =
            NormalFixedAddressing::pack(NormalFixedAddressing::FUNCTIONAL_ADDRESSING_ID_BASE, 0, 0);
        // The target and source address bytes (bits 0-15) may take any value.
        self.filter.add_range(physical_base, physical_base | 0xFFFF);
        self.filter.add_range(functional_base, functional_base | 0xFFFF);
    }

    fn is_functional_address(&self, address: u8) -> bool {
        self.functional_addresses.get().contains(&address)
    }
}

impl Default for NormalFixedAddressingFilter {
    fn default() -> Self {
        Self::new()
    }
}

impl AddressConverter for NormalFixedAddressingFilter {
    fn transmission_parameters(
        &self,
        transport_address_pair: &TransportAddressPair,
    ) -> Option<(&'static FrameCodec, DataLinkAddressPair)> {
        // Transport ids must fit into a single address byte.
        let source_address = u8::try_from(transport_address_pair.source_id()).ok()?;
        let target_address = u8::try_from(transport_address_pair.target_id()).ok()?;
        // Transmission is always physical, functional requests are single-frame only and
        // therefore never require this connection-oriented (multi-frame/flow-control) path.
        let pair = DataLinkAddressPair::new(
            NormalFixedAddressing::pack(
                NormalFixedAddressing::PHYSICAL_ADDRESSING_ID_BASE,
                source_address,
                target_address,
            ),
            NormalFixedAddressing::pack(
                NormalFixedAddressing::PHYSICAL_ADDRESSING_ID_BASE,
                target_address,
                source_address,
            ),
        );
        self.codec.get().map(|codec| (codec, pair))
    }

    fn reception_parameters(
        &self,
        reception_address: Address,
    ) -> Option<(&'static FrameCodec, TransportAddressPair, Address)> {
        let addressing_id_base = NormalFixedAddressing::addressing_id_base_of(reception_address);
        let target_address = NormalFixedAddressing::target_address_of(reception_address);
        let source_address = NormalFixedAddressing::source_address_of(reception_address);
        // Reject requests from testers that are not configured: the request silently
        // disappears before UDS processing starts.
        if !self.allowed_testers.get().is_empty() && !self.is_allowed_tester(source_address) {
            return None;
        }
        let is_functional = match addressing_id_base {
            NormalFixedAddressing::PHYSICAL_ADDRESSING_ID_BASE => {
                if self.is_functional_address(target_address) {
                    // The target address byte is reserved for functional addressing in this
                    // configuration.
                    return None;
                }
                false
            }
            NormalFixedAddressing::FUNCTIONAL_ADDRESSING_ID_BASE => {
                if !self.is_functional_address(target_address) {
                    return None;
                }
                true
            }
            _ => return None,
        };
        // The reported target address is always the raw target address byte taken from the
        // wire, unmodified; it is up to the message receiver to recognize it as a functional
        // (broadcast) address if it needs to.
        let pair = TransportAddressPair::new(u16::from(source_address), u16::from(target_address));
        // ISO 15765-2 forbids multi-frame requests to a functional (broadcast) target, so a
        // functional request deliberately reports an invalid transmission address rather
        // than a real one: DoCanReceiver rejects any multi-frame request whose transmission
        // address is invalid, while single-frame functional requests remain unaffected,
        // since the actual response is always addressed independently, once the request has
        // been fully received.
        let transmission_address = if is_functional {
            INVALID_ADDRESS
        } else {
            NormalFixedAddressing::pack(
                NormalFixedAddressing::PHYSICAL_ADDRESSING_ID_BASE,
                source_address,
                target_address,
            )
        };
        forkpoint::assert_reachable!("docan: a normal fixed addressing request is received");
        self.codec.get().map(|codec| (codec, pair, transmission_address))
    }

    fn format_data_link_address<'b>(&self, address: Address, buffer: &'b mut [u8]) -> &'b [u8] {
        format_address(
            buffer,
            b"0x%02x/0x%02x",
            &[
                NormalFixedAddressing::target_address_of(address).into(),
                NormalFixedAddressing::source_address_of(address).into(),
            ],
        )
    }
}

impl Filter for NormalFixedAddressingFilter {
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
        merger.merge_with_mask(&self.filter);
    }
}

// Ported from docan/test/src/docan/addressing/DoCanNormalFixedAddressingTest.cpp and
// DoCanNormalFixedAddressingFilterTest.cpp.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{DefaultFrameSizeMapper, presets};

    /// The ECU's diagnostic address.
    const NF_TEST_SA: u8 = 0x2A;
    /// The tester's address.
    const NF_TEST_TA: u8 = 0xF3;
    const NORMAL_FIXED_FUNCTIONAL_ADDRESS: u8 = 0x33;
    const PHYSICAL: u32 = NormalFixedAddressing::PHYSICAL_ADDRESSING_ID_BASE;
    const FUNCTIONAL: u32 = NormalFixedAddressing::FUNCTIONAL_ADDRESSING_ID_BASE;

    static MAPPER: DefaultFrameSizeMapper = DefaultFrameSizeMapper;
    static CODEC: FrameCodec = FrameCodec::new(&presets::PADDED_CLASSIC, &MAPPER);
    static FUNCTIONAL_ADDRESSES: [u8; 1] = [NORMAL_FIXED_FUNCTIONAL_ADDRESS];
    static ALLOWED_TESTERS: [u8; 1] = [NF_TEST_TA];

    const fn pack(base: u32, target: u8, source: u8) -> Address {
        NormalFixedAddressing::pack(base, target, source)
    }

    fn cut() -> NormalFixedAddressingFilter {
        NormalFixedAddressingFilter::with_addresses(&FUNCTIONAL_ADDRESSES, &ALLOWED_TESTERS, &CODEC)
    }

    #[test]
    fn pack_combines_all_fields_and_sets_extended_qualifier_bit() {
        let packed = pack(PHYSICAL, 0x2A, 0xF1);
        assert_eq!(packed, can_id::EXTENDED_QUALIFIER_BIT | PHYSICAL | (0x2A << 8) | 0xF1);
        assert!(can_id::is_extended(packed));
    }

    #[test]
    fn field_accessors_invert_pack() {
        let packed = pack(FUNCTIONAL, 0x33, 0x44);
        assert_eq!(NormalFixedAddressing::addressing_id_base_of(packed), FUNCTIONAL);
        assert_eq!(NormalFixedAddressing::target_address_of(packed), 0x33);
        assert_eq!(NormalFixedAddressing::source_address_of(packed), 0x44);
    }

    #[test]
    fn decode_reception_address_returns_can_id_unchanged() {
        let can_id = pack(PHYSICAL, 0x2A, 0xF1);
        assert_eq!(
            NormalFixedAddressing::decode_reception_address(can_id, &[0x10, 0x02, 0x12, 0x34]),
            can_id
        );
    }

    #[test]
    fn encode_transmission_address_only_sets_can_id() {
        let transmission_address = pack(PHYSICAL, 0x2A, 0xF1);
        let mut payload = [0x11, 0x22];
        assert_eq!(
            NormalFixedAddressing::encode_transmission_address(transmission_address, &mut payload),
            transmission_address
        );
        // The payload is not touched by normal fixed addressing.
        assert_eq!(payload, [0x11, 0x22]);
    }

    #[test]
    fn match_accepts_both_addressing_formats() {
        let cut = cut();
        // Physical, any target and source.
        assert!(cut.matches(pack(PHYSICAL, NF_TEST_SA, NF_TEST_TA)));
        // Functional, any target and source.
        assert!(cut.matches(pack(FUNCTIONAL, NORMAL_FIXED_FUNCTIONAL_ADDRESS, NF_TEST_TA)));
        // The wrong addressing format must not match.
        assert!(!cut.matches(pack(0x18DC_0000, NF_TEST_SA, NF_TEST_TA)));
        // Base (11 bit) ids must not match.
        assert!(!cut.matches(0x7F1));
    }

    #[test]
    fn transmission_params_always_uses_physical_addressing() {
        let cut = cut();
        let (codec, pair) = cut
            .transmission_parameters(&TransportAddressPair::new(
                u16::from(NF_TEST_SA),
                u16::from(NF_TEST_TA),
            ))
            .unwrap();
        assert!(core::ptr::eq(codec, &CODEC));
        assert_eq!(
            pair,
            DataLinkAddressPair::new(
                pack(PHYSICAL, NF_TEST_SA, NF_TEST_TA),
                pack(PHYSICAL, NF_TEST_TA, NF_TEST_SA)
            )
        );
        // Transport ids must fit into a single address byte.
        assert!(
            cut.transmission_parameters(&TransportAddressPair::new(0x100, u16::from(NF_TEST_TA)))
                .is_none()
        );
        assert!(
            cut.transmission_parameters(&TransportAddressPair::new(u16::from(NF_TEST_SA), 0x100))
                .is_none()
        );
    }

    #[test]
    fn reception_params_physical_request() {
        let cut = cut();
        let (codec, pair, tx) =
            cut.reception_parameters(pack(PHYSICAL, NF_TEST_SA, NF_TEST_TA)).unwrap();
        assert!(core::ptr::eq(codec, &CODEC));
        assert_eq!(pair, TransportAddressPair::new(u16::from(NF_TEST_TA), u16::from(NF_TEST_SA)));
        assert_eq!(tx, pack(PHYSICAL, NF_TEST_TA, NF_TEST_SA));
    }

    #[test]
    fn reception_params_rejects_unknown_tester() {
        // 0xF7 is not in the allowed-tester list, so an otherwise valid physical request is
        // dropped silently before UDS processing starts.
        assert!(cut().reception_parameters(pack(PHYSICAL, NF_TEST_SA, 0xF7)).is_none());
        // Without a list every tester is accepted.
        let open = NormalFixedAddressingFilter::with_addresses(&FUNCTIONAL_ADDRESSES, &[], &CODEC);
        assert!(open.reception_parameters(pack(PHYSICAL, NF_TEST_SA, 0xF7)).is_some());
    }

    #[test]
    fn reception_params_rejects_physical_to_functional_address() {
        // 0x33 is configured as a functional address, so it must not be accepted as a
        // physical target.
        assert!(cut().reception_parameters(pack(PHYSICAL, 0x33, NF_TEST_TA)).is_none());
    }

    #[test]
    fn reception_params_functional_request() {
        let cut = cut();
        let (codec, pair, tx) =
            cut.reception_parameters(pack(FUNCTIONAL, 0x33, NF_TEST_TA)).unwrap();
        assert!(core::ptr::eq(codec, &CODEC));
        assert_eq!(pair, TransportAddressPair::new(u16::from(NF_TEST_TA), 0x33));
        // The transmission address is reported as invalid, so the receiver rejects any
        // multi-frame request.
        assert_eq!(tx, INVALID_ADDRESS);
    }

    #[test]
    fn reception_params_rejects_functional_to_non_functional_address() {
        // NF_TEST_SA is not configured as a functional address.
        assert!(cut().reception_parameters(pack(FUNCTIONAL, NF_TEST_SA, NF_TEST_TA)).is_none());
    }

    #[test]
    fn reception_params_rejects_other_addressing_formats() {
        assert!(cut().reception_parameters(pack(0x18DC_0000, NF_TEST_SA, NF_TEST_TA)).is_none());
    }

    #[test]
    fn format_data_link_address() {
        let cut = cut();
        let mut output = [0u8; 20];
        assert_eq!(
            cut.format_data_link_address(pack(PHYSICAL, NF_TEST_SA, NF_TEST_TA), &mut output),
            b"0x2a/0xf3"
        );
    }
}
