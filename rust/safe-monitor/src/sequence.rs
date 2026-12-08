// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The sequence monitor, ported from `safeMonitor/Sequence.h`.

use core::cell::Cell;
use core::marker::PhantomData;

use crate::common::{DefaultContext, DefaultMutex, Handler, ScopedMutex};

/// A checkpoint of a sequence: an enumeration whose values follow each other.
pub trait Checkpoint: Copy + PartialEq {
    /// The checkpoint after this one: the C++ casts the checkpoint's value plus one back
    /// to the enumeration. It is asked only of a checkpoint before the last one.
    fn next(self) -> Self;
}

/// Fires its event when a checkpoint is hit out of order. After the last checkpoint the
/// first one is expected again.
pub struct Sequence<H: Handler<E> + 'static, E, C, M = DefaultMutex, X = DefaultContext> {
    handler: &'static H,
    event: E,
    first_checkpoint: C,
    last_checkpoint: C,
    expected_checkpoint: Cell<C>,
    context: Cell<X>,
    _mutex: PhantomData<fn() -> M>,
}

// SAFETY: as `Trigger`: the expected checkpoint and the context are written under `M`.
unsafe impl<H: Handler<E>, E: Sync, C: Send + Sync, M, X: Send> Sync for Sequence<H, E, C, M, X> {}

impl<H: Handler<E>, E, C: Checkpoint, M: ScopedMutex, X: Copy> Sequence<H, E, C, M, X> {
    /// A monitor reporting `event` to `handler`, expecting the checkpoints from
    /// `first_checkpoint` to `last_checkpoint` in order, with `context` as its default
    /// context.
    pub const fn with_context(
        handler: &'static H,
        event: E,
        first_checkpoint: C,
        last_checkpoint: C,
        context: X,
    ) -> Self {
        Self {
            handler,
            event,
            first_checkpoint,
            last_checkpoint,
            expected_checkpoint: Cell::new(first_checkpoint),
            context: Cell::new(context),
            _mutex: PhantomData,
        }
    }

    /// Store `context` and report `checkpoint` as passed: fires the event if it is not
    /// the expected one, which then stays expected.
    pub fn hit_with(&self, checkpoint: C, context: X) {
        let _mutex = M::lock();
        self.context.set(context);
        if checkpoint != self.expected_checkpoint.get() {
            self.handler.handle(&self.event);
        } else if checkpoint == self.last_checkpoint {
            self.expected_checkpoint.set(self.first_checkpoint);
        } else {
            self.expected_checkpoint.set(self.expected_checkpoint.get().next());
        }
    }

    /// The context of the last hit.
    pub fn context(&self) -> X {
        self.context.get()
    }
}

impl<H: Handler<E>, E, C: Checkpoint, M: ScopedMutex, X: Copy + Default> Sequence<H, E, C, M, X> {
    /// Report `checkpoint` as passed, with a default context.
    pub fn hit(&self, checkpoint: C) {
        self.hit_with(checkpoint, X::default());
    }
}

impl<H: Handler<E>, E, C: Checkpoint, M: ScopedMutex> Sequence<H, E, C, M, DefaultContext> {
    /// A monitor reporting `event` to `handler`, expecting the checkpoints from
    /// `first_checkpoint` to `last_checkpoint` in order.
    pub const fn new(
        handler: &'static H,
        event: E,
        first_checkpoint: C,
        last_checkpoint: C,
    ) -> Self {
        Self::with_context(handler, event, first_checkpoint, last_checkpoint, DefaultContext)
    }
}

// Ported from safeMonitor/test/src/SequenceTest.cpp. ContextIsBeingCopied has no
// counterpart: a context is returned by value.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_common::{HandlerMock, MyContext, MyEvent, ScopedMutexMock};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum MyCheckpoints {
        Alpha,
        Beta,
        Gamma,
        Delta,
    }
    use MyCheckpoints::{Alpha, Beta, Delta, Gamma};

    impl Checkpoint for MyCheckpoints {
        fn next(self) -> Self {
            match self {
                Alpha => Beta,
                Beta => Gamma,
                Gamma | Delta => Delta,
            }
        }
    }

    type MySequence = Sequence<HandlerMock, MyEvent, MyCheckpoints, ScopedMutexMock, MyContext>;

    fn fixture() -> (&'static HandlerMock, MySequence) {
        let handler = HandlerMock::leak();
        let sequence = Sequence::with_context(
            handler,
            MyEvent::SomethingHappened,
            Alpha,
            Delta,
            MyContext::default(),
        );
        (handler, sequence)
    }

    #[test]
    fn runs_through_in_correct_order() {
        let (handler, sequence) = fixture();
        for checkpoint in [Alpha, Beta, Gamma, Delta] {
            sequence.hit(checkpoint);
        }
        assert_eq!(handler.calls(), 0);
    }

    #[test]
    fn wraps_back_to_first_checkpoint() {
        let (handler, sequence) = fixture();
        for checkpoint in [Alpha, Beta, Gamma, Delta, Alpha, Beta] {
            sequence.hit(checkpoint);
        }
        assert_eq!(handler.calls(), 0);
    }

    #[test]
    fn detects_wrong_checkpoint_at_the_beginning() {
        let (handler, sequence) = fixture();
        sequence.hit(Delta);
        assert_eq!(handler.calls(), 1);
    }

    #[test]
    fn detects_wrong_checkpoint_in_the_middle() {
        let (handler, sequence) = fixture();
        sequence.hit(Alpha);
        sequence.hit(Beta);
        assert_eq!(handler.calls(), 0);
        sequence.hit(Delta);
        assert_eq!(handler.calls(), 1);
    }

    #[test]
    fn detects_wrong_checkpoint_at_the_end() {
        let (handler, sequence) = fixture();
        sequence.hit(Alpha);
        sequence.hit(Beta);
        sequence.hit(Gamma);
        assert_eq!(handler.calls(), 0);
        sequence.hit(Beta);
        assert_eq!(handler.calls(), 1);
    }

    #[test]
    fn fires_multiple_times() {
        let (handler, sequence) = fixture();
        sequence.hit(Delta);
        sequence.hit(Gamma);
        sequence.hit(Beta);
        assert_eq!(handler.calls(), 3);
        // Correct: does not fire.
        sequence.hit(Alpha);
        assert_eq!(handler.calls(), 3);
    }

    #[test]
    fn uses_scoped_mutex() {
        let (_, sequence) = fixture();
        ScopedMutexMock::reset();
        for checkpoint in [Alpha, Beta, Gamma, Delta] {
            sequence.hit(checkpoint);
        }
        assert_eq!(ScopedMutexMock::num_constructed(), 4);
        assert!(ScopedMutexMock::all_destructed());
    }

    #[test]
    fn uses_default_constructed_context() {
        let (_, sequence) = fixture();
        sequence.hit(Alpha);
        assert_eq!(sequence.context().value, 0xDEAD_BEEF);
    }

    #[test]
    fn stores_and_returns_given_context() {
        let (_, sequence) = fixture();
        sequence.hit_with(Alpha, MyContext { value: 0xDEAD_C0DE });
        assert_eq!(sequence.context().value, 0xDEAD_C0DE);
    }
}
