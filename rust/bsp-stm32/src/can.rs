// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The CAN transceiver of the STM32 FDCAN peripheral, ported from
//! `can/transceiver/fdcan/FdCanTransceiver.h` and `FdCanTransceiver.cpp`.
//!
//! It wraps the platform's `FdCanDevice`, which stays C++ and lives in the shim: the
//! device drains the hardware FIFO into its own queue in the receive interrupt, and
//! [`FdCanTransceiver::receive_task`] hands those frames to the listeners on the
//! transceiver's context. A frame written without a listener is fire-and-forget; frames
//! written with a listener wait in a short queue and go out one at a time, the transmit
//! interrupt deferring to the context, which tells the listener and sends the next one.
//! A 10 ms cyclic runnable polls the device for bus-off.
//!
//! The C++ transceiver constructs its device from a configuration. Here the shim owns
//! the one device of the board (FDCAN1), so there is one transceiver.

use core::cell::Cell;

use openbsw_async::{ContextType, QueueNode, Runnable, TimeUnit, Timeout};
use openbsw_async_freertos::LockType;
use openbsw_cpp2can::{
    AbstractCanTransceiver, CanFrame, CanFrameListener, CanFrameSentListener, CanTransceiver,
    CanTransceiverStateListener, ErrorCode, FilteredCanFrameSentListener, State, TransceiverState,
};
use openbsw_util::cell::RacyCell;

use crate::system_timer::system_time_us32;

/// Maximum number of FDCAN instances (FDCAN1/FDCAN2/FDCAN3) addressable by bus id.
pub const NUMBER_OF_TRANSCEIVERS: usize = 3;
/// Depth of the hardware TX path (3-element FDCAN TX FIFO). Also sizes the software job
/// queue: one pending listener job per hardware slot.
const TX_HW_FIFO_DEPTH: u32 = 3;
const TX_QUEUE_CAPACITY: usize = TX_HW_FIFO_DEPTH as usize;
/// How often the device is polled for bus-off, in milliseconds.
const CYCLIC_TASK_PERIOD_MS: u32 = 10;

/// `fpTransceivers`: the transceivers by bus id, for the interrupt handlers.
static TRANSCEIVERS: RacyCell<[Option<&'static FdCanTransceiver>; NUMBER_OF_TRANSCEIVERS]> =
    RacyCell::new([None; NUMBER_OF_TRANSCEIVERS]);
/// The transceiver the shim's device reports its sent frames to.
static DEVICE_OWNER: RacyCell<Option<&'static FdCanTransceiver>> = RacyCell::new(None);

fn transceiver(index: usize) -> Option<&'static FdCanTransceiver> {
    // SAFETY: `register` writes during single-threaded startup; afterwards only reads.
    unsafe { TRANSCEIVERS.get() }.get(index).copied().flatten()
}

/// The device sent a frame that was written with a listener; called by the shim from the
/// transmit interrupt (the C++ device's `frameSentCallback` delegate).
#[unsafe(no_mangle)]
pub extern "C" fn rust_fdcan_frame_sent() {
    // SAFETY: `register` writes during single-threaded startup; afterwards only reads.
    if let Some(owner) = *unsafe { DEVICE_OWNER.get() } {
        owner.can_frame_sent_callback();
    }
}

/// TX job queued for async callback.
#[derive(Clone, Copy)]
struct TxJobWithCallback {
    listener: &'static dyn CanFrameSentListener,
    frame: CanFrame,
}

/// The frames sent with a listener (`etl::deque<TxJobWithCallback, 3>`).
struct TxQueue {
    jobs: [Cell<Option<TxJobWithCallback>>; TX_QUEUE_CAPACITY],
    head: Cell<usize>,
    len: Cell<usize>,
}

impl TxQueue {
    const fn new() -> Self {
        Self {
            jobs: [const { Cell::new(None) }; TX_QUEUE_CAPACITY],
            head: Cell::new(0),
            len: Cell::new(0),
        }
    }

    fn is_empty(&self) -> bool {
        self.len.get() == 0
    }

    fn is_full(&self) -> bool {
        self.len.get() == TX_QUEUE_CAPACITY
    }

    fn push_back(&self, job: TxJobWithCallback) {
        let index = (self.head.get() + self.len.get()) % TX_QUEUE_CAPACITY;
        self.jobs[index].set(Some(job));
        self.len.set(self.len.get() + 1);
    }

    fn front(&self) -> Option<TxJobWithCallback> {
        self.jobs[self.head.get()].get()
    }

    fn pop_front(&self) {
        self.jobs[self.head.get()].set(None);
        self.head.set((self.head.get() + 1) % TX_QUEUE_CAPACITY);
        self.len.set(self.len.get() - 1);
    }

    fn clear(&self) {
        for job in &self.jobs {
            job.set(None);
        }
        self.head.set(0);
        self.len.set(0);
    }
}

/// One of the transceiver's `async::Function` members.
struct Call {
    owner: &'static FdCanTransceiver,
    function: fn(&'static FdCanTransceiver),
    node: QueueNode<dyn Runnable>,
}

impl Runnable for Call {
    fn execute(&self) {
        (self.function)(self.owner);
    }

