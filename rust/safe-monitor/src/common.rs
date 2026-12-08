// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! What the monitors share, ported from `safeMonitor/common.h`, and the two interfaces the
//! C++ templates expect of their parameters.

/// The context of a monitor that stores none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DefaultContext;

/// A mutex that does nothing.
pub struct DefaultMutex;

/// A mutex held for the scope of a check: constructing it locks, dropping it unlocks.
pub trait ScopedMutex {
    /// Lock.
    fn lock() -> Self;
}

impl ScopedMutex for DefaultMutex {
    fn lock() -> Self {
        Self
    }
}

/// What a monitor reports to: the `Handler` template parameter, whose `handle` is called
/// with the monitor's event.
pub trait Handler<Event>: Sync {
    /// The monitored condition was violated.
    fn handle(&self, event: &Event);
}
