# OpenBSW in Rust

A port of Eclipse OpenBSW's libraries to Rust, one crate per upstream library under
`libs/bsw`, and of the reference application's UDS modules, on the `main-mss` branch of
this fork. The crates are `#![no_std]`,
allocation-free, and have no external dependencies, so they build for a bare-metal
target and run their tests on the host. They are translated directly from the C++
sources, with the same data structures, algorithms, and observable behavior, so that a
firmware built from them is indistinguishable from the C++ build to an observer outside
the chip: Forkpoint runs both and compares every console line and CAN frame with
`fpt equiv`.

Each crate follows the C++ of this branch (`PORTING.md`, rule 12). The reference
application for the NUCLEO-G474RE on FreeRTOS is built from these crates in this tree
(`reference-app`, below). The Zephyr glue and a demo application live in the `rust/`
tree of
[openbsw-zephyr](https://github.com/misttech/openbsw-zephyr) (branch `main-mss`), which
depends on these crates by relative path: both trees are checked out side by side, as
`west` and Forkpoint's `prebuilt/third_party/` do.

| Crate | Ports | Contents |
|---|---|---|
| `util` | `libs/bsw/util` | printf formatting (`PrintfFormatter`, `StringWriter`, VT100 attributes), byte output streams, the console command tree, the `Logger` facade |
| `timer` | `libs/bsw/timer` | a sorted intrusive list of one-shot and cyclic timeouts over a wrapping 32-bit clock |
| `async` | `libs/bsw/async`, `asyncImpl`, the adaptation's `async/Types.h` | runnables and their intrusive queue, event dispatching, the `Timeout`, critical sections, the platform binding (`Async`), and a scripted `MockAsync` for tests (feature `mock`) |
| `lifecycle` | `libs/bsw/lifecycle` | run levels, components (`ComponentBase` merges the C++ base classes), the `LifecycleManager` with the exact transition order and log lines, listeners |
| `logger` | `libs/bsw/logger`, `loggerIntegration` | the ring of serialized entries (`EntryBuffer`, `BufferedLoggerOutput`), the component table and config, `ConsoleEntryFormatter` producing `<ms>: Core0: <component>: <level>: <message>`, the console output and the composition that drains one entry per run |
| `cpp2can` | `libs/bsw/cpp2can` | `CanFrame` and the `can_id` encoding, the id filters (`BitFieldFilter`, `IntervalFilter`, `MaskFilter`, `StaticBitFieldFilter`) and their merger, the frame and sent-frame listeners, the `CanTransceiver` trait and the `AbstractCanTransceiver` base with the listener lists |
| `runtime` | `libs/bsw/runtime` | run time statistics (`RuntimeStatistics`, `FunctionRuntimeStatistics`), the stack of running contexts and functions, the `RuntimeMonitor` fed by the context-switch hooks, and the `StatisticsWriter` console table |
| `console` | `libs/bsw/asyncConsole`, `stdioConsoleInput` | the `AsyncConsole` command tree with `help`, the sync and async command wrappers, `StdioConsoleInput` with echo, editing and prompt, and the tagged shared `ConsoleOutput` |
| `transport` | `libs/bsw/transport`, `transportRouterSimple` | `TransportMessage` over cells in a borrowed buffer, the listener, processed-listener and provider traits, the `TransportLayer` trait with its `ProvidingListenerHelper`, the tester address lists, and `TransportRouterSimple` with its three large and eight functional buffers and the 1-byte/2-byte address conversion of the application's `TransportConfiguration` |
| `docan` | `libs/bsw/docan` | ISO 15765-2 over classic CAN: the frame codec (`FrameCodec` over the `presets`), the four addressing schemes (normal, extended with an address extension byte, range extended, normal fixed with 29-bit ids) with the filters mapping CAN ids to transport addresses (`NormalAddressingFilter`, `ExtendedAddressingFilter`, `RangeExtendedAddressingFilter`, `NormalFixedAddressingFilter`), `PhysicalCanTransceiver` over a `cpp2can` transceiver for one scheme, the receive and transmit state machines with their timeouts and flow control, pools of fixed slots, and `DoCanTransportLayer` with its config and container |
| `docan-configuration` | `executables/referenceApp/application`: `config/DoCanConfig.h`, `can/DoCanMultiAddressingTransportLayer`, `systems/DoCanSystem` | the referenceApp's four addressing schemes on one CAN bus: the constants and compile-time checks of the configuration, `DoCanMultiAddressingTransportLayer` (the one layer the router sees, sending through the layer of the tester's scheme, with the remapping of the normal fixed functional address 0x33 to 0xDF) and the `DoCanSystem` lifecycle component, built in one `static` over the application's transport system, CAN transceiver, context, lock and clock. The feature `obd-uds-addressing` (default) is `PLATFORM_SUPPORT_OBD_UDS_ADDRESSING` |
| `uds` | `libs/bsw/uds` | ISO 14229 as the reference application builds it: the job tree (`DiagJob`, `JobBase`, the root, `Service`, `Subfunction`, data identifier jobs, `RoutineControlJob`), `IncomingDiagConnection` with its response-pending timers, `PositiveResponse`, `DiagnosisConfiguration` with the connection pool and send queue, `DiagDispatcher` (the transport layer the router hands diagnostics to), the session interface and `DiagnosticSessionControl`, TesterPresent, ReadDataByIdentifier, WriteDataByIdentifier, RoutineControl, CommunicationControl, ECUReset with HardReset, ClearDiagnosticInformation and ReadDTCInformation |
| `uds-configuration` | `executables/referenceApp/udsConfiguration` | the application's diagnostic sessions (with the application-level programming session, feature `programming-session`), the `UdsConfig.h` constants, `UdsLifecycleConnector` and `DummySessionPersistence` |
| `uds-demo-services` | `executables/referenceApp/application/src/uds` | the demo jobs: `DemoDtcManager` with `DemoClearDtc`, `DemoReadDtcInfo` and `DemoControlDtcSetting`, `DemoSecurityAccess`, `DemoRoutine`, `DemoWriteVin`, and `ReadIdentifierPot` |
| `uds-system` | `executables/referenceApp/application/src/systems/UdsSystem.cpp` | `UdsSystem`, the lifecycle component that owns the dispatcher and registers every job in the C++ order (the demo jobs behind feature `demo-services`), generic over the platform lock and handed the application's transport system through the `TransportSystem` trait; its host test runs whole requests through the router and the dispatcher |
| `safe-monitor` | `libs/safety/safeMonitor` | the `Sequence`, `Trigger` and `Value` monitors with their handler, mutex and context parameters |
| `freertos-ffi` | — | hand-written declarations of the shim's `cpp_` functions and of the BSP's C functions, each behind a safe wrapper, and host hooks that stand in for the kernel and the board in tests |
| `async-freertos` | `libs/bsw/asyncFreeRtos` | `TaskContext` (the task loop over task notifications, the idle context), `FreeRtosAdapter` with its interrupt scope and stack usage, `TaskInitializer`, the kernel hooks, `Lock` and `ModifiableLock` over PRIMASK |
| `bsp-stm32` | `platforms/stm32` as the application uses it | the terminal as standard streams, the system timer, the watchdog, the reset, and `FdCanTransceiver` over the platform's `FdCanDevice` |
| `reference-app` | `executables/referenceApp` for `nucleo-g474re-freertos-gcc` | the application (`app.cpp`, `main.cpp`, the runtime, safety, CAN, transport, sysadmin and demo systems, `CanDemoListener`), the `lc`, `stats`, `can` and `logger` commands, the safety supervisor and manager, the shim `freertos_shim.cpp` and the CMake target `app.referenceAppRust` |

