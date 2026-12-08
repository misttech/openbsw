// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! Port of Eclipse OpenBSW's `libs/safety/safeMonitor`.
//!
//! A monitor watches one condition and reports a fixed event to its handler when the
//! condition is violated: [`Sequence`] checks that checkpoints are hit in order,
//! [`Trigger`] fires whenever it is called, and [`Value`] compares against an expected
//! value. Each check runs under a [`ScopedMutex`] and stores a context the handler can
//! read back for extra information about the event.
//!
//! Not ported: `Register` and `Watchdog`, which the reference application's supervisor
//! does not use.

#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

mod common;
mod sequence;
mod trigger;
mod value;

pub use common::{DefaultContext, DefaultMutex, Handler, ScopedMutex};
pub use sequence::{Checkpoint, Sequence};
pub use trigger::Trigger;
pub use value::Value;

#[cfg(test)]
extern crate std;

/// The fixtures of `safeMonitor/test/include/common.h`.
#[cfg(test)]
pub(crate) mod test_common {
    use core::cell::Cell;
    use std::thread_local;

    use crate::{Handler, ScopedMutex};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum MyEvent {
        SomethingHappened,
    }

    /// Counts the events it is handed: the port of `HandlerMock`.
    pub(crate) struct HandlerMock {
        calls: Cell<u32>,
    }

    impl HandlerMock {
        pub(crate) fn leak() -> &'static Self {
            std::boxed::Box::leak(std::boxed::Box::new(Self { calls: Cell::new(0) }))
        }

        pub(crate) fn calls(&self) -> u32 {
            self.calls.get()
        }
    }

    // SAFETY: a single-threaded test object.
    unsafe impl Sync for HandlerMock {}

    impl Handler<MyEvent> for HandlerMock {
        fn handle(&self, event: &MyEvent) {
            assert_eq!(*event, MyEvent::SomethingHappened);
            self.calls.set(self.calls.get() + 1);
        }
    }

    thread_local! {
        static NUM_CONSTRUCTED: Cell<i32> = const { Cell::new(0) };
        static NUM_DESTRUCTED: Cell<i32> = const { Cell::new(0) };
    }

    /// Counts its constructions and destructions.
    pub(crate) struct ScopedMutexMock;

    impl ScopedMutexMock {
        pub(crate) fn reset() {
            NUM_CONSTRUCTED.with(|n| n.set(0));
            NUM_DESTRUCTED.with(|n| n.set(0));
        }

        pub(crate) fn num_constructed() -> i32 {
            NUM_CONSTRUCTED.with(Cell::get)
        }

        pub(crate) fn all_destructed() -> bool {
            NUM_CONSTRUCTED.with(Cell::get) == NUM_DESTRUCTED.with(Cell::get)
        }
    }

    impl ScopedMutex for ScopedMutexMock {
        fn lock() -> Self {
            NUM_CONSTRUCTED.with(|n| n.set(n.get() + 1));
            Self
        }
    }

    impl Drop for ScopedMutexMock {
        fn drop(&mut self) {
            NUM_DESTRUCTED.with(|n| n.set(n.get() + 1));
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) struct MyContext {
        pub(crate) value: u32,
    }

    impl Default for MyContext {
        fn default() -> Self {
            Self { value: 0xDEAD_BEEF }
        }
    }
}
