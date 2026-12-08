// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The single source of truth for all DoCAN addressing configuration on CAN_0, ported from
//! `config/DoCanConfig.h`: re-targeting a deployment (a CAN id, a range, a tester id) is a
//! one-file change. No addressing logic lives here - values and compile-time checks only.

// ===========================================================================
// Tester addresses (transport ids), one per addressing scheme.
//   Normal (NA)             0xF1
//   Range Extended (REA)    0xF2
//   Normal Fixed (NF)       0xF3
//   Extended (EA)           0xF4
// ===========================================================================

/// The tester address of normal addressing.
pub const NORMAL_ADDRESSING_TESTER_ID: u16 = 0xF1;
/// The tester address of range extended addressing.
pub const RANGE_EXTENDED_ADDRESSING_TESTER_ID: u16 = 0xF2;
/// The tester address of normal fixed addressing.
pub const NORMAL_FIXED_ADDRESSING_TESTER_ID: u16 = 0xF3;
/// The tester address of extended addressing.
pub const EXTENDED_ADDRESSING_TESTER_ID: u16 = 0xF4;

/// The UDS functional (broadcast) target address
/// (`TransportConfiguration::FUNCTIONAL_ALL_ISO14229`).
pub const FUNCTIONAL_ALL_ISO14229: u16 = 0x00DF;

/// The standard OBD/UDS functional (group) address legislated by ISO 15765-4 for normal
/// fixed addressing. Unlike the other (table-based) addressing schemes, this wire-level
/// value cannot be freely chosen to already equal [`FUNCTIONAL_ALL_ISO14229`], so incoming
/// functional requests using it need remapping (see
/// [`NormalFixedFunctionalAddressRemapper`](crate::NormalFixedFunctionalAddressRemapper)).
pub const NORMAL_FIXED_FUNCTIONAL_ADDRESS: u8 = 0x33;

/// The application's logical address (`LOGICAL_ADDRESS` of `app/appConfig.h`): 0x0600 with
/// the OBD tester addressing, so off-the-shelf UDS tester tools talk to the board.
#[cfg(feature = "obd-uds-addressing")]
pub const LOGICAL_ADDRESS: u16 = 0x0600;
/// The application's logical address (`LOGICAL_ADDRESS` of `app/appConfig.h`): the original
/// example addressing.
#[cfg(not(feature = "obd-uds-addressing"))]
pub const LOGICAL_ADDRESS: u16 = 0x002A;

/// The ECU / server logical (source) address.
pub const ECU_LOGICAL_ADDRESS: u16 = LOGICAL_ADDRESS;

// ===========================================================================
// Normal Addressing (11-bit) - legislative ISO 15765-4 (OBD).
// Physical request/response for the first ECU plus the legislative OBD
// functional (broadcast) request id, which every OBD-compliant ECU must also
// receive on (and reply to physically via the response id below).
// ===========================================================================

/// The CAN id of physical requests with normal addressing.
pub const NORMAL_ADDRESSING_REQUEST_CAN_ID: u32 = 0x7E0;
/// The CAN id of responses with normal addressing.
pub const NORMAL_ADDRESSING_RESPONSE_CAN_ID: u32 = 0x7E8;
/// The CAN id of functional requests with normal addressing.
pub const NORMAL_ADDRESSING_FUNCTIONAL_CAN_ID: u32 = 0x7DF;

// ===========================================================================
// Extended Addressing (11-bit) - explicit (table-based) ISO 15765-2.
// Fixed single-pair demo defaults, NOT a range/base address - see Range
// Extended Addressing below for the ranged scheme (separate tester ID 0xF2,
// window 0x680-0x77F). Chosen clear of the legislative NA ids above.
// Functional (broadcast) requests use the same request id, with the target
// extension byte set to FUNCTIONAL_ALL_ISO14229 instead of the ECU's own
// address (with EA the CAN id identifies the sender, not phys vs func).
// ===========================================================================

/// The CAN id of requests with extended addressing.
pub const EXTENDED_ADDRESSING_REQUEST_CAN_ID: u32 = 0x600;
/// The CAN id of responses with extended addressing.
pub const EXTENDED_ADDRESSING_RESPONSE_CAN_ID: u32 = 0x601;

