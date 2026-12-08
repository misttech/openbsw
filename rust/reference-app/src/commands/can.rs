// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The `can` command, ported from `can/console/CanCommand.cpp`: the bus id, and sending a
//! frame typed on the console.

use core::cell::Cell;

use openbsw_cpp2can::{CanFrame, CanTransceiver};
use openbsw_util::command::{CommandContext, CommandInfo, GroupCommand};
use openbsw_util::format::with_shared_writer;

use crate::config::busid;

const CMD_INFO: u8 = 0;
const CMD_SEND: u8 = 1;

static INFO: [CommandInfo; 3] = [
    CommandInfo::new(b"can", b"Can system.", 0),
    CommandInfo::new(b"info", b"print bus info", CMD_INFO),
    CommandInfo::new(
        b"send",
        b"send frame: id data[8]\n\
          \t[send 0x123 1 2 3 4 5 6 7 8] sends to CAN_0 Frame(CanId = 0x123)\n",
        CMD_SEND,
    ),
];

/// The `can` command and the frame it builds.
pub struct CanCommand {
    /// `ICanSystem::getCanTransceiver`.
    can_transceiver: &'static (dyn Fn(u8) -> Option<&'static dyn CanTransceiver> + Sync),
    can_frame: Cell<CanFrame>,
    command: GroupCommand,
}

// SAFETY: the frame is touched only while the command runs, on the one context its
// wrapper runs it on.
unsafe impl Sync for CanCommand {}

impl CanCommand {
    /// A command sending through the transceivers `can_transceiver` returns per bus id,
    /// run through `execute`, a function that calls [`CanCommand::execute_command`] on
    /// the `static` this command becomes.
    pub const fn new(
        can_transceiver: &'static (dyn Fn(u8) -> Option<&'static dyn CanTransceiver> + Sync),
        execute: &'static (dyn Fn(&mut CommandContext<'_, '_>, u8) + Sync),
    ) -> Self {
        Self {
            can_transceiver,
            can_frame: Cell::new(CanFrame::new()),
            command: GroupCommand::new(&INFO, execute),
        }
    }

    /// The command to register with the console.
    pub const fn command(&'static self) -> &'static GroupCommand {
        &self.command
    }

    /// Scan an id and up to eight data bytes and send them as a frame on `CAN_0`; without
    /// an id or without data nothing is sent.
    fn send(&self, context: &mut CommandContext<'_, '_>) {
        if context.has_token() {
            let can_id = context.scan_int_token::<u32>();
            let mut can_frame = self.can_frame.get();
            can_frame.set_id(can_id);
            if context.has_token() {
                let mut length: u8 = 0;
                while length < CanFrame::MAX_FRAME_LENGTH && context.has_token() {
                    can_frame.payload_mut()[usize::from(length)] = context.scan_int_token::<u8>();
                    length += 1;
                }
                can_frame.set_payload_length(length);
                if let Some(can_transceiver) = (self.can_transceiver)(busid::CAN_0) {
                    let _ = can_transceiver.write(&mut can_frame);
                }
            }
            self.can_frame.set(can_frame);
        }
    }

    /// Run subcommand `idx`.
    pub fn execute_command(&self, context: &mut CommandContext<'_, '_>, idx: u8) {
        forkpoint::assert_reachable!("console: the can command runs");
        match idx {
            CMD_INFO => with_shared_writer(context, |writer| {
                writer.printf(b"CanBus : %u\n", &[busid::CAN_0.into()]);
            }),
            CMD_SEND => {
                self.send(context);
                // The C++ holds a SharedStringWriter for every subcommand; `send` writes
                // nothing through it.
                with_shared_writer(context, |_| {});
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::boxed::Box;
    use std::vec::Vec;

    use openbsw_util::command::CommandResult;
    use openbsw_util::stream::{SharedOutputStreamImpl, StringBufferOutputStream};

    use super::*;
    use crate::test_support::RecordingTransceiver;

    fn no_execute(_context: &mut CommandContext<'_, '_>, _idx: u8) {}

    /// A command sending through a recording transceiver on `CAN_0`.
    fn fixture() -> (&'static RecordingTransceiver, &'static CanCommand) {
        let transceiver = RecordingTransceiver::leak();
        let can_transceiver: &'static (dyn Fn(u8) -> Option<&'static dyn CanTransceiver> + Sync) =
            Box::leak(Box::new(move |bus_id: u8| {
                (bus_id == busid::CAN_0).then_some(transceiver as &'static dyn CanTransceiver)
            }));
        (transceiver, Box::leak(Box::new(CanCommand::new(can_transceiver, &no_execute))))
    }

    fn run(cut: &CanCommand, idx: u8, arguments: &[u8]) -> (Vec<u8>, CommandResult) {
        let mut buffer = [0u8; 64];
        let mut stream = StringBufferOutputStream::new(&mut buffer, b"", b"");
        let result = {
            let mut shared = SharedOutputStreamImpl::new(&mut stream);
            let mut context = CommandContext::new(arguments, Some(&mut shared));
            cut.execute_command(&mut context, idx);
            context.result()
        };
        (stream.string().to_vec(), result)
    }

    #[test]
    fn info_prints_the_bus_id() {
        let (_, cut) = fixture();
        assert_eq!(run(cut, CMD_INFO, b""), (b"CanBus : 2\n".to_vec(), CommandResult::Ok));
    }

    #[test]
    fn send_writes_the_frame() {
        let (transceiver, cut) = fixture();
        assert_eq!(run(cut, CMD_SEND, b"0x321 1 2 3"), (Vec::new(), CommandResult::Ok));
        let written = transceiver.written.borrow();
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].id(), 0x321);
        assert_eq!(written[0].payload(), [1, 2, 3]);
    }

    #[test]
    fn send_takes_at_most_eight_bytes() {
        let (transceiver, cut) = fixture();
        let (_, result) = run(cut, CMD_SEND, b"0x123 1 2 3 4 5 6 7 8 9");
        assert_eq!(result, CommandResult::Ok);
        assert_eq!(transceiver.written.borrow()[0].payload(), [1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn send_without_an_id_or_without_data_sends_nothing() {
        let (transceiver, cut) = fixture();
        assert_eq!(run(cut, CMD_SEND, b""), (Vec::new(), CommandResult::Ok));
        assert_eq!(run(cut, CMD_SEND, b"0x321"), (Vec::new(), CommandResult::Ok));
        assert!(transceiver.written.borrow().is_empty());
    }

    #[test]
    fn the_group_describes_its_commands_as_the_cpp_table_does() {
        assert_eq!(INFO[0].id, b"can");
        assert_eq!(INFO[1].id, b"info");
        assert_eq!(INFO[2].id, b"send");
    }
}
