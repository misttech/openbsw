// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The trigger monitor, ported from `safeMonitor/Trigger.h`.

use core::cell::Cell;
use core::marker::PhantomData;

use crate::common::{DefaultContext, DefaultMutex, Handler, ScopedMutex};

/// Fires its event whenever it is triggered.
pub struct Trigger<H: Handler<E> + 'static, E, M = DefaultMutex, X = DefaultContext> {
    handler: &'static H,
    event: E,
    context: Cell<X>,
    _mutex: PhantomData<fn() -> M>,
}

// SAFETY: the context is written under `M`, the mutex the user of the monitor chose to
// serialize its checks, and read by the handler called under it: the C++ contract.
unsafe impl<H: Handler<E>, E: Sync, M, X: Send> Sync for Trigger<H, E, M, X> {}

impl<H: Handler<E>, E, M: ScopedMutex, X: Copy> Trigger<H, E, M, X> {
    /// A trigger reporting `event` to `handler`, with `context` as its default context.
    pub const fn with_context(handler: &'static H, event: E, context: X) -> Self {
        Self { handler, event, context: Cell::new(context), _mutex: PhantomData }
    }

    /// Store `context` and fire the event.
    pub fn trigger_with(&self, context: X) {
        let _mutex = M::lock();
        self.context.set(context);
        self.handler.handle(&self.event);
    }

    /// The context of the last trigger.
    pub fn context(&self) -> X {
        self.context.get()
    }
}

impl<H: Handler<E>, E, M: ScopedMutex, X: Copy + Default> Trigger<H, E, M, X> {
    /// Fire the event with a default context.
    pub fn trigger(&self) {
        self.trigger_with(X::default());
    }
}

impl<H: Handler<E>, E, M: ScopedMutex> Trigger<H, E, M, DefaultContext> {
    /// A trigger reporting `event` to `handler`.
    pub const fn new(handler: &'static H, event: E) -> Self {
        Self::with_context(handler, event, DefaultContext)
    }
}

// Ported from safeMonitor/test/src/TriggerTest.cpp. ContextIsBeingCopied has no
// counterpart: a context is returned by value.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_common::{HandlerMock, MyContext, MyEvent, ScopedMutexMock};

    type MyError = Trigger<HandlerMock, MyEvent, ScopedMutexMock, MyContext>;
    const REPETITIONS: u32 = 5;

    fn fixture() -> (&'static HandlerMock, MyError) {
        let handler = HandlerMock::leak();
        (handler, Trigger::with_context(handler, MyEvent::SomethingHappened, MyContext::default()))
    }

    #[test]
    fn triggers_handler() {
        let (handler, error) = fixture();
        for _ in 0..REPETITIONS {
            error.trigger();
        }
        assert_eq!(handler.calls(), REPETITIONS);
    }

    #[test]
    fn uses_scoped_mutex() {
        let (handler, error) = fixture();
        ScopedMutexMock::reset();
        error.trigger();
        assert_eq!(handler.calls(), 1);
        assert_eq!(ScopedMutexMock::num_constructed(), 1);
        assert!(ScopedMutexMock::all_destructed());
    }

    #[test]
    fn uses_default_constructed_context() {
        let (handler, error) = fixture();
        error.trigger();
        assert_eq!(handler.calls(), 1);
        assert_eq!(error.context().value, 0xDEAD_BEEF);
    }

    #[test]
    fn stores_and_returns_given_context() {
        let (handler, error) = fixture();
        error.trigger_with(MyContext { value: 0xDEAD_C0DE });
        assert_eq!(handler.calls(), 1);
        assert_eq!(error.context().value, 0xDEAD_C0DE);
    }
}