// ===========================================================================
// Range Extended Addressing (11-bit) - RangeExtendedAddressingFilter.
// This IS the ranged/base-address scheme (counterpart to the fixed
// single-pair Extended Addressing above) - separate tester ID 0xF2, own
// filter, never overlapping EA's fixed pair or tester ID 0xF4.
// Base CAN id 0x680, arithmetically mapped onto all 256 transport addresses
// 0x00-0xFF, so the range is 0x680-0x77F. Anchored at 0x680 (not 0x700) so it
// ends at 0x77F, staying clear of the legislative NA ids 0x7E0/0x7E8/0x7DF.
// ===========================================================================

/// The first CAN id of the range.
pub const RANGE_EXTENDED_ADDRESSING_BASE_CAN_ID: u32 = 0x680;
/// The transport address the first CAN id maps to.
pub const RANGE_EXTENDED_ADDRESSING_BASE_TRANSPORT_ID: u16 = 0x000;
/// How many CAN ids and transport addresses the range holds.
pub const RANGE_EXTENDED_ADDRESSING_COUNT: u16 = 0x100;
/// The last CAN id of the range.
pub const RANGE_EXTENDED_ADDRESSING_LAST_CAN_ID: u32 =
    RANGE_EXTENDED_ADDRESSING_BASE_CAN_ID + RANGE_EXTENDED_ADDRESSING_COUNT as u32 - 1;

// ===========================================================================
// Startup validation - guarantee the 11-bit CAN-id windows never overlap.
// These fire at compile time, so a bad re-target cannot ship.
// ===========================================================================

/// Whether the ranges `a_min..=a_max` and `b_min..=b_max` share an id.
pub const fn ranges_overlap(a_min: u32, a_max: u32, b_min: u32, b_max: u32) -> bool {
    a_min <= b_max && b_min <= a_max
}

const _: () = {
    assert!(RANGE_EXTENDED_ADDRESSING_COUNT > 0, "Range count must be greater than zero");
    assert!(
        NORMAL_ADDRESSING_TESTER_ID != RANGE_EXTENDED_ADDRESSING_TESTER_ID,
        "Tester IDs must be unique"
    );
    assert!(
        NORMAL_ADDRESSING_TESTER_ID != NORMAL_FIXED_ADDRESSING_TESTER_ID,
        "Tester IDs must be unique"
    );
    assert!(
        NORMAL_ADDRESSING_TESTER_ID != EXTENDED_ADDRESSING_TESTER_ID,
        "Tester IDs must be unique"
    );
    assert!(
        RANGE_EXTENDED_ADDRESSING_TESTER_ID != NORMAL_FIXED_ADDRESSING_TESTER_ID,
        "Tester IDs must be unique"
    );
    assert!(
        RANGE_EXTENDED_ADDRESSING_TESTER_ID != EXTENDED_ADDRESSING_TESTER_ID,
        "Tester IDs must be unique"
    );
    assert!(
        NORMAL_FIXED_ADDRESSING_TESTER_ID != EXTENDED_ADDRESSING_TESTER_ID,
        "Tester IDs must be unique"
    );
    // The Range Extended window must end below the legislative NA ids ...
    assert!(
        RANGE_EXTENDED_ADDRESSING_LAST_CAN_ID < NORMAL_ADDRESSING_FUNCTIONAL_CAN_ID,
        "Range Extended range must end below the legislative NA ids (0x7DF/0x7E0/0x7E8)"
    );
    // ... and must not overlap the explicit Extended Addressing ids.
    assert!(
        !ranges_overlap(
            EXTENDED_ADDRESSING_REQUEST_CAN_ID,
            EXTENDED_ADDRESSING_RESPONSE_CAN_ID,
            RANGE_EXTENDED_ADDRESSING_BASE_CAN_ID,
            RANGE_EXTENDED_ADDRESSING_LAST_CAN_ID,
        ),
        "Extended and Range Extended CAN-id ranges must be disjoint"
    );
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_overlap_when_they_share_an_id() {
        assert!(ranges_overlap(0x600, 0x601, 0x601, 0x700));
        assert!(ranges_overlap(0x600, 0x700, 0x650, 0x651));
        assert!(!ranges_overlap(0x600, 0x601, 0x602, 0x700));
        assert!(!ranges_overlap(0x680, 0x77F, 0x600, 0x601));
    }

    #[test]
    fn the_range_covers_every_transport_address() {
        assert_eq!(RANGE_EXTENDED_ADDRESSING_LAST_CAN_ID, 0x77F);
    }
}
