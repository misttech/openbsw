// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The tasks of an application, ported from `async/TaskInitializer.h` and
//! `async/StaticRunnable.h`.

use core::ffi::CStr;

use openbsw_async::ContextType;

use crate::context::TaskFunction;

/// One task to set up when the adapter runs: the port of `internal::TaskInitializer`, as
/// the `IdleTask`, `TimerTask` and `Task` objects of an application create it.
///
/// The C++ objects add themselves to a list as they are constructed and the adapter runs
/// the list from its newest entry; an application lists its initializers in construction
/// order and the adapter runs them last to first.
pub struct TaskInitializer {
    pub(crate) context: ContextType,
    pub(crate) name: &'static CStr,
    pub(crate) task_function: Option<TaskFunction>,
}

impl TaskInitializer {
    /// The task of `context` named `name`, running the default function of its kind:
    /// `IdleTask(name)`, `TimerTask(name)` or `Task<Context>(name)`.
    pub const fn new(context: ContextType, name: &'static CStr) -> Self {
        Self { context, name, task_function: None }
    }

    /// The task of `context` named `name`, running `task_function`.
    pub const fn with_function(
        context: ContextType,
        name: &'static CStr,
        task_function: TaskFunction,
    ) -> Self {
        Self { context, name, task_function: Some(task_function) }
    }
}
