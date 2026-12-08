// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! What the library knows of diagnostic sessions: the interface of `DiagSession` (the
//! class the application's `udsConfiguration` defines), `util/Mask.h`,
//! `IDiagSessionChangedListener.h` and `IDiagSessionManager.h`.
//!
//! The C++ library names `DiagSession::APPLICATION_DEFAULT_SESSION()` and its siblings and
//! leaves their definition to the application, resolved when the image is linked. A Rust
//! crate cannot leave a symbol to a crate that depends on it, so the application's sessions
//! reach the one class that names them, `DiagnosticSessionControl`, as a [`DiagSessions`]
//! table. The reference application's sessions are in the `openbsw-uds-configuration`
//! crate.

use core::cell::Cell;

use crate::codes::DiagReturnCode;
use crate::connection::IncomingDiagConnection;
use crate::job::JobBase;

/// The session kinds, as the DiagnosticSessionControl request names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SessionType {
    /// defaultSession.
    Default = 0x01,
    /// programmingSession.
    Programming = 0x02,
    /// extendedDiagnosticSession.
    Extended = 0x03,
}

impl SessionType {
    /// The kind a request byte names, if any.
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0x01 => Some(Self::Default),
            0x02 => Some(Self::Programming),
            0x03 => Some(Self::Extended),
            _ => None,
        }
    }
}

/// A diagnostic session: the port of the `DiagSession` interface. Its two virtual
/// functions are the function pointers a concrete session is built with.
pub struct DiagSession {
    session_type: SessionType,
    index: u8,
    is_transition_possible: fn(SessionType) -> DiagReturnCode,
    transition_result: fn(&'static DiagSession, SessionType) -> &'static DiagSession,
}

impl core::fmt::Debug for DiagSession {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DiagSession")
            .field("session_type", &self.session_type)
            .field("index", &self.index)
            .finish()
    }
}