    fn node(&self) -> &QueueNode<dyn Runnable> {
        &self.node
    }
}

/// CAN transceiver for the STM32 FDCAN peripheral, in classic CAN mode.
pub struct FdCanTransceiver {
    base: AbstractCanTransceiver<LockType>,
    context: ContextType,
    cyclic_timeout: Timeout,
    cyclic_task_runner: Call,
    can_frame_sent: Call,
    tx_queue: TxQueue,
    overrun_count: Cell<u32>,
    muted: Cell<bool>,
}

// SAFETY: the queue, the counter and the state are changed on the transceiver's own
// context; the interrupt handlers only reach the device and the async binding. This is
// the sharing the C++ transceiver has.
unsafe impl Sync for FdCanTransceiver {}

impl FdCanTransceiver {
    /// A closed transceiver whose tasks run on `context`, on bus `bus_id`. `this` is the
    /// transceiver's own `'static` address, which its runnables keep (the C++ members take
    /// `*this`).
    pub const fn new(this: &'static FdCanTransceiver, context: ContextType, bus_id: u8) -> Self {
        Self {
            base: AbstractCanTransceiver::new(bus_id, &system_time_us32),
            context,
            cyclic_timeout: Timeout::new(),
            cyclic_task_runner: Call {
                owner: this,
                function: Self::cyclic_task,
                node: QueueNode::new(),
            },
            can_frame_sent: Call {
                owner: this,
                function: Self::can_frame_sent_async_callback,
                node: QueueNode::new(),
            },
            tx_queue: TxQueue::new(),
            overrun_count: Cell::new(0),
            muted: Cell::new(false),
        }
    }

    /// Make the transceiver reachable for the interrupt handlers by its bus id, as the
    /// C++ constructor does, and the receiver of the device's sent-frame callback. Call
    /// during startup, where the C++ application constructs its CAN system.
    pub fn register(&'static self) {
        let bus_id = usize::from(self.base.bus_id());
        // SAFETY: called during single-threaded startup, before the interrupts are enabled.
        unsafe {
            let mut transceivers = *TRANSCEIVERS.get();
            if let Some(slot) = transceivers.get_mut(bus_id) {
                *slot = Some(self);
            }
            TRANSCEIVERS.set(transceivers);
            DEVICE_OWNER.set(Some(self));
        }
    }

    /// Number of TX frames dropped due to HW queue full or TX listener queue full.
    pub fn overrun_count(&self) -> u32 {
        self.overrun_count.get()
    }

    /// Drain the hardware FIFO of transceiver `transceiver_index` into the device's
    /// queue; returns the number of frames stored. Interrupt context.
    pub fn receive_interrupt(transceiver_index: usize) -> u8 {
        if transceiver(transceiver_index).is_some() {
            // Accept all frames at ISR level. Per-listener filtering happens in
            // notify_listeners() during receive_task().
            return freertos_ffi::fdcan_receive_isr();
        }
        0
    }

    /// Handle the transmit-complete interrupt of transceiver `transceiver_index`.
    pub fn transmit_interrupt(transceiver_index: usize) {
        if transceiver(transceiver_index).is_some() {
            // The device's transmitISR() disables TCE, clears TC, and invokes the callback
            // delegate (bound to can_frame_sent_callback).
            freertos_ffi::fdcan_transmit_isr();
        }
    }

    /// Mask the receive interrupt of transceiver `transceiver_index`.
    pub fn disable_rx_interrupt(transceiver_index: usize) {
        if transceiver(transceiver_index).is_some() {
            freertos_ffi::fdcan_disable_rx_interrupt();
        }
    }

    /// Unmask the receive interrupt of transceiver `transceiver_index`.
    pub fn enable_rx_interrupt(transceiver_index: usize) {
        if transceiver(transceiver_index).is_some() {
            freertos_ffi::fdcan_enable_rx_interrupt();
        }
    }

    /// Process a completed transmission of transceiver `transceiver_index` if one is
    /// pending. Task context.
    pub fn poll_tx_callback(transceiver_index: usize) {
        if let Some(transceiver) = transceiver(transceiver_index)
            && !transceiver.tx_queue.is_empty()
        {
            transceiver.can_frame_sent_async_callback();
        }
    }

    /// Poll the device: bus-off mutes an open transceiver, recovery opens it again unless
    /// it was muted on request.
    pub fn cyclic_task(&'static self) {
        if freertos_ffi::fdcan_is_bus_off() {
            if self.base.state() == State::Open {
                self.base.set_state(State::Muted);
            }
        } else if self.base.state() == State::Muted && !self.muted.get() {
            self.base.set_state(State::Open);
        }
    }

    /// Hand the frames the device queued to the listeners.
    pub fn receive_task(&self) {
        let count = freertos_ffi::fdcan_rx_count();
        for index in 0..count {
            let received = freertos_ffi::fdcan_rx_frame(index);
            let length = usize::from(received.length).min(received.data.len());
            self.base
                .notify_listeners(&CanFrame::from_payload(received.id, &received.data[..length]));
        }
        freertos_ffi::fdcan_clear_rx_queue();
        // Re-enable RX FIFO interrupt after draining software queue
        freertos_ffi::fdcan_enable_rx_interrupt();
    }

    /// Called from TX ISR - defers to task context via async::execute.
    fn can_frame_sent_callback(&'static self) {
        openbsw_async::execute(self.context, &self.can_frame_sent);
    }

