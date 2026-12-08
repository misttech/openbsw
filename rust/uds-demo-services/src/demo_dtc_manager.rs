// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The port of `DemoDtcManager.h` and `.cpp`.

use core::cell::Cell;

/// One DTC slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DtcEntry {
    /// 3-byte DTC (e.g. 0x123456).
    pub dtc_number: u32,
    /// The ISO 14229-1 status byte.
    pub status_byte: u8,
    /// Whether the slot holds a DTC.
    pub active: bool,
}

/// Minimal DTC manager for the diagnostic demo. In-memory only (no NvM persistence).
pub struct DemoDtcManager {
    dtcs: [Cell<DtcEntry>; Self::MAX_DTCS],
    dtc_count: Cell<usize>,
    dtc_setting_enabled: Cell<bool>,
}

// SAFETY: the DTC services run on the diagnostic context, the only one that touches the
// manager, as in the C++ application.
unsafe impl Sync for DemoDtcManager {}

impl DemoDtcManager {
    /// How many DTCs the manager holds.
    pub const MAX_DTCS: usize = 16;
    /// ISO 14229-1 DTC status bit testFailed.
    pub const STATUS_TEST_FAILED: u8 = 0x01;
    /// ISO 14229-1 DTC status bit confirmedDTC.
    pub const STATUS_CONFIRMED: u8 = 0x08;
    /// ISO 14229-1 DTC status bit testNotCompletedSinceLastClear.
    pub const STATUS_TEST_NOT_COMPLETE: u8 = 0x10;

    /// A manager without DTCs, with DTC setting on.
    pub const fn new() -> Self {
        Self {
            dtcs: [const { Cell::new(DtcEntry { dtc_number: 0, status_byte: 0, active: false }) };
                Self::MAX_DTCS],
            dtc_count: Cell::new(0),
            dtc_setting_enabled: Cell::new(true),
        }
    }

    /// Record `dtc_number` as failed and confirmed, unless DTC setting is off or no slot is
    /// left.
    pub fn report_fault(&self, dtc_number: u32) {
        if !self.dtc_setting_enabled.get() {
            return;
        }
        if let Some(slot) = self.find_or_create(dtc_number) {
            let mut entry = slot.get();
            entry.status_byte |= Self::STATUS_TEST_FAILED | Self::STATUS_CONFIRMED;
            entry.status_byte &= !Self::STATUS_TEST_NOT_COMPLETE;
            slot.set(entry);
        }
    }

    /// Forget every DTC.
    pub fn clear_all(&self) {
        for slot in &self.dtcs[..self.dtc_count.get()] {
            let mut entry = slot.get();
            entry.status_byte = 0;
            entry.active = false;
            slot.set(entry);
        }
        self.dtc_count.set(0);
    }

    /// Forget every DTC for group 0xFFFFFF, else the one DTC with exactly that number.
    pub fn clear_by_group(&self, group_of_dtc: u32) {
        if group_of_dtc == 0xFF_FFFF {
            self.clear_all();
            return;
        }
        for slot in &self.dtcs[..self.dtc_count.get()] {
            let mut entry = slot.get();
            if entry.active && entry.dtc_number == group_of_dtc {
                entry.status_byte = 0;
                entry.active = false;
                slot.set(entry);
            }
        }
    }

    /// How many DTCs have a status bit of `status_mask` set.
    pub fn count_by_status_mask(&self, status_mask: u8) -> u16 {
        forkpoint::assert_always!(
            self.dtc_count.get() <= Self::MAX_DTCS,
            "uds: the dtc count fits its table"
        );
        self.dtcs[..self.dtc_count.get()]
            .iter()
            .map(Cell::get)
            .filter(|entry| entry.active && entry.status_byte & status_mask != 0)
            .count() as u16
    }

    /// Serialize the DTCs with a status bit of `status_mask` set into `buffer`; returns
    /// how many.
    pub fn dtcs_by_status_mask(&self, status_mask: u8, buffer: &mut [u8]) -> usize {
        self.collect_dtcs(buffer, true, status_mask)
    }

    /// Serialize every DTC into `buffer`; returns how many.
    pub fn supported_dtcs(&self, buffer: &mut [u8]) -> usize {
        self.collect_dtcs(buffer, false, 0)
    }

    /// Record (or not) faults from now on.
    pub fn set_dtc_setting_enabled(&self, enabled: bool) {
        self.dtc_setting_enabled.set(enabled);
    }

    /// Whether faults are recorded.
    pub fn is_dtc_setting_enabled(&self) -> bool {
        self.dtc_setting_enabled.get()
    }

