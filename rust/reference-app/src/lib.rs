// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! OpenBSW's `referenceApp` in Rust, for the NUCLEO-G474RE on FreeRTOS: the port of
//! `executables/referenceApp/application` (`main.cpp`, `app/app.cpp` and the systems), of
//! the console commands, of the safety supervisor, and of the platform's `main.cpp`,
//! CAN system and safety manager.
//!
//! The platform layer stays C and C++ and is linked as it is: startup code, clock setup,
//! UART, the FDCAN device, the watchdog, and the FreeRTOS kernel and port.
//! `freertos_shim.cpp` owns the task stacks and the device and forwards plain-scalar
//! calls; its `main` calls [`rust_main`].
//!
//! The lifecycle manager brings the systems up one run level at a time on their async
//! contexts, which are FreeRTOS tasks: runtime and safety at level 1, CAN at 2, transport
//! at 4, sysadmin at 8 and the demo at 9. The idle task drains the log onto the console
//! and reads the console input.
//!
//! Levels 5 and 7 are where the C++ application adds its DoCAN and UDS systems. They are
//! not part of this crate yet: [`add_docan_components`] and [`add_uds_components`] are
//! the places that add them, and [`TRANSPORT_SYSTEM`], [`CAN_SYSTEM`] and
//! [`CAN_TRANSCEIVER_0`] are what they are constructed with.

#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(any(test, not(target_os = "none")))]
extern crate std;

pub mod can_demo_listener;
pub mod commands;
pub mod config;
pub mod console;
pub mod logger;
pub mod runtime_monitor;
pub mod safety;
pub mod systems;
#[cfg(test)]
mod test_support;

use core::sync::atomic::{AtomicBool, Ordering};

use openbsw_async::{QueueNode, Runnable};
use openbsw_async_freertos::{FreeRtosAdapter, LockType, TaskContext, TaskInitializer};
use openbsw_bsp_stm32::system_timer::system_time_us32;
use openbsw_bsp_stm32::{FdCanTransceiver, Stm32Stdio, software_system_reset};
use openbsw_console::AsyncCommandWrapper;
use openbsw_cpp2can::CanTransceiver;
use openbsw_lifecycle::{LIFECYCLE, LifecycleListener, LifecycleManager, ListenerNode, Transition};
use openbsw_util::command::CommandContext;
use openbsw_util::log_info;
use openbsw_util::stream::Stdio;

use commands::can::CanCommand;
use commands::lifecycle_control::LIFECYCLE_CONTROL_COMMAND;
use commands::statistics::STATISTICS_COMMAND;
use config::{
    ASYNC_BINDING, ASYNC_CONFIG_TASK_COUNT, LOGICAL_ADDRESS, TASK_BACKGROUND, TASK_BSP, TASK_CAN,
    TASK_DEMO, TASK_ETHERNET, TASK_IDLE, TASK_SAFETY, TASK_SYSADMIN, TASK_TIMER, TASK_UDS, busid,
};
use console::ASYNC_CONSOLE;
use logger::LOGGER_COMMAND;
use runtime_monitor::RUNTIME_MONITOR;
use safety::safe_supervisor::SAFE_SUPERVISOR;
use systems::can::CanSystem;
use systems::demo::DemoSystem;
use systems::runtime::RuntimeSystem;
use systems::safety::SafetySystem;
use systems::sysadmin::SysAdminSystem;
use systems::transport::TransportSystem;

/// `MaxNumComponents` of `app.cpp`.
pub const MAX_NUM_COMPONENTS: usize = 16;
/// `MaxNumLevels` of `app.cpp`.
pub const MAX_NUM_LEVELS: usize = 9;
/// `MaxNumComponentsPerLevel` of `app.cpp`.
pub const MAX_NUM_COMPONENTS_PER_LEVEL: usize = MAX_NUM_COMPONENTS;

/// The application's lifecycle manager type.
pub type AppLifecycleManager =
    LifecycleManager<MAX_NUM_COMPONENTS, MAX_NUM_LEVELS, MAX_NUM_COMPONENTS_PER_LEVEL, LockType>;

