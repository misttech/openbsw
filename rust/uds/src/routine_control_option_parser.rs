// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The lengths and values in a routine's options: the port of
//! `util/RoutineControlOptionParser.h` and `.cpp`.

/// Reads the option record of a RoutineControl request.
pub struct RoutineControlOptionParser;

impl RoutineControlOptionParser {
    /// The length of the logical block number: the high nibble of the format identifier.
    pub const fn logical_block_number_length(length_format_identifier: u8) -> u8 {
        (length_format_identifier & 0xF0) >> 4
    }

    /// The length of the memory address: the high nibble of the format identifier.
    pub const fn memory_address_length(length_format_identifier: u8) -> u8 {
        (length_format_identifier & 0xF0) >> 4
    }

    /// The length of the memory size: the low nibble of the format identifier.
    pub const fn memory_size_length(length_format_identifier: u8) -> u8 {
        length_format_identifier & 0x0F
    }

    /// The big-endian number in the first `length` bytes of `buffer`; zero for a length
    /// other than one to four. Bytes the buffer lacks read as zero.
    pub fn parse_parameter(buffer: &[u8], length: u8) -> u32 {
        if !(1..=4).contains(&length) {
            return 0;
        }
        (0..usize::from(length)).fold(0, |value, index| {
            (value << 8) | u32::from(buffer.get(index).copied().unwrap_or(0))
        })
    }
}

// Ported from RoutineControlOptionParserTest.cpp.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routine_control_option_parser_coverage() {
        assert_eq!(RoutineControlOptionParser::logical_block_number_length(0), 0);
        assert_eq!(RoutineControlOptionParser::memory_address_length(0), 0);
        assert_eq!(RoutineControlOptionParser::memory_size_length(0), 0);
        for length in 1..6 {
            assert_eq!(RoutineControlOptionParser::parse_parameter(&[0; 4], length), 0);
        }
    }

    #[test]
    fn nibbles_and_big_endian_values() {
        assert_eq!(RoutineControlOptionParser::logical_block_number_length(0x42), 4);
        assert_eq!(RoutineControlOptionParser::memory_address_length(0x42), 4);
        assert_eq!(RoutineControlOptionParser::memory_size_length(0x42), 2);
        let buffer = [0x12, 0x34, 0x56, 0x78];
        assert_eq!(RoutineControlOptionParser::parse_parameter(&buffer, 1), 0x12);
        assert_eq!(RoutineControlOptionParser::parse_parameter(&buffer, 2), 0x1234);
        assert_eq!(RoutineControlOptionParser::parse_parameter(&buffer, 3), 0x12_3456);
        assert_eq!(RoutineControlOptionParser::parse_parameter(&buffer, 4), 0x1234_5678);
        assert_eq!(RoutineControlOptionParser::parse_parameter(&buffer, 5), 0);
    }
}
