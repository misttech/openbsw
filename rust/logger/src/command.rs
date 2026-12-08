// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The `logger` console command, ported from `logger/DefaultLoggerCommand.h` and
//! `DefaultLoggerCommand.cpp`.

use openbsw_util::command::{
    Command, CommandContext, CommandNode, CommandResult, ExecuteResult, HelpCallback, ParentCommand,
};
use openbsw_util::format::{Arg, with_shared_writer};
use openbsw_util::stream::SharedOutputStream;

use crate::config::ComponentConfig;

const LEVEL_ID: &[u8] = b"level";
const LEVEL_DESCRIPTION: &[u8] = b"get/set levels. Usage: logger level [<component>] [<new_level>]";

/// The `level` subcommand: the C++ `SimpleCommand` bound to
/// `DefaultLoggerCommand::levelCommand`.
struct LevelCommand<const N: usize> {
    component_config: &'static ComponentConfig<N>,
    node: CommandNode,
}

impl<const N: usize> LevelCommand<N> {
    /// Print or set levels: no argument lists every component, a component prints its
    /// level, a component and a level sets it, and a level alone sets every component.
    fn level_command(&self, context: &mut CommandContext<'_, '_>) {
        forkpoint::assert_reachable!("console: the logger command runs");
        let config = self.component_config;
        if context.has_token() {
            let id = context.scan_identifier_token();
            let component_info = config.component_info_by_name(id);
            if component_info.is_valid() {
                if context.has_token() {
                    let level_info = config.level_info_by_name(context.scan_identifier_token());
                    if context.check(level_info.is_valid(), CommandResult::BadValue)
                        && context.check_eol()
                    {
                        config.set_level(component_info.index(), level_info.level());
                        config.write_levels();
                    }
                } else {
                    let level_info = config.level_info(config.level(component_info.index()));
                    with_shared_writer(context, |writer| {
                        writer.printf(b"%s\n", &[Arg::Str(Some(level_info.name().string()))]);
                    });
                }
            } else {
                let level_info = config.level_info_by_name(id);
                if context.check(level_info.is_valid(), CommandResult::BadValue)
                    && context.check_eol()
                {
                    for idx in 0..config.mapping_size() {
                        config.set_level(idx, level_info.level());
                    }
                    config.write_levels();
                }
            }
        } else {
            with_shared_writer(context, |writer| {
                writer.printf(b"%-15s Level\n", &[Arg::Str(Some(b"Component"))]);
                for idx in 0..config.mapping_size() {
                    writer.printf(
                        b"%-15s %s\n",
                        &[
                            Arg::Str(Some(config.component_info(idx).name().string())),
                            Arg::Str(Some(config.level_info(config.level(idx)).name().string())),
                        ],
                    );
                }
            });
        }
    }

    /// This command as the `'static` object it must be to sit in a command tree.
    fn as_static(&self) -> &'static dyn Command {
        // SAFETY: commands are `static` items (the tree links them for the program's
        // lifetime), so extending the borrow to `'static` names the same object.
        unsafe { core::mem::transmute::<&dyn Command, &'static dyn Command>(self) }
    }
}

impl<const N: usize> Command for LevelCommand<N> {
    fn id(&self) -> &[u8] {
        LEVEL_ID
    }

    fn execute<'a>(
        &self,
        arguments: &'a [u8],
        shared: Option<&mut dyn SharedOutputStream>,
    ) -> ExecuteResult<'a> {
        if let Some(shared) = shared {
            let mut context = CommandContext::new(arguments, Some(shared));
            self.level_command(&mut context);
            return ExecuteResult::new(context.result(), context.suffix(), Some(self.as_static()));
        }
        ExecuteResult::new(CommandResult::Ok, arguments, Some(self.as_static()))
    }

    fn help(&self, callback: &mut dyn HelpCallback) {
        callback.start_command(LEVEL_ID, Some(LEVEL_DESCRIPTION), true);
    }

    fn node(&self) -> &CommandNode {
        &self.node
    }
}

/// The `logger` command with its `level` subcommand: the port of `DefaultLoggerCommand`.
pub struct DefaultLoggerCommand<const N: usize> {
    level_command: LevelCommand<N>,
    root: ParentCommand,
}

impl<const N: usize> DefaultLoggerCommand<N> {
    /// A command reading and changing the levels of `component_config`.
    pub const fn new(component_config: &'static ComponentConfig<N>) -> Self {
        Self {
            level_command: LevelCommand { component_config, node: CommandNode::new() },
            root: ParentCommand::new(b"logger", b"logger settings"),
        }
    }

    /// Add the `level` subcommand to the root, as the C++ constructor does. Call once,
    /// during startup.
    pub fn init(&'static self) {
        self.root.add_command(&self.level_command);
    }

    /// The `logger` command, to register with a console.
    pub const fn root(&self) -> &ParentCommand {
        &self.root
    }
}