    /// Runs in task context - pops TX queue, calls listener, sends next frame.
    fn can_frame_sent_async_callback(&'static self) {
        let Some(job) = self.tx_queue.front() else {
            return;
        };
        let mut send_again = false;
        self.tx_queue.pop_front();
        if !self.tx_queue.is_empty() {
            // Send again only if same precondition as for write() is satisfied.
            if matches!(self.base.state(), State::Open | State::Initialized) {
                send_again = true;
            } else {
                self.tx_queue.clear();
            }
        }
        let mut frame = job.frame;
        job.listener.can_frame_sent(&frame);
        self.base.notify_sent_listeners(&mut frame);

        if send_again && let Some(next) = self.tx_queue.front() {
            // Transmit next queued frame with TX-complete interrupt enabled.
            if !freertos_ffi::fdcan_transmit(next.frame.id(), next.frame.payload(), true) {
                self.tx_queue.clear();
            }
        }
    }

    fn this(&self) -> &'static FdCanTransceiver {
        self.cyclic_task_runner.owner
    }
}

impl CanTransceiver for FdCanTransceiver {
    fn init(&self) -> ErrorCode {
        if self.base.state() != State::Closed {
            return ErrorCode::IllegalState;
        }
        if !freertos_ffi::fdcan_init() {
            return ErrorCode::InitFailed;
        }
        self.base.set_state(State::Initialized);
        ErrorCode::Ok
    }

    fn shutdown(&self) {
        let _ = self.close();
    }

    fn open_with(&self, _frame: &CanFrame) -> ErrorCode {
        self.open()
    }

    fn open(&self) -> ErrorCode {
        let state = self.base.state();
        if state != State::Initialized && state != State::Closed {
            return ErrorCode::IllegalState;
        }
        if state == State::Closed && !freertos_ffi::fdcan_init() {
            return ErrorCode::InitFailed;
        }
        if !freertos_ffi::fdcan_start() {
            return ErrorCode::IllegalState;
        }
        self.base.set_state(State::Open);
        self.muted.set(false);

        // Auto-schedule bus-off polling.
        let this = self.this();
        openbsw_async::schedule_at_fixed_rate(
            self.context,
            &this.cyclic_task_runner,
            &this.cyclic_timeout,
            CYCLIC_TASK_PERIOD_MS,
            TimeUnit::Milliseconds,
        );
        ErrorCode::Ok
    }

    fn close(&self) -> ErrorCode {
        if self.base.state() == State::Closed {
            return ErrorCode::Ok;
        }
        self.this().cyclic_timeout.cancel();
        freertos_ffi::fdcan_stop();
        self.base.set_state(State::Closed);
        ErrorCode::Ok
    }

    fn mute(&self) -> ErrorCode {
        if self.base.state() != State::Open {
            return ErrorCode::IllegalState;
        }
        self.muted.set(true);
        self.base.set_state(State::Muted);
        ErrorCode::Ok
    }

    fn unmute(&self) -> ErrorCode {
        if self.base.state() != State::Muted {
            return ErrorCode::IllegalState;
        }
        self.muted.set(false);
        self.base.set_state(State::Open);
        ErrorCode::Ok
    }

    fn state(&self) -> State {
        self.base.state()
    }

    fn baudrate(&self) -> u32 {
        freertos_ffi::fdcan_baudrate()
    }

    /// Time for the hardware TX FIFO to drain: `TX_HW_FIFO_DEPTH` frames x (53 bit CAN
    /// overhead + 64 bit payload) at the configured bit rate, rounded up to the next
    /// millisecond so the timeout is never 0 ms.
    fn hw_queue_timeout(&self) -> u16 {
        (TX_HW_FIFO_DEPTH * (53 + 64) * 1000).div_ceil(self.baudrate()) as u16
    }

    /// Fire-and-forget transmit. Tells the sent listeners synchronously.
    fn write(&self, frame: &mut CanFrame) -> ErrorCode {
        if self.base.state() != State::Open || self.muted.get() {
            return ErrorCode::TxOffline;
        }
        // Transmit without TX-complete interrupt; no deferred callback is needed.
        if !freertos_ffi::fdcan_transmit(frame.id(), frame.payload(), false) {
            self.overrun_count.set(self.overrun_count.get().wrapping_add(1));
            return ErrorCode::TxHwQueueFull;
        }
        self.base.notify_sent_listeners(frame);
        ErrorCode::Ok
    }

    /// Transmit with deferred callback. Queues the listener and the frame; the listener
    /// is told from task context after the TX interrupt, not from here.
    fn write_with_listener(
        &self,
        frame: &mut CanFrame,
        listener: &'static dyn CanFrameSentListener,
    ) -> ErrorCode {
        if self.base.state() != State::Open || self.muted.get() {
            return ErrorCode::TxOffline;
        }
        if self.tx_queue.is_full() {
            self.overrun_count.set(self.overrun_count.get().wrapping_add(1));
            self.base.notify_sent_listeners(frame);
            return ErrorCode::TxHwQueueFull;
        }
        let was_empty = self.tx_queue.is_empty();
        self.tx_queue.push_back(TxJobWithCallback { listener, frame: *frame });
        if !was_empty {
            // Next frame will be sent from TX ISR callback chain.
            return ErrorCode::Ok;
        }
        // First sender - transmit with TX-complete interrupt enabled. The device enables
        // TCE, the ISR fires on completion and invokes the callback.
        if !freertos_ffi::fdcan_transmit(frame.id(), frame.payload(), true) {
            self.tx_queue.pop_front();
            self.overrun_count.set(self.overrun_count.get().wrapping_add(1));
            self.base.notify_sent_listeners(frame);
            return ErrorCode::TxHwQueueFull;
        }
        // Wait until TX ISR -> can_frame_sent_callback().
        ErrorCode::Ok
    }

