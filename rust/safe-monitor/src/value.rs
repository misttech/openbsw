// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The value monitor, ported from `safeMonitor/Value.h`.

use core::cell::Cell;
use core::marker::PhantomData;

use crate::common::{DefaultContext, DefaultMutex, Handler, ScopedMutex};

/// Fires its event when a checked value differs from the expected one.
pub struct Value<H: Handler<E> + 'static, E, T, M = DefaultMutex, X = DefaultContext> {
    handler: &'static H,
    event: E,
    expected_value: T,
    context: Cell<X>,
    _mutex: PhantomData<fn() -> M>,
}

// SAFETY: as `Trigger`: the context is written under `M` and read by the handler.
unsafe impl<H: Handler<E>, E: Sync, T: Sync, M, X: Send> Sync for Value<H, E, T, M, X> {}

impl<H: Handler<E>, E, T: PartialEq, M: ScopedMutex, X: Copy> Value<H, E, T, M, X> {
    /// A monitor reporting `event` to `handler` for values other than `expected_value`,
    /// with `context` as its default context.
    pub const fn with_context(
        handler: &'static H,
        event: E,
        expected_value: T,
        context: X,
    ) -> Self {
        Self { handler, event, expected_value, context: Cell::new(context), _mutex: PhantomData }
    }

    /// Store `context` and fire the event if `value` is not the expected one.
    pub fn check_with(&self, value: &T, context: X) {
        let _mutex = M::lock();
        self.context.set(context);
        if *value != self.expected_value {
            self.handler.handle(&self.event);
        }
    }

    /// The context of the last check.
    pub fn context(&self) -> X {
        self.context.get()
    }
}

impl<H: Handler<E>, E, T: PartialEq, M: ScopedMutex, X: Copy + Default> Value<H, E, T, M, X> {
    /// Check `value` with a default context.
    pub fn check(&self, value: &T) {
        self.check_with(value, X::default());
    }
}

impl<H: Handler<E>, E, T: PartialEq, M: ScopedMutex> Value<H, E, T, M, DefaultContext> {
    /// A monitor reporting `event` to `handler` for values other than `expected_value`.
    pub const fn new(handler: &'static H, event: E, expected_value: T) -> Self {
        Self::with_context(handler, event, expected_value, DefaultContext)
    }
}

// Ported from safeMonitor/test/src/ValueTest.cpp. ContextIsBeingCopied has no counterpart:
// a context is returned by value.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_common::{HandlerMock, MyContext, MyEvent, ScopedMutexMock};

    type MyValue = Value<HandlerMock, MyEvent, u8, ScopedMutexMock, MyContext>;
    const EXPECTED_VALUE: u8 = 127;
    const REPETITIONS: u32 = 5;

    fn fixture() -> (&'static HandlerMock, MyValue) {
        let handler = HandlerMock::leak();
        let value = Value::with_context(
            handler,
            MyEvent::SomethingHappened,
            EXPECTED_VALUE,
            MyContext::default(),
        );
        (handler, value)
    }

    #[test]
    fn detects_too_high_a_value() {
        let (handler, value) = fixture();
        for _ in 0..REPETITIONS {
            value.check(&(EXPECTED_VALUE + 1));
        }
        assert_eq!(handler.calls(), REPETITIONS);
    }

    #[test]
    fn detects_too_low_a_value() {
        let (handler, value) = fixture();
        for _ in 0..REPETITIONS {
            value.check(&(EXPECTED_VALUE - 1));
        }
        assert_eq!(handler.calls(), REPETITIONS);
    }

    #[test]
    fn passes_with_expected_value() {
        let (handler, value) = fixture();
        for _ in 0..REPETITIONS {
            value.check(&EXPECTED_VALUE);
        }
        assert_eq!(handler.calls(), 0);
    }

    #[test]
    fn uses_scoped_mutex() {
        let (handler, value) = fixture();
        ScopedMutexMock::reset();
        value.check(&EXPECTED_VALUE);
        value.check(&(EXPECTED_VALUE - 1));
        assert_eq!(handler.calls(), 1);
        assert_eq!(ScopedMutexMock::num_constructed(), 2);
        assert!(ScopedMutexMock::all_destructed());
    }

    #[test]
    fn uses_default_constructed_context() {
        let (_, value) = fixture();
        value.check(&EXPECTED_VALUE);
        assert_eq!(value.context().value, 0xDEAD_BEEF);
    }

    #[test]
    fn stores_and_returns_given_context() {
        let (_, value) = fixture();
        value.check_with(&EXPECTED_VALUE, MyContext { value: 0xDEAD_C0DE });
        assert_eq!(value.context().value, 0xDEAD_C0DE);
    }
}