// Ported from logger/test/src/logger/DefaultLoggerCommandTest.cpp.
#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard, Once};
    use std::vec::Vec;

    use openbsw_util::format::{Color, StringAttributes};
    use openbsw_util::logger::{Level, LevelInfo, LoggerComponent};
    use openbsw_util::stream::{SharedOutputStreamImpl, StringBufferOutputStream};

    use super::*;
    use crate::mapping::{ComponentMapping, MappingInfo};

    static CONF1: LoggerComponent = LoggerComponent::new();
    static CONF2: LoggerComponent = LoggerComponent::new();
    static CONF3: LoggerComponent = LoggerComponent::new();
    const PLAIN: StringAttributes = StringAttributes::color(Color::DefaultColor);
    static INFOS: [MappingInfo; 3] = [
        MappingInfo::new(Level::Info, &CONF1, b"_CONF1", PLAIN),
        MappingInfo::new(Level::Debug, &CONF2, b"_CONF2", PLAIN),
        MappingInfo::new(Level::None, &CONF3, b"_CONF3", PLAIN),
    ];
    static MAPPING: ComponentMapping<3> =
        ComponentMapping::new(&INFOS, LevelInfo::default_table(), Some(&CONF1));
    static CONFIG: ComponentConfig<3> = ComponentConfig::new(&MAPPING);
    static CUT: DefaultLoggerCommand<3> = DefaultLoggerCommand::new(&CONFIG);
    /// The tests share the mapping's levels, so they run one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());
    static INIT: Once = Once::new();

    /// The fixture: the mapping applied with its initial levels.
    fn fixture() -> MutexGuard<'static, ()> {
        let guard = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        INIT.call_once(|| CUT.init());
        MAPPING.apply_mapping();
        CONFIG.set_level(CONF1.index(), Level::Info);
        CONFIG.set_level(CONF2.index(), Level::Debug);
        CONFIG.set_level(CONF3.index(), Level::None);
        guard
    }

    fn run(arguments: &[u8]) -> (Vec<u8>, bool, CommandResult, Vec<u8>) {
        let mut buffer = [0u8; 100];
        let mut stream = StringBufferOutputStream::new(&mut buffer, b"", b"");
        let (valid, result, suffix) = {
            let mut shared = SharedOutputStreamImpl::new(&mut stream);
            let result = CUT.root().execute(arguments, Some(&mut shared));
            (result.is_valid(), result.result(), result.suffix().to_vec())
        };
        (stream.string().to_vec(), valid, result, suffix)
    }

    #[test]
    fn read_levels_all_components() {
        let _fixture = fixture();
        let (output, valid, result, suffix) = run(b"level");
        assert!(valid);
        assert_eq!(result, CommandResult::Ok);
        assert_eq!(suffix, b"");
        assert_eq!(
            output,
            b"Component       Level\n\
              _CONF1          INFO\n\
              _CONF2          DEBUG\n\
              _CONF3          NONE\n"
        );
    }

    #[test]
    fn read_level_single_component() {
        let _fixture = fixture();
        let (output, valid, result, suffix) = run(b"level _conf2");
        assert!(valid);
        assert_eq!(result, CommandResult::Ok);
        assert_eq!(suffix, b"");
        assert_eq!(output, b"DEBUG\n");
    }

    #[test]
    fn set_level_single_component() {
        let _fixture = fixture();
        let (output, valid, result, suffix) = run(b"level _conf2 warn");
        assert!(valid);
        assert_eq!(result, CommandResult::Ok);
        assert_eq!(suffix, b"");
        assert_eq!(output, b"");
        assert_eq!(CONFIG.level(CONF1.index()), Level::Info);
        assert_eq!(CONFIG.level(CONF2.index()), Level::Warn);
        assert_eq!(CONFIG.level(CONF3.index()), Level::None);
    }

    #[test]
    fn set_level_all_components() {
        let _fixture = fixture();
        run(b"level _conf2 warn");
        let (output, valid, result, suffix) = run(b"level error");
        assert!(valid);
        assert_eq!(result, CommandResult::Ok);
        assert_eq!(suffix, b"");
        assert_eq!(output, b"");
        assert_eq!(CONFIG.level(CONF1.index()), Level::Error);
        assert_eq!(CONFIG.level(CONF2.index()), Level::Error);
        assert_eq!(CONFIG.level(CONF3.index()), Level::Error);
    }

    #[test]
    fn read_level_unknown_component() {
        let _fixture = fixture();
        let (_, valid, result, suffix) = run(b"level test");
        assert!(!valid);
        assert_eq!(result, CommandResult::BadValue);
        assert_eq!(suffix, b"test");
    }

    #[test]
    fn set_level_unexpected_parameter() {
        let _fixture = fixture();
        let (_, valid, result, suffix) = run(b"level warn test");
        assert!(!valid);
        assert_eq!(result, CommandResult::UnexpectedToken);
        assert_eq!(suffix, b"test");
    }

    #[test]
    fn set_level_invalid_value() {
        let _fixture = fixture();
        let (_, valid, result, suffix) = run(b"level _conf2 test");
        assert!(!valid);
        assert_eq!(result, CommandResult::BadValue);
        assert_eq!(suffix, b"test");
    }

    #[test]
    fn set_level_for_component_unexpected_parameter() {
        let _fixture = fixture();
        let (_, valid, result, suffix) = run(b"level _conf2 warn test");
        assert!(!valid);
        assert_eq!(result, CommandResult::UnexpectedToken);
        assert_eq!(suffix, b"test");
    }
}
