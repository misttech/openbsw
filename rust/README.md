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

Each crate follows the C++ of this branch (`PORTING.md`, rule 12). The Zephyr glue and
a demo application live in the `rust/` tree of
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
| `docan` | `libs/bsw/docan` | ISO 15765-2 over classic CAN with normal addressing: the frame codec (`FrameCodec` over the `presets`), the `NormalAddressingFilter` mapping CAN ids to transport addresses, `PhysicalCanTransceiver` over a `cpp2can` transceiver, the receive and transmit state machines with their timeouts and flow control, pools of fixed slots, and `DoCanTransportLayer` with its config and container |
| `uds` | `libs/bsw/uds` | ISO 14229 as the reference application builds it: the job tree (`DiagJob`, `JobBase`, the root, `Service`, `Subfunction`, data identifier jobs, `RoutineControlJob`), `IncomingDiagConnection` with its response-pending timers, `PositiveResponse`, `DiagnosisConfiguration` with the connection pool and send queue, `DiagDispatcher` (the transport layer the router hands diagnostics to), the session interface and `DiagnosticSessionControl`, TesterPresent, ReadDataByIdentifier, WriteDataByIdentifier, RoutineControl, CommunicationControl, ECUReset with HardReset, ClearDiagnosticInformation and ReadDTCInformation |
| `uds-configuration` | `executables/referenceApp/udsConfiguration` | the application's diagnostic sessions (with the application-level programming session, feature `programming-session`), the `UdsConfig.h` constants, `UdsLifecycleConnector` and `DummySessionPersistence` |
| `uds-demo-services` | `executables/referenceApp/application/src/uds` | the demo jobs: `DemoDtcManager` with `DemoClearDtc`, `DemoReadDtcInfo` and `DemoControlDtcSetting`, `DemoSecurityAccess`, `DemoRoutine`, `DemoWriteVin`, and `ReadIdentifierPot` |
| `uds-system` | `executables/referenceApp/application/src/systems/UdsSystem.cpp` | `UdsSystem`, the lifecycle component that owns the dispatcher and registers every job in the C++ order (the demo jobs behind feature `demo-services`), generic over the platform lock and handed the application's transport system through the `TransportSystem` trait; its host test runs whole requests through the router and the dispatcher |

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

The last two lines build the crates for a Cortex-M4 without an FPU, the target Zephyr's
`nucleo_g474re` board uses, and with the hard-float ABI the reference application's
platform is built with; `rustup target add` installs them.

See `PORTING.md` for how a library is ported and `UNSAFE.md` for the `unsafe` count per
crate.