    fn add_can_frame_listener(&self, listener: &'static dyn CanFrameListener) {
        self.base.add_can_frame_listener(listener);
    }

    fn add_vip_can_frame_listener(&self, listener: &'static dyn CanFrameListener) {
        self.base.add_vip_can_frame_listener(listener);
    }

    fn remove_can_frame_listener(&self, listener: &dyn CanFrameListener) {
        self.base.remove_can_frame_listener(listener);
    }

    fn bus_id(&self) -> u8 {
        self.base.bus_id()
    }

    fn add_can_frame_sent_listener(&self, listener: &'static dyn FilteredCanFrameSentListener) {
        self.base.add_can_frame_sent_listener(listener);
    }

    fn remove_can_frame_sent_listener(&self, listener: &dyn FilteredCanFrameSentListener) {
        self.base.remove_can_frame_sent_listener(listener);
    }

    fn can_transceiver_state(&self) -> TransceiverState {
        self.base.can_transceiver_state()
    }

    fn set_state_listener(&self, listener: &'static dyn CanTransceiverStateListener) {
        self.base.set_state_listener(listener);
    }

    fn remove_state_listener(&self) {
        self.base.remove_state_listener();
    }
}

// Ported from fdCanTransceiver/test/src/can/FdCanTransceiverTest.cpp. The device is the
// host's `freertos_ffi` hooks, whose transmit interrupt calls the sent-frame callback as
// the mock's `setupDefaultTransmitISR` does; the async binding is `MockAsync`, whose
// queued runnables a test runs where the C++ fixture runs them at once.
#[cfg(test)]
mod tests {
    extern crate std;

    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::vec::Vec;

    use freertos_ffi::FdCanRxFrame;
    use freertos_ffi::host::Hooks;
    use openbsw_async::mock::MockAsync;
    use openbsw_cpp2can::filter::{BitFieldFilter, Filter};
    use openbsw_cpp2can::{ListenerNode, SentListenerNode};

    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Call {
        Init,
        Start,
        Stop,
        Transmit(u32, Vec<u8>, bool),
        ReceiveIsr,
        TransmitIsr,
        ClearRxQueue,
        EnableRxInterrupt,
        DisableRxInterrupt,
    }

    /// The FDCAN device as the tests see it.
    struct Device {
        calls: Mutex<Vec<Call>>,
        /// The results of the next `transmit` calls; `true` once it is empty.
        transmit_results: Mutex<VecDeque<bool>>,
        bus_off: Mutex<VecDeque<bool>>,
        rx_frames: Mutex<Vec<FdCanRxFrame>>,
        init_result: Mutex<bool>,
    }

    static DEVICE: Device = Device {
        calls: Mutex::new(Vec::new()),
        transmit_results: Mutex::new(VecDeque::new()),
        bus_off: Mutex::new(VecDeque::new()),
        rx_frames: Mutex::new(Vec::new()),
        init_result: Mutex::new(true),
    };

    impl Device {
        fn record(&self, call: Call) {
            self.calls.lock().unwrap().push(call);
        }
        fn take(&self) -> Vec<Call> {
            core::mem::take(&mut *self.calls.lock().unwrap())
        }
        fn transmits(&self) -> usize {
            self.calls.lock().unwrap().iter().filter(|c| matches!(c, Call::Transmit(..))).count()
        }
        fn transmit_returns(&self, results: &[bool]) {
            self.transmit_results.lock().unwrap().extend(results.iter().copied());
        }
        fn bus_off_returns(&self, results: &[bool]) {
            self.bus_off.lock().unwrap().extend(results.iter().copied());
        }
    }

    impl Hooks for Device {
        fn fdcan_init(&self) -> bool {
            self.record(Call::Init);
            *self.init_result.lock().unwrap()
        }
        fn fdcan_start(&self) -> bool {
            self.record(Call::Start);
            true
        }
        fn fdcan_stop(&self) {
            self.record(Call::Stop);
        }
        fn fdcan_transmit(&self, id: u32, data: &[u8], tx_interrupt_needed: bool) -> bool {
            self.record(Call::Transmit(id, data.to_vec(), tx_interrupt_needed));
            self.transmit_results.lock().unwrap().pop_front().unwrap_or(true)
        }
        fn fdcan_receive_isr(&self) -> u8 {
            self.record(Call::ReceiveIsr);
            3
        }
        fn fdcan_transmit_isr(&self) {
            self.record(Call::TransmitIsr);
            rust_fdcan_frame_sent();
        }
        fn fdcan_is_bus_off(&self) -> bool {
            self.bus_off.lock().unwrap().pop_front().unwrap_or(false)
        }
        fn fdcan_baudrate(&self) -> u32 {
            500_000
        }
        fn fdcan_rx_count(&self) -> u8 {
            self.rx_frames.lock().unwrap().len() as u8
        }
        fn fdcan_rx_frame(&self, index: u8) -> FdCanRxFrame {
            self.rx_frames.lock().unwrap()[usize::from(index)]
        }
        fn fdcan_clear_rx_queue(&self) {
            self.rx_frames.lock().unwrap().clear();
            self.record(Call::ClearRxQueue);
        }
        fn fdcan_enable_rx_interrupt(&self) {
            self.record(Call::EnableRxInterrupt);
        }
        fn fdcan_disable_rx_interrupt(&self) {
            self.record(Call::DisableRxInterrupt);
        }
        fn system_time_us_32bit(&self) -> u32 {
            4242
        }
    }

