// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Fakes for the integration tests of DoCAN: a CAN bus that records what is written to it
//! and an upstream router that records what the stack hands up. The tests of
//! `docan-configuration` include this file too.

#![allow(dead_code, reason = "each test file uses its own part of the support")]

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::Mutex;

use openbsw_cpp2can::filter::Filter;
use openbsw_cpp2can::{
    AbstractCanTransceiver, CanFrame, CanFrameListener, CanFrameSentListener, CanTransceiver,
    CanTransceiverStateListener, ErrorCode, FilteredCanFrameSentListener, State, TransceiverState,
};
use openbsw_timer::NoLock;
use openbsw_transport::{
    ProcessingResult, ProviderErrorCode, ReceiveResult, TransportMessage, TransportMessageListener,
    TransportMessageProcessedListener, TransportMessageProvider,
};

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn zero_us() -> u32 {
    0
}

/// A sent frame: its CAN id and payload.
pub type Sent = (u32, Vec<u8>);

/// A CAN transceiver that records every written frame and confirms a frame written with a
/// listener only when the test says so, as real hardware confirms from its interrupt.
pub struct FakeCanTransceiver {
    base: AbstractCanTransceiver<NoLock>,
    written: Mutex<Vec<Sent>>,
    pending: Mutex<VecDeque<(CanFrame, &'static dyn CanFrameSentListener)>>,
}

impl FakeCanTransceiver {
    pub const fn new(bus_id: u8) -> Self {
        Self {
            base: AbstractCanTransceiver::new(bus_id, &zero_us),
            written: Mutex::new(Vec::new()),
            pending: Mutex::new(VecDeque::new()),
        }
    }

    /// Forget the frames and the pending confirmation, and open the bus.
    pub fn reset(&self) {
        self.base.set_state(State::Open);
        locked(&self.written).clear();
        locked(&self.pending).clear();
    }

    /// A frame arrives from the bus: every listener whose filter takes its id hears it.
    pub fn receive(&self, id: u32, payload: &[u8]) {
        self.base.notify_listeners(&CanFrame::from_payload(id, payload));
    }

    /// Confirm the frames written with a listener, oldest first, and those written while
    /// confirming.
    pub fn flush(&self) {
        loop {
            let Some((frame, listener)) = locked(&self.pending).pop_front() else { return };
            listener.can_frame_sent(&frame);
        }
    }

    /// Whether a written frame waits for its confirmation.
    pub fn has_pending(&self) -> bool {
        !locked(&self.pending).is_empty()
    }

    /// The frames written since the last call.
    pub fn take_written(&self) -> Vec<Sent> {
        core::mem::take(&mut *locked(&self.written))
    }

    fn record(&self, frame: &CanFrame) {
        locked(&self.written).push((frame.id(), frame.payload().to_vec()));
    }
}

impl CanTransceiver for FakeCanTransceiver {
    fn init(&self) -> ErrorCode {
        ErrorCode::Ok
    }
    fn shutdown(&self) {}
    fn open_with(&self, _frame: &CanFrame) -> ErrorCode {
        ErrorCode::Ok
    }
    fn open(&self) -> ErrorCode {
        ErrorCode::Ok
    }
    fn close(&self) -> ErrorCode {
        ErrorCode::Ok
    }
    fn mute(&self) -> ErrorCode {
        ErrorCode::Ok
    }
    fn unmute(&self) -> ErrorCode {
        ErrorCode::Ok
    }
    fn state(&self) -> State {
        self.base.state()
    }
    fn baudrate(&self) -> u32 {
        500_000
    }
    fn hw_queue_timeout(&self) -> u16 {
        0
    }
    fn write(&self, frame: &mut CanFrame) -> ErrorCode {
        self.record(frame);
        ErrorCode::Ok
    }
    fn write_with_listener(
        &self,
        frame: &mut CanFrame,
        listener: &'static dyn CanFrameSentListener,
    ) -> ErrorCode {
        self.record(frame);
        locked(&self.pending).push_back((*frame, listener));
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

impl FakeCanTransceiver {
    /// Whether a listener on this bus takes frames with `id`.
    pub fn accepts(&self, id: u32) -> bool {
        self.base.filter().matches(id)
    }
}

/// A message the stack handed up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Received {
    pub bus_id: u8,
    pub source: u16,
    pub target: u16,
    pub payload: Vec<u8>,
}

type Responder = Box<dyn FnMut(&Received) + Send>;

/// The upstream side of a transport layer, standing in for the transport router: hands out
/// a buffer for every request to a target it serves, records the received messages, lets
/// the test answer from within the callback, and reports each message as processed.
pub struct Upstream {
    /// The targets served; empty serves every target.
    targets: Mutex<Vec<u16>>,
    allocations: Mutex<Vec<(u8, u16, u16, u16)>>,
    received: Mutex<Vec<Received>>,
    responder: Mutex<Option<Responder>>,
    released: Mutex<usize>,
}

impl Upstream {
    pub const fn new() -> Self {
        Self {
            targets: Mutex::new(Vec::new()),
            allocations: Mutex::new(Vec::new()),
            received: Mutex::new(Vec::new()),
            responder: Mutex::new(None),
            released: Mutex::new(0),
        }
    }