static CONTEXTS: [TaskContext; ASYNC_CONFIG_TASK_COUNT] = [
    TaskContext::new(&CONTEXTS[0], ASYNC_BINDING),
    TaskContext::new(&CONTEXTS[1], ASYNC_BINDING),
    TaskContext::new(&CONTEXTS[2], ASYNC_BINDING),
    TaskContext::new(&CONTEXTS[3], ASYNC_BINDING),
    TaskContext::new(&CONTEXTS[4], ASYNC_BINDING),
    TaskContext::new(&CONTEXTS[5], ASYNC_BINDING),
    TaskContext::new(&CONTEXTS[6], ASYNC_BINDING),
    TaskContext::new(&CONTEXTS[7], ASYNC_BINDING),
    TaskContext::new(&CONTEXTS[8], ASYNC_BINDING),
];

/// The tasks of `app.cpp`, in the order their objects are constructed. Their stacks, of
/// the sizes `app.cpp` gives them, are in the shim.
static TASKS: [TaskInitializer; ASYNC_CONFIG_TASK_COUNT + 1] = [
    TaskInitializer::new(TASK_TIMER, c"timer"),
    TaskInitializer::new(TASK_IDLE, c"idle"),
    TaskInitializer::new(TASK_UDS, c"uds"),
    TaskInitializer::new(TASK_SYSADMIN, c"sysadmin"),
    TaskInitializer::new(TASK_CAN, c"can"),
    TaskInitializer::new(TASK_ETHERNET, c"ethernet"),
    TaskInitializer::new(TASK_BSP, c"bsp"),
    TaskInitializer::new(TASK_DEMO, c"demo"),
    TaskInitializer::new(TASK_BACKGROUND, c"background"),
    TaskInitializer::new(TASK_SAFETY, c"safety"),
];

/// `AsyncAdapter`: the application's contexts on FreeRTOS.
pub static ASYNC_ADAPTER: FreeRtosAdapter<ASYNC_CONFIG_TASK_COUNT> =
    FreeRtosAdapter::new(&CONTEXTS, &TASKS);

/// The lifecycle manager (`lifecycleManager`).
pub static LIFECYCLE_MANAGER: AppLifecycleManager =
    LifecycleManager::new(TASK_SYSADMIN, &system_time_us32);

static RUNTIME_SYSTEM: RuntimeSystem = RuntimeSystem::new(TASK_BACKGROUND, &STATISTICS_COMMAND);
/// `_asyncCommandWrapperForStatisticsCommand`: `stats` runs on the background context.
static STATISTICS_WRAPPER: AsyncCommandWrapper = AsyncCommandWrapper::new(
    &STATISTICS_WRAPPER,
    &ASYNC_CONSOLE,
    STATISTICS_COMMAND.command(),
    TASK_BACKGROUND,
);
static SAFETY_SYSTEM: SafetySystem = SafetySystem::new(TASK_SAFETY);
static SYS_ADMIN_SYSTEM: SysAdminSystem = SysAdminSystem::new(TASK_SYSADMIN);
/// `_asyncCommandWrapperForLifecycleControlCommand`: `lc` runs on the sysadmin context.
static LIFECYCLE_CONTROL_WRAPPER: AsyncCommandWrapper = AsyncCommandWrapper::new(
    &LIFECYCLE_CONTROL_WRAPPER,
    &ASYNC_CONSOLE,
    &LIFECYCLE_CONTROL_COMMAND,
    TASK_SYSADMIN,
);
/// `asyncCommandWrapper` of `logger.cpp`: `logger` runs on the idle context.
static LOGGER_WRAPPER: AsyncCommandWrapper =
    AsyncCommandWrapper::new(&LOGGER_WRAPPER, &ASYNC_CONSOLE, LOGGER_COMMAND.root(), TASK_IDLE);

/// The transceiver of the CAN bus (the platform CAN system's `_transceiver0`), which a
/// DoCAN system sends and receives through.
pub static CAN_TRANSCEIVER_0: FdCanTransceiver =
    FdCanTransceiver::new(&CAN_TRANSCEIVER_0, TASK_CAN, busid::CAN_0);
/// The platform's CAN system (`platform::canSystem`, `systems::getCanSystem()`).
pub static CAN_SYSTEM: CanSystem = CanSystem::new(TASK_CAN, &CAN_TRANSCEIVER_0);
/// The transport system (`transportSystem`), which the transport layers of the DoCAN and
/// UDS systems are added to.
pub static TRANSPORT_SYSTEM: TransportSystem = TransportSystem::new(&TRANSPORT_SYSTEM, TASK_UDS);

/// `ICanSystem::getCanTransceiver` of the CAN system.
fn can_transceiver(bus_id: u8) -> Option<&'static dyn CanTransceiver> {
    CAN_SYSTEM.can_transceiver(bus_id)
}

