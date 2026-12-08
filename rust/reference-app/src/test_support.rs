// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! What the tests of the application share: the lock that serializes the tests using the
//! process-wide platform hooks, and a transceiver that records what it is asked to do.

use core::cell::{Cell, RefCell};
use std::sync::{Mutex, MutexGuard};
use std::vec::Vec;

use openbsw_cpp2can::{
    CanFrame, CanFrameListener, CanFrameSentListener, CanTransceiver, CanTransceiverStateListener,
    ErrorCode, FilteredCanFrameSentListener, State, TransceiverState,
};

static SERIAL: Mutex<()> = Mutex::new(());

/// Take the lock of the tests that install `freertos_ffi` hooks.
pub(crate) fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A transceiver that keeps the frames written to it and its listeners.
pub(crate) struct RecordingTransceiver {
    pub(crate) written: RefCell<Vec<CanFrame>>,
    pub(crate) write_result: Cell<ErrorCode>,
    pub(crate) listeners: RefCell<Vec<&'static dyn CanFrameListener>>,
    pub(crate) sent_listeners: RefCell<Vec<&'static dyn FilteredCanFrameSentListener>>,
}

// SAFETY: a single-threaded test object.
unsafe impl Sync for RecordingTransceiver {}

impl RecordingTransceiver {
    pub(crate) fn leak() -> &'static Self {
        std::boxed::Box::leak(std::boxed::Box::new(Self {
            written: RefCell::new(Vec::new()),
            write_result: Cell::new(ErrorCode::Ok),
            listeners: RefCell::new(Vec::new()),
            sent_listeners: RefCell::new(Vec::new()),
        }))
    }
}

impl CanTransceiver for RecordingTransceiver {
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
        State::Open
    }
    fn baudrate(&self) -> u32 {
        500_000
    }
    fn hw_queue_timeout(&self) -> u16 {
        1
    }
    fn write(&self, frame: &mut CanFrame) -> ErrorCode {
        self.written.borrow_mut().push(*frame);
        self.write_result.get()
    }
    fn write_with_listener(
        &self,
        frame: &mut CanFrame,
        _listener: &'static dyn CanFrameSentListener,
    ) -> ErrorCode {
        self.write(frame)
    }
    fn add_can_frame_listener(&self, listener: &'static dyn CanFrameListener) {
        self.listeners.borrow_mut().push(listener);
    }
    fn add_vip_can_frame_listener(&self, listener: &'static dyn CanFrameListener) {
        self.listeners.borrow_mut().insert(0, listener);
    }
    fn remove_can_frame_listener(&self, listener: &dyn CanFrameListener) {
        self.listeners.borrow_mut().retain(|l| !core::ptr::addr_eq(*l, listener));
    }
    fn bus_id(&self) -> u8 {
        crate::config::busid::CAN_0
    }
    fn add_can_frame_sent_listener(&self, listener: &'static dyn FilteredCanFrameSentListener) {
        self.sent_listeners.borrow_mut().push(listener);
    }
    fn remove_can_frame_sent_listener(&self, listener: &dyn FilteredCanFrameSentListener) {
        self.sent_listeners.borrow_mut().retain(|l| !core::ptr::addr_eq(*l, listener));
    }
    fn can_transceiver_state(&self) -> TransceiverState {
        TransceiverState::Active
    }
    fn set_state_listener(&self, _listener: &'static dyn CanTransceiverStateListener) {}
    fn remove_state_listener(&self) {}
}