    /// Serializes active DTCs (optionally filtered by status mask) as 4-byte records
    /// (3-byte DTC number + 1 status byte). Returns the number of serialized DTCs.
    fn collect_dtcs(
        &self,
        buffer: &mut [u8],
        filter_by_status_mask: bool,
        status_mask: u8,
    ) -> usize {
        forkpoint::assert_always!(
            self.dtc_count.get() <= Self::MAX_DTCS,
            "uds: the dtc count fits its table"
        );
        let mut count = 0;
        let mut offset = 0;
        for entry in self.dtcs[..self.dtc_count.get()].iter().map(Cell::get) {
            if !entry.active {
                continue;
            }
            if filter_by_status_mask && entry.status_byte & status_mask == 0 {
                continue;
            }
            let Some(record) = buffer.get_mut(offset..offset + 4) else {
                break;
            };
            // DTC high, mid, low bytes + status byte.
            record[..3].copy_from_slice(&entry.dtc_number.to_be_bytes()[1..]);
            record[3] = entry.status_byte;
            offset += 4;
            count += 1;
        }
        count
    }

    fn find_or_create(&self, dtc_number: u32) -> Option<&Cell<DtcEntry>> {
        let mut free_slot = None;
        for slot in &self.dtcs[..self.dtc_count.get()] {
            let entry = slot.get();
            if entry.active && entry.dtc_number == dtc_number {
                return Some(slot);
            }
            // Reuse cleared (inactive) slots so fault/clear cycles don't exhaust the array.
            if !entry.active && free_slot.is_none() {
                free_slot = Some(slot);
            }
        }
        if free_slot.is_none() && self.dtc_count.get() < Self::MAX_DTCS {
            free_slot = Some(&self.dtcs[self.dtc_count.get()]);
            self.dtc_count.set(self.dtc_count.get() + 1);
        }
        if let Some(slot) = free_slot {
            slot.set(DtcEntry { dtc_number, status_byte: 0, active: true });
        }
        free_slot
    }
}

impl Default for DemoDtcManager {
    fn default() -> Self {
        Self::new()
    }
}

// The C++ application has no tests for the manager; these cover each function and the
// slot bookkeeping.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reported_fault_is_failed_and_confirmed() {
        let cut = DemoDtcManager::new();
        assert!(cut.is_dtc_setting_enabled());
        cut.report_fault(0x12_3456);
        cut.report_fault(0x12_3456);
        assert_eq!(cut.count_by_status_mask(0xFF), 1);
        assert_eq!(cut.count_by_status_mask(DemoDtcManager::STATUS_TEST_FAILED), 1);
        assert_eq!(cut.count_by_status_mask(DemoDtcManager::STATUS_TEST_NOT_COMPLETE), 0);
        let mut buffer = [0u8; 8];
        assert_eq!(cut.dtcs_by_status_mask(0x08, &mut buffer), 1);
        assert_eq!(buffer, [0x12, 0x34, 0x56, 0x09, 0, 0, 0, 0]);
        assert_eq!(cut.dtcs_by_status_mask(0x10, &mut buffer), 0);
        assert_eq!(cut.supported_dtcs(&mut buffer), 1);
    }

    #[test]
    fn dtc_setting_off_records_nothing() {
        let cut = DemoDtcManager::new();
        cut.set_dtc_setting_enabled(false);
        cut.report_fault(1);
        assert_eq!(cut.count_by_status_mask(0xFF), 0);
        cut.set_dtc_setting_enabled(true);
        cut.report_fault(1);
        assert_eq!(cut.count_by_status_mask(0xFF), 1);
    }

    #[test]
    fn clearing_by_group_and_reusing_slots() {
        let cut = DemoDtcManager::new();
        cut.report_fault(1);
        cut.report_fault(2);
        cut.report_fault(3);
        cut.clear_by_group(2);
        cut.clear_by_group(7);
        assert_eq!(cut.count_by_status_mask(0xFF), 2);
        // The cleared slot is reused, so the new DTC is serialized second.
        cut.report_fault(4);
        let mut buffer = [0u8; 64];
        assert_eq!(cut.supported_dtcs(&mut buffer), 3);
        assert_eq!(buffer[..12], [0, 0, 1, 9, 0, 0, 4, 9, 0, 0, 3, 9]);
        cut.clear_by_group(0xFF_FFFF);
        assert_eq!(cut.supported_dtcs(&mut buffer), 0);
        assert_eq!(cut.count_by_status_mask(0xFF), 0);
    }

    #[test]
    fn sixteen_slots_and_a_short_buffer() {
        let cut = DemoDtcManager::new();
        for dtc in 0..20 {
            cut.report_fault(dtc);
        }
        assert_eq!(cut.count_by_status_mask(0xFF), 16);
        let mut buffer = [0u8; 64];
        assert_eq!(cut.supported_dtcs(&mut buffer), 16);
        assert_eq!(buffer[60..], [0, 0, 15, 9]);
        // Only whole records that fit are serialized.
        let mut short = [0u8; 10];
        assert_eq!(cut.supported_dtcs(&mut short), 2);
        cut.clear_all();
        assert_eq!(cut.count_by_status_mask(0xFF), 0);
    }
}