fn execute_can_command(context: &mut CommandContext<'_, '_>, idx: u8) {
    CAN_COMMAND.execute_command(context, idx);
}

static DEMO_SYSTEM: DemoSystem =
    DemoSystem::new(TASK_DEMO, &can_transceiver, Some(&CAN_TRANSCEIVER_0));
/// `DemoSystem::_canCommand`.
static CAN_COMMAND: CanCommand = CanCommand::new(&can_transceiver, &execute_can_command);
/// `DemoSystem::_asyncCommandWrapperForCanCommand`: `can` runs on the demo context.
static CAN_COMMAND_WRAPPER: AsyncCommandWrapper = AsyncCommandWrapper::new(
    &CAN_COMMAND_WRAPPER,
    &ASYNC_CONSOLE,
    CAN_COMMAND.command(),
    TASK_DEMO,
);

/// Remembers when level 0 is reached, so the idle handler can reset.
struct LifecycleMonitor {
    is_ready_for_reset: AtomicBool,
    node: ListenerNode,
}

impl LifecycleListener for LifecycleMonitor {
    fn lifecycle_level_reached(&self, level: u8, _transition: Transition) {
        if level == 0 {
            self.is_ready_for_reset.store(true, Ordering::Relaxed);
        }
    }

    fn node(&self) -> &ListenerNode {
        &self.node
    }
}

static LIFECYCLE_MONITOR: LifecycleMonitor =
    LifecycleMonitor { is_ready_for_reset: AtomicBool::new(false), node: ListenerNode::new() };

/// What the idle task does when it has nothing else to do: drain one log entry, read one
/// console byte, and run again, or reset once the lifecycle reached level 0.
struct IdleHandler(QueueNode<dyn Runnable>);

impl IdleHandler {
    fn init(&self) {
        logger::init();

        console::init();
        console::enable();
    }

    fn start(&'static self) {
        openbsw_async::execute(TASK_IDLE, self);
    }

    fn shutdown(&self) -> ! {
        log_info!(LIFECYCLE, b"Lifecycle shutdown complete");
        logger::flush();

        software_system_reset()
    }
}

impl Runnable for IdleHandler {
    fn execute(&self) {
        logger::run();
        console::run();
        if LIFECYCLE_MONITOR.is_ready_for_reset.load(Ordering::Relaxed) {
            self.shutdown();
        } else {
            openbsw_async::execute(TASK_IDLE, &IDLE_HANDLER);
        }
    }

    fn node(&self) -> &QueueNode<dyn Runnable> {
        &self.0
    }
}

static IDLE_HANDLER: IdleHandler = IdleHandler(QueueNode::new());

static STDIO: Stm32Stdio = Stm32Stdio;

/// `etl::print` of a plain string.
fn print(text: &[u8]) {
    for &byte in text {
        STDIO.put_byte(byte);
    }
}

fn static_init() {
    freertos_ffi::uart_init();
    freertos_ffi::uart_wait_for_tx_ready();
}

/// `platform::platformLifecycleAdd`: the platform's components of `level`.
fn platform_lifecycle_add(lifecycle_manager: &'static AppLifecycleManager, level: u8) {
    if level == 2 {
        lifecycle_manager.add_component(b"can", &CAN_SYSTEM, level);
    }
}

