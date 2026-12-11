// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The `lc` command, ported from `lifecycle/console/LifecycleControlCommand.cpp`: reboot
//! and power off through lifecycle level 0, a switch to any level, and the fault
//! provocations, of which only the assert does something.

use openbsw_util::command::{CommandContext, CommandInfo, CommandResult, GroupCommand};

use crate::LIFECYCLE_MANAGER;

const ID_REBOOT: u8 = 0;
const ID_POWEROFF: u8 = 1;
const GO_TO_LEVEL: u8 = 2;
const ID_UDEF: u8 = 3;
const ID_PABT: u8 = 4;
const ID_DABT: u8 = 5;
const ID_ASSERT: u8 = 6;

static INFO: [CommandInfo; 8] = [
    CommandInfo::new(b"lc", b"lifecycle command", 0),
    CommandInfo::new(b"reboot", b"reboot the system", ID_REBOOT),
    CommandInfo::new(b"poweroff", b"poweroff the system", ID_POWEROFF),
    CommandInfo::new(b"level", b"switch to level", GO_TO_LEVEL),
    CommandInfo::new(b"udef", b"forces an undefined instruction exception", ID_UDEF),
    CommandInfo::new(b"pabt", b"forces a prefetch abort exception", ID_PABT),
    CommandInfo::new(b"dabt", b"forces a data abort exception", ID_DABT),
    CommandInfo::new(b"assert", b"forces an assert", ID_ASSERT),
];

/// The `lc` command.
pub static LIFECYCLE_CONTROL_COMMAND: GroupCommand = GroupCommand::new(&INFO, &execute);

fn execute(context: &mut CommandContext<'_, '_>, idx: u8) {
    execute_command(context, idx, LIFECYCLE_MANAGER.level_count(), &|level| {
        LIFECYCLE_MANAGER.transition_to_level(level);
    });
}

/// `LifecycleControlCommand::executeCommand`, over what it needs of the lifecycle
/// manager: its level count and `transitionToLevel`.
fn execute_command(
    context: &mut CommandContext<'_, '_>,
    idx: u8,
    level_count: u8,
    transition_to_level: &dyn Fn(u8),
) {
    forkpoint::assert_reachable!("console: the lc command runs");
    match idx {
        ID_REBOOT | ID_POWEROFF => transition_to_level(0),
        GO_TO_LEVEL => {
            let level = context.scan_int_token::<u8>();
            if context.check(level <= level_count, CommandResult::BadValue) && context.check_eol() {
                transition_to_level(level);
            }
        }
        ID_UDEF | ID_PABT | ID_DABT => {}
        // ETL_ASSERT_FAIL in C++: the panic handler reports it and resets.
        ID_ASSERT => panic!("requested assert"),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use core::cell::RefCell;
    use std::vec::Vec;

    use super::*;

    /// Run subcommand `idx` on `arguments` with 9 levels; returns the levels switched to
    /// and the result.
    fn run(idx: u8, arguments: &[u8]) -> (Vec<u8>, CommandResult) {
        let levels = RefCell::new(Vec::new());
        let mut context = CommandContext::new(arguments, None);
        execute_command(&mut context, idx, 9, &|level| levels.borrow_mut().push(level));
        (levels.into_inner(), context.result())
    }

    #[test]
    fn reboot_and_poweroff_go_to_level_zero() {
        assert_eq!(run(ID_REBOOT, b""), ([0].to_vec(), CommandResult::Ok));
        assert_eq!(run(ID_POWEROFF, b""), ([0].to_vec(), CommandResult::Ok));
    }

    #[test]
    fn level_switches_to_an_existing_level() {
        assert_eq!(run(GO_TO_LEVEL, b"5"), ([5].to_vec(), CommandResult::Ok));
        assert_eq!(run(GO_TO_LEVEL, b"9"), ([9].to_vec(), CommandResult::Ok));
        assert_eq!(run(GO_TO_LEVEL, b"0"), ([0].to_vec(), CommandResult::Ok));
    }

    #[test]
    fn level_rejects_a_level_past_the_last_one() {
        assert_eq!(run(GO_TO_LEVEL, b"10"), (Vec::new(), CommandResult::BadValue));
    }

    #[test]
    fn level_rejects_a_missing_level_and_a_trailing_token() {
        assert_eq!(run(GO_TO_LEVEL, b"").0, Vec::new());
        assert_ne!(run(GO_TO_LEVEL, b"").1, CommandResult::Ok);
        assert_eq!(run(GO_TO_LEVEL, b"5 6"), (Vec::new(), CommandResult::UnexpectedToken));
    }

    #[test]
    fn the_exception_commands_do_nothing() {
        for idx in [ID_UDEF, ID_PABT, ID_DABT, 42] {
            assert_eq!(run(idx, b""), (Vec::new(), CommandResult::Ok));
        }
    }

    #[test]
    #[should_panic(expected = "requested assert")]
    fn assert_panics() {
        run(ID_ASSERT, b"");
    }

    #[test]
    fn the_group_lists_its_commands_in_the_order_of_the_cpp_table() {
        let ids: Vec<&[u8]> = INFO.iter().map(|info| info.id).collect();
        assert_eq!(
            ids,
            [&b"lc"[..], b"reboot", b"poweroff", b"level", b"udef", b"pabt", b"dabt", b"assert"]
        );
    }
}