Strings are byte slices (`&[u8]`): console input is not guaranteed to be UTF-8, and the
C++ code works on `char const*`.

## Building and testing

```sh
cd rust
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
cargo build --workspace --target thumbv7em-none-eabi --release
cargo build --workspace --target thumbv7em-none-eabihf --release
```

`docan-configuration` follows a platform option: `cargo test --workspace` tests it with
the OBD addressing of the NUCLEO boards, and
`cargo test -p openbsw-docan-configuration --no-default-features` with the example
addressing, which is the one upstream's `test/pyTest/docan` scenarios use.

The last two lines build the crates for a Cortex-M4 without an FPU, the target Zephyr's
`nucleo_g474re` board uses, and with the hard-float ABI the reference application's
platform is built with; `rustup target add` installs them.

## The reference application

`reference-app` is a static library that CMake links with the platform layer, which stays
C and C++: startup code and linker script, clock, UART, FDCAN and watchdog drivers, the
FreeRTOS kernel and its port. The configure preset `nucleo-g474re-freertos-rust-gcc`
adds the target `app.referenceAppRust` to the C++ build, with cargo's target directory
inside the CMake build directory:

```sh
cmake --preset nucleo-g474re-freertos-rust-gcc
cmake --build build/nucleo-g474re-freertos-rust-gcc --config RelWithDebInfo --target app.referenceAppRust
# build/nucleo-g474re-freertos-rust-gcc/rust/reference-app/RelWithDebInfo/app.referenceAppRust.elf
```

It needs the `thumbv7em-none-eabihf` target (the platform builds hard-float) and the
toolchain the C++ build uses. Rust reaches the kernel and the drivers only through
`reference-app/src/freertos_shim.cpp`, which owns the task stacks and the FDCAN device
and forwards plain-scalar calls; `freertos-ffi` declares both sides.

With `-DBUILD_FORKPOINT=ON` the crates are built with their `forkpoint` feature and
report the same assertions as the C++ image, message for message, through the hostcall
window of Forkpoint's virtual MCU (`third_party/forkpoint-sdk`); the ELF then carries
their catalog in `.fpt_catalog`. Without the option the calls compile out.

See `PORTING.md` for how a library is ported and `UNSAFE.md` for the `unsafe` count per
crate.