    const CONTEXT: ContextType = 0;
    const BUS_ID: u8 = 0;
    static MOCK_ASYNC: MockAsync<1> = MockAsync::new([b"can" as &[u8]]);
    static CUT: FdCanTransceiver = FdCanTransceiver::new(&CUT, CONTEXT, BUS_ID);

    /// Counts the frames it is told were sent: the port of `MockCANFrameSentListener`.
    struct SentListener(RefCell<Vec<CanFrame>>);
    // SAFETY: a single-threaded test object.
    unsafe impl Sync for SentListener {}
    impl CanFrameSentListener for SentListener {
        fn can_frame_sent(&self, frame: &CanFrame) {
            self.0.borrow_mut().push(*frame);
        }
    }
    impl SentListener {
        fn take(&self) -> usize {
            core::mem::take(&mut *self.0.borrow_mut()).len()
        }
    }
    static LISTENER: SentListener = SentListener(RefCell::new(Vec::new()));
    static LISTENER2: SentListener = SentListener(RefCell::new(Vec::new()));

    /// A registered listener for received and for sent frames.
    struct Registered {
        filter: BitFieldFilter,
        received: RefCell<Vec<CanFrame>>,
        sent: RefCell<Vec<CanFrame>>,
        node: ListenerNode,
        sent_node: SentListenerNode,
    }
    // SAFETY: a single-threaded test object.
    unsafe impl Sync for Registered {}
    impl CanFrameListener for Registered {
        fn frame_received(&self, frame: &CanFrame) {
            self.received.borrow_mut().push(*frame);
        }
        fn filter(&self) -> &dyn Filter {
            &self.filter
        }
        fn node(&self) -> &ListenerNode {
            &self.node
        }
    }
    impl FilteredCanFrameSentListener for Registered {
        fn can_frame_sent(&self, frame: &CanFrame) {
            self.sent.borrow_mut().push(*frame);
        }
        fn filter(&self) -> &dyn Filter {
            &self.filter
        }
        fn node(&self) -> &SentListenerNode {
            &self.sent_node
        }
    }
    static REGISTERED: Registered = Registered {
        filter: BitFieldFilter::new(),
        received: RefCell::new(Vec::new()),
        sent: RefCell::new(Vec::new()),
        node: ListenerNode::new(),
        sent_node: SentListenerNode::new(),
    };

