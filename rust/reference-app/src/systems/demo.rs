// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The demo system, ported from `systems/DemoSystem.cpp` for a platform with CAN and
//! without I/O, Ethernet, storage or the middleware.
//!
//! Every 10 ms it checks whether a second has passed and then sends a counter in a CAN
//! frame; its listener echoes two ids and logs the frames sent. It owns the `can`
//! console command, which the application registers.

use core::cell::Cell;

use openbsw_async::{ContextType, QueueNode, Runnable, TimeUnit, Timeout};
use openbsw_bsp_stm32::system_timer::system_time_ms32;
use openbsw_cpp2can::{CanFrame, CanTransceiver};
use openbsw_lifecycle::{ComponentBase, LifecycleComponent};
use openbsw_util::log_debug;

use crate::can_demo_listener::CanDemoListener;
use crate::config::busid;
use crate::logger::DEMO;

const DEMO_CYCLE_TIME: u32 = 10;
/// The id of the frame sent every second.
const DEMO_FRAME_ID: u32 = 0x558;

/// The demo application's component.
pub struct DemoSystem {
    base: ComponentBase,
    context: ContextType,
    timeout: Timeout,
    /// `ICanSystem::getCanTransceiver` of the CAN system.
    can_transceiver: &'static (dyn Fn(u8) -> Option<&'static dyn CanTransceiver> + Sync),
    can_demo_listener: CanDemoListener,
    /// The C++ `static previousSentTime`, initialized at the first cycle.
    previous_sent_time: Cell<Option<u32>>,
    can_sent_count: Cell<u32>,
    node: QueueNode<dyn Runnable>,
}

// SAFETY: the cells are only touched by `cyclic`, on the demo context.
unsafe impl Sync for DemoSystem {}

impl DemoSystem {
    /// A demo system running on `context`, sending through the transceivers
    /// `can_transceiver` returns per bus id; `can_0` is the one of `CAN_0`, which the
    /// listener is constructed with.
    pub const fn new(
        context: ContextType,
        can_transceiver: &'static (dyn Fn(u8) -> Option<&'static dyn CanTransceiver> + Sync),
        can_0: Option<&'static dyn CanTransceiver>,
    ) -> Self {
        Self {
            base: ComponentBase::with_context(context),
            context,
            timeout: Timeout::new(),
            can_transceiver,
            can_demo_listener: CanDemoListener::new(can_0),
            previous_sent_time: Cell::new(None),
            can_sent_count: Cell::new(0),
            node: QueueNode::new(),
        }
    }

    /// The 10 ms cycle.
    pub fn cyclic(&self) {
        let previous_sent_time = match self.previous_sent_time.get() {
            Some(previous) => previous,
            None => {
                let first = system_time_ms32();
                self.previous_sent_time.set(Some(first));
                first
            }
        };
        let now = system_time_ms32();
        let delta_time_ms = now.wrapping_sub(previous_sent_time);
        // Send a CAN frame every second.
        if delta_time_ms >= 1000 {
            self.previous_sent_time.set(Some(now));
            if let Some(can_transceiver) = (self.can_transceiver)(busid::CAN_0) {
                let can_sent_count = self.can_sent_count.get();
                log_debug!(DEMO, b"Sending frame %d", can_sent_count);
                let mut frame =
                    CanFrame::from_payload(DEMO_FRAME_ID, &can_sent_count.to_be_bytes());
                let _ = can_transceiver.write(&mut frame);
                forkpoint::assert_reachable!("can: the demo frame is sent");
                self.can_sent_count.set(can_sent_count.wrapping_add(1));
            }
        }
    }
}

impl LifecycleComponent for DemoSystem {
    fn base(&self) -> &ComponentBase {
        &self.base
    }

    fn init(&'static self) {
        self.transition_done();
    }

    fn run(&'static self) {
        forkpoint::assert_reachable!("lifecycle: the demo system runs");
        self.can_demo_listener.run();
        openbsw_async::schedule_at_fixed_rate(
            self.context,
            self,
            &self.timeout,
            DEMO_CYCLE_TIME,
            TimeUnit::Milliseconds,
        );
        self.transition_done();
    }

    fn shutdown(&'static self) {
        self.timeout.cancel();
        self.can_demo_listener.shutdown();
        self.transition_done();
    }
}

impl Runnable for DemoSystem {
    fn execute(&self) {
        self.cyclic();
    }

    fn node(&self) -> &QueueNode<dyn Runnable> {
        &self.node
    }
}

#[cfg(test)]
mod tests {
    use std::boxed::Box;
    use std::sync::atomic::{AtomicU32, Ordering};

    use freertos_ffi::host::Hooks;

    use super::*;
    use crate::test_support::RecordingTransceiver;

    struct Clock(AtomicU32);

    impl Hooks for Clock {
        fn system_time_ms_32bit(&self) -> u32 {
            self.0.load(Ordering::Relaxed)
        }
    }

    static CLOCK: Clock = Clock(AtomicU32::new(0));

    #[test]
    fn a_frame_with_the_counter_is_sent_every_second() {
        let _serial = crate::test_support::serial();
        freertos_ffi::host::install(&CLOCK);
        let transceiver = RecordingTransceiver::leak();
        let can_transceiver: &'static (dyn Fn(u8) -> Option<&'static dyn CanTransceiver> + Sync) =
            Box::leak(Box::new(move |bus_id: u8| {
                (bus_id == busid::CAN_0).then_some(transceiver as &'static dyn CanTransceiver)
            }));
        let cut = DemoSystem::new(4, can_transceiver, Some(transceiver));
        // The first cycle only notes the time.
        CLOCK.0.store(12, Ordering::Relaxed);
        cut.cyclic();
        CLOCK.0.store(1011, Ordering::Relaxed);
        cut.cyclic();
        assert!(transceiver.written.borrow().is_empty());
        CLOCK.0.store(1012, Ordering::Relaxed);
        cut.cyclic();
        cut.cyclic();
        CLOCK.0.store(2012, Ordering::Relaxed);
        cut.cyclic();
        let written = transceiver.written.borrow();
        assert_eq!(written.len(), 2);
        assert_eq!((written[0].id(), written[0].payload()), (0x558, &[0, 0, 0, 0][..]));
        assert_eq!((written[1].id(), written[1].payload()), (0x558, &[0, 0, 0, 1][..]));
        freertos_ffi::host::reset();
    }
}