    /// Forget everything and serve `targets` from now on.
    pub fn reset(&self, targets: &[u16]) {
        *locked(&self.targets) = targets.to_vec();
        locked(&self.allocations).clear();
        locked(&self.received).clear();
        *locked(&self.responder) = None;
        *locked(&self.released) = 0;
    }

    /// Call `responder` from within `message_received` for every message from now on.
    pub fn respond_with(&self, responder: impl FnMut(&Received) + Send + 'static) {
        *locked(&self.responder) = Some(Box::new(responder));
    }

    /// The messages received since the last call.
    pub fn take_received(&self) -> Vec<Received> {
        core::mem::take(&mut *locked(&self.received))
    }

    /// The buffers asked for since the last call: bus, source, target and size.
    pub fn take_allocations(&self) -> Vec<(u8, u16, u16, u16)> {
        core::mem::take(&mut *locked(&self.allocations))
    }

    /// How many messages were given back.
    pub fn released(&self) -> usize {
        *locked(&self.released)
    }
}

impl TransportMessageProvider for Upstream {
    fn get_transport_message(
        &self,
        src_bus_id: u8,
        source_address: u16,
        target_address: u16,
        size: u16,
        _peek: &[u8],
    ) -> Result<&'static TransportMessage, ProviderErrorCode> {
        locked(&self.allocations).push((src_bus_id, source_address, target_address, size));
        let targets = locked(&self.targets);
        if !targets.is_empty() && !targets.contains(&target_address) {
            return Err(ProviderErrorCode::InvalidTgtAddress);
        }
        Ok(message(usize::from(size)))
    }

    fn release_transport_message(&self, _message: &'static TransportMessage) {
        *locked(&self.released) += 1;
    }
}

impl TransportMessageListener for Upstream {
    fn message_received(
        &self,
        source_bus_id: u8,
        message: &'static TransportMessage,
        notification: Option<&'static dyn TransportMessageProcessedListener>,
    ) -> ReceiveResult {
        let received = Received {
            bus_id: source_bus_id,
            source: message.source_id(),
            target: message.target_id(),
            payload: message.payload().iter().map(Cell::get).collect(),
        };
        locked(&self.received).push(received.clone());
        // The responder is taken out while it runs: it sends, which may call back in.
        let responder = locked(&self.responder).take();
        if let Some(mut responder) = responder {
            responder(&received);
            *locked(&self.responder) = Some(responder);
        }
        if let Some(notification) = notification {
            notification.transport_message_processed(message, ProcessingResult::NoError);
        }
        ReceiveResult::NoError
    }
}

/// Records how sent messages were processed.
pub struct Processed(pub Mutex<Vec<ProcessingResult>>);

impl Processed {
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    /// The results since the last call.
    pub fn take(&self) -> Vec<ProcessingResult> {
        core::mem::take(&mut *locked(&self.0))
    }
}

impl TransportMessageProcessedListener for Processed {
    fn transport_message_processed(
        &self,
        _message: &'static TransportMessage,
        result: ProcessingResult,
    ) {
        locked(&self.0).push(result);
    }
}

/// A message with room for `capacity` bytes, living as long as the test process.
pub fn message(capacity: usize) -> &'static TransportMessage {
    let buffer: &'static [Cell<u8>] =
        Box::leak((0..capacity).map(|_| Cell::new(0)).collect::<Vec<_>>().into_boxed_slice());
    Box::leak(Box::new(TransportMessage::with_buffer(buffer)))
}

/// A complete message from `source` to `target` carrying `payload`.
pub fn message_with(source: u16, target: u16, payload: &[u8]) -> &'static TransportMessage {
    let message = message(payload.len());
    message.set_source_address(source);
    message.set_target_address(target);
    message.set_payload_length(payload.len() as u16);
    let _ = message.append(payload);
    message
}