/// Run level 5: where the C++ adds its DoCAN system, constructed with the transport
/// system, the CAN system and `TASK_CAN`:
///
/// ```text
/// lifecycleManager.addComponent(
///     "docan", doCanSystem.create(*transportSystem, ::systems::getCanSystem(), TASK_CAN), 5U);
/// ```
///
/// A port of `DoCanSystem` is added here with [`TRANSPORT_SYSTEM`], [`CAN_SYSTEM`] (or
/// [`CAN_TRANSCEIVER_0`]) and [`config::TASK_CAN`]. Until then the level stays empty.
fn add_docan_components(_lifecycle_manager: &'static AppLifecycleManager) {}

/// Run level 7: where the C++ adds its UDS system, constructed with the lifecycle
/// manager, the transport system, `TASK_UDS` and the ECU's logical address:
///
/// ```text
/// lifecycleManager.addComponent(
///     "uds", udsSystem.create(lifecycleManager, *transportSystem, TASK_UDS, LOGICAL_ADDRESS), 7U);
/// ```
///
/// A port of `UdsSystem` is added here with [`LIFECYCLE_MANAGER`], [`TRANSPORT_SYSTEM`],
/// [`config::TASK_UDS`] and [`config::LOGICAL_ADDRESS`]. Until then the level stays
/// empty.
fn add_uds_components(_lifecycle_manager: &'static AppLifecycleManager) {
    let _ = LOGICAL_ADDRESS;
}

/// Add the systems to the lifecycle and start it: the port of `startApp`, which the
/// adapter calls once the async functions can safely be called.
fn start_app() {
    // The C++ wrappers register themselves when the systems that own them are
    // constructed, which is here.
    CAN_TRANSCEIVER_0.register();

    // runlevel 1
    platform_lifecycle_add(&LIFECYCLE_MANAGER, 1);

    ASYNC_CONSOLE.add_command(&STATISTICS_WRAPPER);
    LIFECYCLE_MANAGER.add_component(b"runtime", &RUNTIME_SYSTEM, 1);
    LIFECYCLE_MANAGER.add_component(b"safety", &SAFETY_SYSTEM, 1);

    // runlevel 2
    platform_lifecycle_add(&LIFECYCLE_MANAGER, 2);

    // runlevel 3
    platform_lifecycle_add(&LIFECYCLE_MANAGER, 3);

    // runlevel 4
    LIFECYCLE_MANAGER.add_component(b"transport", &TRANSPORT_SYSTEM, 4);

    // runlevel 5
    add_docan_components(&LIFECYCLE_MANAGER);

    // runlevel 7
    add_uds_components(&LIFECYCLE_MANAGER);

    // runlevel 8
    ASYNC_CONSOLE.add_command(&LIFECYCLE_CONTROL_WRAPPER);
    LIFECYCLE_MANAGER.add_component(b"sysadmin", &SYS_ADMIN_SYSTEM, 8);

    // runlevel 9
    platform_lifecycle_add(&LIFECYCLE_MANAGER, 9);
    ASYNC_CONSOLE.add_command(&CAN_COMMAND_WRAPPER);
    LIFECYCLE_MANAGER.add_component(b"demo", &DEMO_SYSTEM, 9);

    LIFECYCLE_MANAGER.transition_to_level(MAX_NUM_LEVELS as u8);

    RUNTIME_MONITOR.start();
    IDLE_HANDLER.start();
}

/// The application: the port of `app::run`.
fn run() {
    static_init();
    print(b"hello\r\n");

    IDLE_HANDLER.init();

    ASYNC_ADAPTER.run(start_app);
}

/// The port of `app_main`, less the assert function, which is the panic handler here.
fn app_main() {
    // What the C++ does while constructing its static objects.
    LOGGER_COMMAND.init();
    ASYNC_CONSOLE.add_command(&LOGGER_WRAPPER);
    LIFECYCLE_MANAGER.add_lifecycle_listener(&LIFECYCLE_MONITOR);
    runtime_monitor::init();
    // The C++ `BusIdTraits::getName` is a global; the transport crate asks for it.
    openbsw_transport::set_bus_name_resolver(&busid::name);
    openbsw_async::set_binding(&ASYNC_ADAPTER);

    run();
}

/// The firmware's entry point, called by the shim's `main`: the port of the platform's
/// `main`. It returns only if the scheduler does.
#[cfg_attr(target_os = "none", unsafe(no_mangle))]
pub extern "C" fn rust_main() {
    SAFE_SUPERVISOR.init();
    freertos_ffi::static_bsp_init();
    app_main();
}

/// The FDCAN1 interrupt, line 0 (`call_can_isr_RX`); called by the shim.
#[cfg_attr(target_os = "none", unsafe(no_mangle))]
pub extern "C" fn rust_can_isr_rx() {
    CAN_SYSTEM.isr_rx();
}

/// Reports a failed assert and resets the ECU: the port of `etl_assert_function`.
///
/// The C++ prints the return address of the failed `ETL_ASSERT`, which `addr2line`
/// resolves to the call site. A panic has no return address to offer; what is printed is
/// the address of its `Location`, which the ELF's read-only data maps back to the file
/// and line of the panic.
///
/// The reset is explicit rather than left to the watchdog, because the watchdog is
/// serviced from `TASK_SAFETY`, which keeps running when a lower priority task stops.
#[cfg(target_os = "none")]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    use openbsw_util::format::StringWriter;
    use openbsw_util::stream::StdoutStream;

    let address = info.location().map_or(0, |location| core::ptr::from_ref(location).addr());
    StringWriter::new(&mut StdoutStream::new(&STDIO))
        .printf(b"ETL_ASSERT failed at 0x%x\r\n", &[address.into()]);
    software_system_reset()
}
