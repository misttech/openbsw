// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The CAN demo listener, ported from `app/CanDemoListener.cpp`: echoes the frames with
//! id 0x123 and 0x124 on the next id, and logs every frame the transceiver sends.

use openbsw_cpp2can::filter::{BitFieldFilter, Filter};
use openbsw_cpp2can::{
    CAN, CanFrame, CanFrameListener, CanTransceiver, ErrorCode, FilteredCanFrameSentListener,
    ListenerNode, SentListenerNode,
};
use openbsw_util::log_debug;

/// `ICanTransceiver::ErrorCode` as the number the C++ enumeration gives it, for the log.
const fn error_code_value(code: ErrorCode) -> i32 {
    match code {
        ErrorCode::Ok => 0,
        ErrorCode::TxFail => 1,
        ErrorCode::TxHwQueueFull => 2,
        ErrorCode::TxOffline => 3,
        ErrorCode::IllegalState => 4,
        ErrorCode::NoMoreListenersPossible => 5,
        ErrorCode::UnsupportedBaudrate => 6,
        ErrorCode::InitFailed => 7,
    }
}

/// Echoes two ids and logs sent frames.
pub struct CanDemoListener {
    can_filter: BitFieldFilter,
    can_transceiver: Option<&'static dyn CanTransceiver>,
    node: ListenerNode,
    sent_node: SentListenerNode,
}

impl CanDemoListener {
    /// A listener on `can_transceiver`, if there is one.
    pub const fn new(can_transceiver: Option<&'static dyn CanTransceiver>) -> Self {
        Self {
            can_filter: BitFieldFilter::new(),
            can_transceiver,
            node: ListenerNode::new(),
            sent_node: SentListenerNode::new(),
        }
    }

    /// Start listening for the two ids and for sent frames.
    pub fn run(&'static self) {
        self.can_filter.add(0x123);
        self.can_filter.add(0x124);
        if let Some(can_transceiver) = self.can_transceiver {
            can_transceiver.add_can_frame_listener(self);
            can_transceiver.add_can_frame_sent_listener(self);
        }
    }

    /// Stop listening.
    pub fn shutdown(&self) {
        if let Some(can_transceiver) = self.can_transceiver {
            can_transceiver.remove_can_frame_listener(self);
            can_transceiver.remove_can_frame_sent_listener(self);
        }
    }
}

impl CanFrameListener for CanDemoListener {
    fn frame_received(&self, frame: &CanFrame) {
        log_debug!(
            CAN,
            b"[CanDemoListener] received CAN frame, id=0x%X, length=%d",
            frame.id() as i32,
            i32::from(frame.payload_length())
        );
        if let Some(can_transceiver) = self.can_transceiver {
            let mut new_frame = CanFrame::from_payload(frame.id().wrapping_add(1), frame.payload());
            let result = can_transceiver.write(&mut new_frame);
            forkpoint::assert_reachable!("can: a frame is echoed on the next identifier");
            log_debug!(
                CAN,
                b"[CanDemoListener] response queued, result = %d",
                error_code_value(result)
            );
        }
    }

    fn filter(&self) -> &dyn Filter {
        &self.can_filter
    }

    fn node(&self) -> &ListenerNode {
        &self.node
    }
}

impl FilteredCanFrameSentListener for CanDemoListener {
    fn can_frame_sent(&self, frame: &CanFrame) {
        log_debug!(
            CAN,
            b"[CanDemoListener] CAN frame sent, id=0x%X, length=%d",
            frame.id() as i32,
            i32::from(frame.payload_length())
        );
    }

    fn filter(&self) -> &dyn Filter {
        &self.can_filter
    }

    fn node(&self) -> &SentListenerNode {
        &self.sent_node
    }
}

#[cfg(test)]
mod tests {
    use std::boxed::Box;

    use super::*;
    use crate::test_support::RecordingTransceiver;

    fn listener(transceiver: Option<&'static dyn CanTransceiver>) -> &'static CanDemoListener {
        Box::leak(Box::new(CanDemoListener::new(transceiver)))
    }

    #[test]
    fn run_listens_for_the_two_ids_and_for_sent_frames() {
        let transceiver = RecordingTransceiver::leak();
        let cut = listener(Some(transceiver));
        cut.run();
        assert!(CanFrameListener::filter(cut).matches(0x123));
        assert!(CanFrameListener::filter(cut).matches(0x124));
        assert!(!CanFrameListener::filter(cut).matches(0x125));
        assert_eq!(transceiver.listeners.borrow().len(), 1);
        assert_eq!(transceiver.sent_listeners.borrow().len(), 1);
        cut.shutdown();
        assert!(transceiver.listeners.borrow().is_empty());
        assert!(transceiver.sent_listeners.borrow().is_empty());
    }

    #[test]
    fn a_received_frame_is_echoed_on_the_next_id() {
        let transceiver = RecordingTransceiver::leak();
        let cut = listener(Some(transceiver));
        cut.frame_received(&CanFrame::from_payload(0x123, &[0xde, 0xad, 0xbe, 0xef]));
        let written = transceiver.written.borrow();
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].id(), 0x124);
        assert_eq!(written[0].payload(), [0xde, 0xad, 0xbe, 0xef]);
    }

    #[test]
    fn without_a_transceiver_nothing_happens() {
        let cut = listener(None);
        cut.run();
        cut.frame_received(&CanFrame::from_payload(0x123, &[1]));
        FilteredCanFrameSentListener::can_frame_sent(cut, &CanFrame::from_payload(0x558, &[1]));
        cut.shutdown();
    }

    #[test]
    fn the_logged_result_is_the_cpp_error_code() {
        assert_eq!(error_code_value(ErrorCode::Ok), 0);
        assert_eq!(error_code_value(ErrorCode::TxHwQueueFull), 2);
        assert_eq!(error_code_value(ErrorCode::TxOffline), 3);
        assert_eq!(error_code_value(ErrorCode::InitFailed), 7);
    }
}
