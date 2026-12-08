// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The safety system, ported from `systems/SafetySystem.cpp` for a platform without I/O
//! and with `PLATFORM_SUPPORT_WATCHDOG` off: runs the safety manager every 10 ms.

use openbsw_async::{ContextType, QueueNode, Runnable, TimeUnit, Timeout};
use openbsw_lifecycle::{ComponentBase, LifecycleComponent};

use crate::safety::safety_manager::SAFETY_MANAGER;

const SYSTEM_CYCLE_TIME: u32 = 10;

/// Runs the safety manager cyclically.
pub struct SafetySystem {
    base: ComponentBase,
    context: ContextType,
    timeout: Timeout,
    node: QueueNode<dyn Runnable>,
}

impl SafetySystem {
    /// A safety system running on `context`.
    pub const fn new(context: ContextType) -> Self {
        Self {
            base: ComponentBase::with_context(context),
            context,
            timeout: Timeout::new(),
            node: QueueNode::new(),
        }
    }

    /// The 10 ms cycle.
    pub fn cyclic(&self) {
        forkpoint::assert_reachable!("safety: the supervisor checks a cycle");
        SAFETY_MANAGER.cyclic();
    }
}

impl LifecycleComponent for SafetySystem {
    fn base(&self) -> &ComponentBase {
        &self.base
    }

    fn init(&'static self) {
        SAFETY_MANAGER.init();
        self.transition_done();
    }

    fn run(&'static self) {
        forkpoint::assert_reachable!("lifecycle: the safety system runs");
        openbsw_async::schedule_at_fixed_rate(
            self.context,
            self,
            &self.timeout,
            SYSTEM_CYCLE_TIME,
            TimeUnit::Milliseconds,
        );
        self.transition_done();
    }

    fn shutdown(&'static self) {
        self.timeout.cancel();
        self.transition_done();
    }
}

impl Runnable for SafetySystem {
    fn execute(&self) {
        self.cyclic();
    }

    fn node(&self) -> &QueueNode<dyn Runnable> {
        &self.node
    }
}