/// `operator==`: two sessions are equal when their indices are, whatever their kind.
impl PartialEq for DiagSession {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

/// The highest session index plus one (`DiagSession::MAX_INDEX`).
pub const MAX_SESSION_INDEX: u8 = 8;

impl DiagSession {
    /// A session of `session_type` with bit `index` in a mask, and its two rules:
    /// `is_transition_possible` (`isTransitionPossible`) and `transition_result`
    /// (`getTransitionResult`, which is handed the session itself to return "no change").
    pub const fn new(
        session_type: SessionType,
        index: u8,
        is_transition_possible: fn(SessionType) -> DiagReturnCode,
        transition_result: fn(&'static DiagSession, SessionType) -> &'static DiagSession,
    ) -> Self {
        Self { session_type, index, is_transition_possible, transition_result }
    }

    /// The bit of this session in a mask (`toIndex`).
    pub const fn to_index(&self) -> u8 {
        self.index
    }

    /// The session byte of DiagnosticSessionControl (`getSessionByte`).
    pub const fn session_byte(&self) -> u8 {
        self.session_type as u8
    }

    /// The kind (`getType`).
    pub const fn session_type(&self) -> SessionType {
        self.session_type
    }

    /// Whether this session may switch to `target` (`isTransitionPossible`).
    pub fn is_transition_possible(&self, target: SessionType) -> DiagReturnCode {
        (self.is_transition_possible)(target)
    }

    /// The session a switch to `target` ends in (`getTransitionResult`).
    pub fn transition_result(&'static self, target: SessionType) -> &'static DiagSession {
        (self.transition_result)(self, target)
    }

    /// Called when the session becomes active (`enter`); nothing happens.
    pub fn enter(&self) {}
}

/// The application's sessions the library names: `DiagSession::APPLICATION_DEFAULT_SESSION()`,
/// `APPLICATION_EXTENDED_SESSION()` and `PROGRAMMING_SESSION()`.
#[derive(Debug)]
pub struct DiagSessions {
    /// `APPLICATION_DEFAULT_SESSION()`.
    pub application_default: &'static DiagSession,
    /// `APPLICATION_EXTENDED_SESSION()`.
    pub application_extended: &'static DiagSession,
    /// `PROGRAMMING_SESSION()`.
    pub programming: &'static DiagSession,
}

/// A set of sessions: the port of `Mask<DiagSession>`, one bit per session index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiagSessionMask(u8);

impl DiagSessionMask {
    /// No session (`Mask::getInstance()`, which is cleared).
    pub const EMPTY: Self = Self(0);
    /// Every session (`DiagSession::ALL_SESSIONS()`).
    pub const ALL_SESSIONS: Self = Self(0xFF);

    /// A mask of `bits`.
    pub const fn new(bits: u8) -> Self {
        Self(bits)
    }

    /// The bits.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// This mask with `session` added (`operator<<`).
    pub const fn with(self, session: &DiagSession) -> Self {
        Self(self.0 | (1 << session.to_index()))
    }

    /// This mask with `session` removed (`operator>>`).
    pub const fn without(self, session: &DiagSession) -> Self {
        Self(self.0 & !(1 << session.to_index()))
    }

    /// Whether `session` is in the mask (`match`).
    pub const fn matches(self, session: &DiagSession) -> bool {
        self.0 & (1 << session.to_index()) != 0
    }
}

/// Told when the active session changes or a response goes out
/// (`IDiagSessionChangedListener`), kept in the session manager's intrusive list.
pub trait DiagSessionChangedListener: Sync {
    /// `session` is active now.
    fn diag_session_changed(&self, session: &'static DiagSession);
    /// A response with `response_code` was sent.
    fn diag_session_response_sent(&self, response_code: u8);
    /// The node that links this listener into the manager's list.
    fn node(&self) -> &SessionListenerNode;
}

/// The link of a [`DiagSessionChangedListener`] in the manager's list.
pub struct SessionListenerNode {
    pub(crate) next: Cell<Option<&'static dyn DiagSessionChangedListener>>,
}

// SAFETY: changed under the platform lock while listeners are added and removed.
unsafe impl Sync for SessionListenerNode {}

impl SessionListenerNode {
    /// An unlinked node.
    pub const fn new() -> Self {
        Self { next: Cell::new(None) }
    }
}

impl Default for SessionListenerNode {
    fn default() -> Self {
        Self::new()
    }
}

/// Owns the active session and its timeout: the port of `IDiagSessionManager`. Jobs reach
/// it through [`crate::job::default_diag_session_manager`] or their own reference, and
/// `'static` because it schedules timeouts.
pub trait DiagSessionManager: Sync {
    /// The session in force.
    fn active_session(&self) -> &'static DiagSession;
    /// Arm the session timeout.
    fn start_session_timeout(&'static self);
    /// Disarm the session timeout.
    fn stop_session_timeout(&'static self);
    /// Whether a session timeout is armed.
    fn is_session_timeout_active(&self) -> bool;
    /// Fall back to the default session.
    fn reset_to_default_session(&'static self);
    /// Keep the session across a reset; the default does not.
    fn persist_and_restore_session(&self) -> bool {
        false
    }
    /// `job` accepted `request` on `connection`.
    fn accepted_job(
        &'static self,
        connection: &IncomingDiagConnection,
        job: &JobBase,
        request: &[core::cell::Cell<u8>],
    ) -> DiagReturnCode;
    /// A response with `result` and `response` bytes went out on `connection`.
    fn response_sent(
        &'static self,
        connection: &IncomingDiagConnection,
        result: DiagReturnCode,
        response: &[core::cell::Cell<u8>],
    );
    /// Add `listener`.
    fn add_diag_session_listener(&self, listener: &'static dyn DiagSessionChangedListener);
    /// Remove `listener`.
    fn remove_diag_session_listener(&self, listener: &'static dyn DiagSessionChangedListener);
}

/// The sessions of the library's unit tests: the port of
/// `test/mock/src/uds/session/DiagSession.cpp`.
#[cfg(test)]
pub(crate) mod mock {
    use super::*;

    pub(crate) static APPLICATION_DEFAULT_SESSION: DiagSession =
        DiagSession::new(SessionType::Default, 0x01, default_possible, default_result);
    pub(crate) static APPLICATION_EXTENDED_SESSION: DiagSession =
        DiagSession::new(SessionType::Extended, 0x03, extended_possible, extended_result);
    pub(crate) static PROGRAMMING_SESSION: DiagSession =
        DiagSession::new(SessionType::Programming, 0x04, programming_possible, programming_result);
    pub(crate) static SESSIONS: DiagSessions = DiagSessions {
        application_default: &APPLICATION_DEFAULT_SESSION,
        application_extended: &APPLICATION_EXTENDED_SESSION,
        programming: &PROGRAMMING_SESSION,
    };
    pub(crate) const APPLICATION_EXTENDED_SESSION_MASK: DiagSessionMask =
        DiagSessionMask::new(1 << 0x03);
    pub(crate) const APPLICATION_DEFAULT_SESSION_MASK: DiagSessionMask =
        DiagSessionMask::new(1 << 0x01);

    fn default_possible(target: SessionType) -> DiagReturnCode {
        match target {
            SessionType::Default | SessionType::Extended => DiagReturnCode::Ok,
            SessionType::Programming => DiagReturnCode::IsoSubfunctionNotSupportedInActiveSession,
        }
    }

    fn default_result(this: &'static DiagSession, target: SessionType) -> &'static DiagSession {
        match target {
            SessionType::Extended => &APPLICATION_EXTENDED_SESSION,
            _ => this,
        }
    }

    fn extended_possible(_target: SessionType) -> DiagReturnCode {
        DiagReturnCode::Ok
    }

    fn extended_result(this: &'static DiagSession, target: SessionType) -> &'static DiagSession {
        match target {
            SessionType::Default => &APPLICATION_DEFAULT_SESSION,
            SessionType::Programming => &PROGRAMMING_SESSION,
            SessionType::Extended => this,
        }
    }

    fn programming_possible(target: SessionType) -> DiagReturnCode {
        match target {
            SessionType::Default | SessionType::Programming => DiagReturnCode::Ok,
            SessionType::Extended => DiagReturnCode::IsoSubfunctionNotSupported,
        }
    }

    fn programming_result(this: &'static DiagSession, target: SessionType) -> &'static DiagSession {
        match target {
            SessionType::Default => &APPLICATION_DEFAULT_SESSION,
            _ => this,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::mock::*;
    use super::*;

    #[test]
    fn sessions_have_their_bytes_and_indices() {
        assert_eq!(APPLICATION_DEFAULT_SESSION.session_byte(), 0x01);
        assert_eq!(APPLICATION_DEFAULT_SESSION.to_index(), 0x01);
        assert_eq!(APPLICATION_EXTENDED_SESSION.session_byte(), 0x03);
        assert_eq!(APPLICATION_EXTENDED_SESSION.to_index(), 0x03);
        assert_eq!(PROGRAMMING_SESSION.session_byte(), 0x02);
        assert_eq!(PROGRAMMING_SESSION.to_index(), 0x04);
        assert!(APPLICATION_DEFAULT_SESSION != APPLICATION_EXTENDED_SESSION);
        assert_eq!(SessionType::from_byte(0x03), Some(SessionType::Extended));
        assert_eq!(SessionType::from_byte(0x04), None);
    }

    #[test]
    fn masks_match_sessions() {
        assert!(DiagSessionMask::ALL_SESSIONS.matches(&PROGRAMMING_SESSION));
        assert!(APPLICATION_EXTENDED_SESSION_MASK.matches(&APPLICATION_EXTENDED_SESSION));
        assert!(!APPLICATION_EXTENDED_SESSION_MASK.matches(&APPLICATION_DEFAULT_SESSION));
        assert!(!DiagSessionMask::EMPTY.matches(&APPLICATION_DEFAULT_SESSION));
        let mask = DiagSessionMask::EMPTY.with(&APPLICATION_DEFAULT_SESSION);
        assert_eq!(mask, APPLICATION_DEFAULT_SESSION_MASK);
        assert_eq!(mask.without(&APPLICATION_DEFAULT_SESSION), DiagSessionMask::EMPTY);
    }

    #[test]
    fn a_session_asks_its_rules() {
        let cut = &APPLICATION_DEFAULT_SESSION;
        assert_eq!(
            cut.is_transition_possible(SessionType::Programming),
            DiagReturnCode::IsoSubfunctionNotSupportedInActiveSession
        );
        assert!(core::ptr::eq(
            cut.transition_result(SessionType::Extended),
            &APPLICATION_EXTENDED_SESSION
        ));
        assert!(core::ptr::eq(cut.transition_result(SessionType::Default), cut));
    }
}