    /// `FdCanTransceiverTest`: a registered transceiver in CLOSED state.
    fn closed() -> std::sync::MutexGuard<'static, ()> {
        let guard = crate::tests::SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        freertos_ffi::host::install(&DEVICE);
        openbsw_async::set_binding(&MOCK_ASYNC);
        CUT.register();
        // Back to closed, whatever the previous test left.
        let _ = CUT.close();
        MOCK_ASYNC.run_runnables(CONTEXT);
        CUT.tx_queue.clear();
        CUT.overrun_count.set(0);
        CUT.muted.set(false);
        CUT.base.remove_can_frame_listener(&REGISTERED);
        CUT.base.remove_can_frame_sent_listener(&REGISTERED);
        REGISTERED.filter.clear();
        REGISTERED.received.borrow_mut().clear();
        REGISTERED.sent.borrow_mut().clear();
        LISTENER.take();
        LISTENER2.take();
        DEVICE.transmit_results.lock().unwrap().clear();
        DEVICE.bus_off.lock().unwrap().clear();
        DEVICE.rx_frames.lock().unwrap().clear();
        *DEVICE.init_result.lock().unwrap() = true;
        DEVICE.take();
        guard
    }

    /// `InitedFdCanTransceiverTest`: INITIALIZED state.
    fn inited() -> std::sync::MutexGuard<'static, ()> {
        let guard = closed();
        assert_eq!(CUT.init(), ErrorCode::Ok);
        guard
    }

    /// The TX interrupt and, as the auto-executing fixture does, its deferred callback.
    fn transmit_interrupt_and_run() {
        FdCanTransceiver::transmit_interrupt(usize::from(BUS_ID));
        MOCK_ASYNC.run_runnables(CONTEXT);
    }

    fn frame() -> CanFrame {
        CanFrame::from_payload(0x123, &[1, 2, 3])
    }

    #[test]
    fn init_from_closed() {
        let _fixture = closed();
        assert_eq!(CUT.init(), ErrorCode::Ok);
        assert_eq!(CUT.state(), State::Initialized);
        assert_eq!(DEVICE.take(), [Call::Init]);
    }

    #[test]
    fn init_twice_fails() {
        let _fixture = closed();
        assert_eq!(CUT.init(), ErrorCode::Ok);
        assert_eq!(CUT.init(), ErrorCode::IllegalState);
    }

    #[test]
    fn init_fails_when_the_device_does() {
        let _fixture = closed();
        *DEVICE.init_result.lock().unwrap() = false;
        assert_eq!(CUT.init(), ErrorCode::InitFailed);
        assert_eq!(CUT.state(), State::Closed);
        assert_eq!(CUT.open(), ErrorCode::InitFailed);
    }

    #[test]
    fn open() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.state(), State::Open);
        // Bus-off polling is scheduled.
        assert!(MOCK_ASYNC.is_scheduled(&CUT.cyclic_timeout));
    }

    #[test]
    fn open_twice_fails() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.open(), ErrorCode::IllegalState);
    }

    #[test]
    fn open_from_closed() {
        let _fixture = inited();
        assert_eq!(CUT.close(), ErrorCode::Ok);
        DEVICE.take();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.state(), State::Open);
        // A closed transceiver initializes the device again.
        assert_eq!(DEVICE.take(), [Call::Init, Call::Start]);
        assert_eq!(CUT.open_with(&frame()), ErrorCode::IllegalState);
    }

    #[test]
    fn close_from_open() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.close(), ErrorCode::Ok);
        assert_eq!(CUT.state(), State::Closed);
        assert!(!MOCK_ASYNC.is_scheduled(&CUT.cyclic_timeout));
        assert_eq!(DEVICE.take(), [Call::Init, Call::Start, Call::Stop]);
    }

    #[test]
    fn close_from_closed_returns_ok() {
        let _fixture = inited();
        assert_eq!(CUT.close(), ErrorCode::Ok);
        assert_eq!(CUT.close(), ErrorCode::Ok);
    }

    #[test]
    fn mute_from_open() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.mute(), ErrorCode::Ok);
        assert_eq!(CUT.state(), State::Muted);
    }

    #[test]
    fn mute_from_initialized_fails() {
        let _fixture = inited();
        assert_eq!(CUT.mute(), ErrorCode::IllegalState);
    }

    #[test]
    fn unmute_from_muted() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.mute(), ErrorCode::Ok);
        assert_eq!(CUT.unmute(), ErrorCode::Ok);
        assert_eq!(CUT.state(), State::Open);
    }

    #[test]
    fn unmute_from_open_fails() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.unmute(), ErrorCode::IllegalState);
    }

    #[test]
    fn write_when_open() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        DEVICE.take();
        assert_eq!(CUT.write(&mut frame()), ErrorCode::Ok);
        // Fire-and-forget: no TX-complete interrupt.
        assert_eq!(DEVICE.take(), [Call::Transmit(0x123, [1, 2, 3].to_vec(), false)]);
    }

    #[test]
    fn write_when_muted_fails() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.mute(), ErrorCode::Ok);
        assert_eq!(CUT.write(&mut frame()), ErrorCode::TxOffline);
        assert_eq!(DEVICE.transmits(), 0);
    }

    #[test]
    fn write_when_fifo_full() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        DEVICE.transmit_returns(&[false]);
        assert_eq!(CUT.write(&mut frame()), ErrorCode::TxHwQueueFull);
        assert_eq!(CUT.overrun_count(), 1);
    }

    #[test]
    fn get_baudrate_comes_from_device_config() {
        let _fixture = inited();
        assert_eq!(CUT.baudrate(), 500_000);
    }

    #[test]
    fn get_hw_queue_timeout_computed_from_baudrate() {
        let _fixture = inited();
        // 3 frames x 117 bits at 500 kbit/s are 0.702 ms, rounded up.
        assert_eq!(CUT.hw_queue_timeout(), 1);
    }

    #[test]
    fn receive_task() {
        let _fixture = inited();
        CUT.receive_task();
        assert_eq!(DEVICE.take(), [Call::Init, Call::ClearRxQueue, Call::EnableRxInterrupt]);
    }

    #[test]
    fn cyclic_task_bus_off() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        DEVICE.bus_off_returns(&[true]);
        CUT.cyclic_task();
        assert_eq!(CUT.state(), State::Muted);
    }

    #[test]
    fn cyclic_task_bus_recovery() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        DEVICE.bus_off_returns(&[true, false]);
        CUT.cyclic_task();
        assert_eq!(CUT.state(), State::Muted);
        CUT.cyclic_task();
        assert_eq!(CUT.state(), State::Open);
        // A transceiver muted on request stays muted.
        assert_eq!(CUT.mute(), ErrorCode::Ok);
        CUT.cyclic_task();
        assert_eq!(CUT.state(), State::Muted);
    }

    #[test]
    fn shutdown() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        CUT.shutdown();
        assert_eq!(CUT.state(), State::Closed);
    }

    // receiveInterrupt, receiveInterruptPassesFilterToDevice,
    // receiveInterruptAcceptsAllFrames: the device drains its FIFO without a filter.
    #[test]
    fn receive_interrupt() {
        let _fixture = inited();
        DEVICE.take();
        assert_eq!(FdCanTransceiver::receive_interrupt(usize::from(BUS_ID)), 3);
        assert_eq!(DEVICE.take(), [Call::ReceiveIsr]);
    }

    #[test]
    fn transmit_interrupt() {
        let _fixture = inited();
        DEVICE.take();
        FdCanTransceiver::transmit_interrupt(usize::from(BUS_ID));
        assert_eq!(DEVICE.take(), [Call::TransmitIsr]);
    }

    // receiveInterruptInvalidIndex, transmitInterruptInvalidIndex,
    // disableRxInterruptInvalidIndex, enableRxInterruptInvalidIndex.
    #[test]
    fn invalid_index_is_ignored() {
        let _fixture = closed();
        for index in [1, 2, 3, 255] {
            assert_eq!(FdCanTransceiver::receive_interrupt(index), 0);
            FdCanTransceiver::transmit_interrupt(index);
            FdCanTransceiver::disable_rx_interrupt(index);
            FdCanTransceiver::enable_rx_interrupt(index);
            FdCanTransceiver::poll_tx_callback(index);
        }
        assert_eq!(DEVICE.take(), []);
    }

    #[test]
    fn write2r_ok() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        DEVICE.take();
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        // With the TX-complete interrupt.
        assert_eq!(DEVICE.take(), [Call::Transmit(0x123, [1, 2, 3].to_vec(), true)]);
    }

    #[test]
    fn write2r_fail() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        DEVICE.transmit_returns(&[false]);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::TxHwQueueFull);
        assert_eq!(CUT.overrun_count(), 1);
        assert!(CUT.tx_queue.is_empty());
    }

    #[test]
    fn write2r_when_muted() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.mute(), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::TxOffline);
    }

    #[test]
    fn write2r_does_not_call_listener_synchronously() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        assert_eq!(LISTENER.take(), 0);
        transmit_interrupt_and_run();
        assert_eq!(LISTENER.take(), 1);
    }

    #[test]
    fn write_over_fill_queue() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        // Queue capacity is 3; jobs are popped only by the sent callback.
        for _ in 0..3 {
            assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        }
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::TxHwQueueFull);
        assert_eq!(CUT.overrun_count(), 1);
    }

    #[test]
    fn write_second_frame_not_transmitted_immediately() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        // Only the first frame went to the hardware; the second waits in the queue.
        assert_eq!(DEVICE.transmits(), 1);
        // The TX interrupt of the first frame transmits the second.
        transmit_interrupt_and_run();
        assert_eq!(DEVICE.transmits(), 2);
        assert_eq!(LISTENER.take(), 1);
    }

    // canFrameSentCallbackWithOneFrame, notifyRegisteredSentListenerFromCallback: the
    // listener of the frame and the registered sent listeners are told.
    #[test]
    fn can_frame_sent_callback_with_one_frame() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        CUT.add_can_frame_sent_listener(&REGISTERED);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        transmit_interrupt_and_run();
        assert_eq!(LISTENER.take(), 1);
        let sent = REGISTERED.sent.borrow();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].id(), 0x123);
        assert_eq!(sent[0].timestamp(), 4242);
    }

    // canFrameSentCallbackWithTwoFramesChained, ...InStateOpen.
    #[test]
    fn can_frame_sent_callback_with_two_frames_chained() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        // The TX interrupt of the first frame pops it, tells the listener and transmits
        // the second.
        transmit_interrupt_and_run();
        assert_eq!(LISTENER.take(), 1);
        assert_eq!(DEVICE.transmits(), 2);
        assert!(!CUT.tx_queue.is_empty());
    }

    #[test]
    fn can_frame_sent_callback_with_two_frames_is_aborted_when_muted() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        assert_eq!(CUT.mute(), ErrorCode::Ok);
        // The callback pops the first frame and tells the listener, but does not submit
        // the second.
        transmit_interrupt_and_run();
        assert_eq!(LISTENER.take(), 1);
        assert_eq!(DEVICE.transmits(), 1);
        assert!(CUT.tx_queue.is_empty());
    }

    #[test]
    fn can_frame_sent_callback_with_two_frames_failure() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        DEVICE.transmit_returns(&[false, true]);
        // The first write fails at the hardware, the second succeeds.
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::TxHwQueueFull);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        transmit_interrupt_and_run();
        assert_eq!(LISTENER.take(), 1);
    }

    #[test]
    fn can_frame_sent_callback_with_two_frames_is_aborted_when_next_send_fails() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        DEVICE.transmit_returns(&[true, false]);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        // The callback pops the first frame and tries the second, whose transmit fails:
        // the queue is cleared.
        transmit_interrupt_and_run();
        assert_eq!(LISTENER.take(), 1);
        assert!(CUT.tx_queue.is_empty());
    }

    // canFrameSentCallbackUsesAsyncExecute, canFrameSentCallbackRunsInTaskContext,
    // writeWithListenerThenTransmitInterruptTriggersDeferredCallback.
    #[test]
    fn can_frame_sent_callback_runs_in_task_context() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        // The TX interrupt only defers to the context.
        FdCanTransceiver::transmit_interrupt(usize::from(BUS_ID));
        assert!(MOCK_ASYNC.has_runnable(CONTEXT));
        assert_eq!(LISTENER.take(), 0);
        // The context tells the listener.
        MOCK_ASYNC.run_runnables(CONTEXT);
        assert_eq!(LISTENER.take(), 1);
    }

    #[test]
    fn receive_task_notifies_listeners_for_each_frame() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        REGISTERED.filter.add(0x100);
        REGISTERED.filter.add(0x101);
        CUT.add_can_frame_listener(&REGISTERED);
        *DEVICE.rx_frames.lock().unwrap() = [
            FdCanRxFrame { id: 0x100, length: 2, data: [1, 2, 0, 0, 0, 0, 0, 0] },
            FdCanRxFrame { id: 0x200, length: 1, data: [9, 0, 0, 0, 0, 0, 0, 0] },
            FdCanRxFrame { id: 0x101, length: 8, data: [8; 8] },
        ]
        .to_vec();
        CUT.receive_task();
        let received = REGISTERED.received.borrow();
        // The listener's filter takes two of the three frames.
        assert_eq!(received.len(), 2);
        assert_eq!((received[0].id(), received[0].payload()), (0x100, &[1, 2][..]));
        assert_eq!((received[1].id(), received[1].payload()), (0x101, &[8; 8][..]));
    }

    #[test]
    fn receive_task_re_enables_interrupt() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        DEVICE.take();
        CUT.receive_task();
        assert_eq!(DEVICE.take(), [Call::ClearRxQueue, Call::EnableRxInterrupt]);
    }

    #[test]
    fn notify_registered_sent_listener_match() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        CUT.add_can_frame_sent_listener(&REGISTERED);
        assert_eq!(CUT.write(&mut frame()), ErrorCode::Ok);
        // A frame written without a listener is reported at once.
        assert_eq!(REGISTERED.sent.borrow().len(), 1);
    }

    #[test]
    fn multiple_write_with_listener_processed_serially() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER2), ErrorCode::Ok);
        // The first frame's interrupt tells the first listener and submits the second.
        transmit_interrupt_and_run();
        assert_eq!((LISTENER.take(), LISTENER2.take()), (1, 0));
        // The second frame's interrupt tells the second listener.
        transmit_interrupt_and_run();
        assert_eq!((LISTENER.take(), LISTENER2.take()), (0, 1));
        assert_eq!(DEVICE.transmits(), 2);
    }

    #[test]
    fn transmit_interrupt_with_no_pending_listener() {
        let _fixture = inited();
        // No frame was written with a listener: the interrupt only reaches the device.
        transmit_interrupt_and_run();
        assert_eq!(LISTENER.take(), 0);
    }

    // writeWithListenerWhenNotOpen, write2rInInitializedState, writeInInitializedState.
    #[test]
    fn write_in_initialized_state() {
        let _fixture = inited();
        assert_eq!(CUT.write(&mut frame()), ErrorCode::TxOffline);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::TxOffline);
    }

    // writeInClosedState, write2rInClosedState.
    #[test]
    fn write_in_closed_state() {
        let _fixture = closed();
        assert_eq!(CUT.write(&mut frame()), ErrorCode::TxOffline);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::TxOffline);
    }

    #[test]
    fn close_with_pending_tx_queue() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        assert_eq!(CUT.close(), ErrorCode::Ok);
        assert_eq!(LISTENER.take(), 0);
    }

    #[test]
    fn mute_with_pending_tx_queue() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        assert_eq!(CUT.mute(), ErrorCode::Ok);
    }

    // disableRxInterruptDelegates, enableRxInterruptDelegates.
    #[test]
    fn rx_interrupt_delegates() {
        let _fixture = inited();
        DEVICE.take();
        FdCanTransceiver::disable_rx_interrupt(usize::from(BUS_ID));
        FdCanTransceiver::enable_rx_interrupt(usize::from(BUS_ID));
        assert_eq!(DEVICE.take(), [Call::DisableRxInterrupt, Call::EnableRxInterrupt]);
    }

    // muteInClosedState, muteInMutedState, unmuteInClosedState, unmuteInInitializedState,
    // unmuteInOpenState, openInOpenState, openInMutedState, closeInInitializedState,
    // closeInMutedState.
    #[test]
    fn state_machine_edges() {
        let _fixture = closed();
        assert_eq!(CUT.mute(), ErrorCode::IllegalState);
        assert_eq!(CUT.unmute(), ErrorCode::IllegalState);
        assert_eq!(CUT.init(), ErrorCode::Ok);
        assert_eq!(CUT.unmute(), ErrorCode::IllegalState);
        assert_eq!(CUT.close(), ErrorCode::Ok);
        assert_eq!(CUT.state(), State::Closed);
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.unmute(), ErrorCode::IllegalState);
        assert_eq!(CUT.open(), ErrorCode::IllegalState);
        assert_eq!(CUT.mute(), ErrorCode::Ok);
        assert_eq!(CUT.mute(), ErrorCode::IllegalState);
        assert_eq!(CUT.open(), ErrorCode::IllegalState);
        assert_eq!(CUT.close(), ErrorCode::Ok);
        assert_eq!(CUT.state(), State::Closed);
    }

    #[test]
    fn bus_off_during_pending_tx_clears_queue() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        DEVICE.bus_off_returns(&[true]);
        CUT.cyclic_task();
        // After bus-off, a write with a listener fails.
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::TxOffline);
    }

    #[test]
    fn bus_recovery_after_queue_clear() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        DEVICE.bus_off_returns(&[true, false]);
        CUT.cyclic_task();
        CUT.cyclic_task();
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
    }

    #[test]
    fn receive_task_while_tx_pending() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        DEVICE.rx_frames.lock().unwrap().push(FdCanRxFrame { id: 0x1, length: 0, data: [0; 8] });
        DEVICE.take();
        CUT.receive_task();
        assert_eq!(DEVICE.take(), [Call::ClearRxQueue, Call::EnableRxInterrupt]);
        // The TX interrupt still works after the RX task.
        transmit_interrupt_and_run();
        assert_eq!(LISTENER.take(), 1);
    }

    #[test]
    fn transmit_interrupt_during_receive_task() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        transmit_interrupt_and_run();
        assert_eq!(LISTENER.take(), 1);
        DEVICE.take();
        CUT.receive_task();
        assert_eq!(DEVICE.take(), [Call::ClearRxQueue, Call::EnableRxInterrupt]);
    }

    // The application's periodic poll runs the sent callback when the interrupt's dispatch
    // was dropped.
    #[test]
    fn poll_tx_callback_processes_a_pending_frame() {
        let _fixture = inited();
        assert_eq!(CUT.open(), ErrorCode::Ok);
        FdCanTransceiver::poll_tx_callback(usize::from(BUS_ID));
        assert_eq!(LISTENER.take(), 0);
        assert_eq!(CUT.write_with_listener(&mut frame(), &LISTENER), ErrorCode::Ok);
        FdCanTransceiver::poll_tx_callback(usize::from(BUS_ID));
        assert_eq!(LISTENER.take(), 1);
        assert!(CUT.tx_queue.is_empty());
    }
}
