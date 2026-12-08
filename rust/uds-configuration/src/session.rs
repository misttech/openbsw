// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The reference application's diagnostic sessions: the port of `session/DiagSession.h`
//! and `.cpp`, which define the sessions the library declares
//! (`ApplicationDefaultSession`, `ApplicationExtendedSession`, `ProgrammingSession`) and
//! the application-level programming session.

use openbsw_uds::{DiagReturnCode, DiagSession, DiagSessionMask, DiagSessions, SessionType};

/// Session index of `AppProgrammingSession`. `DiagSession`'s `==` compares only
/// `to_index()`, so this index decides which DiagnosticSessionControl paths treat the
/// session as equal. It must be the extended session's index (0x03): only sessions equal
/// to the extended session get the S3 tester-present timeout armed and fall back to the
/// default session when it expires. It must NOT be `ProgrammingSession`'s index (0x04),
/// whose branch of `switchSession` disables the UDS dispatcher for a bootloader handover,
/// nor the default session's index (0x01), which would stop the timeout.
#[cfg(feature = "programming-session")]
const APP_PROGRAMMING_SESSION_INDEX: u8 = 0x03;

/// `DiagSession::APPLICATION_DEFAULT_SESSION()`.
pub static APPLICATION_DEFAULT_SESSION: DiagSession = DiagSession::new(
    SessionType::Default,
    0x01,
    default_is_transition_possible,
    default_transition_result,
);

/// `DiagSession::APPLICATION_EXTENDED_SESSION()`.
pub static APPLICATION_EXTENDED_SESSION: DiagSession = DiagSession::new(
    SessionType::Extended,
    0x03,
    extended_is_transition_possible,
    extended_transition_result,
);

/// `DiagSession::PROGRAMMING_SESSION()`.
pub static PROGRAMMING_SESSION: DiagSession = DiagSession::new(
    SessionType::Programming,
    0x04,
    programming_is_transition_possible,
    programming_transition_result,
);

/// Application-level programming session (`AppProgrammingSession`). Uses the session type
/// PROGRAMMING (0x02) for the correct response byte, but shares the extended session's
/// index so DiagnosticSessionControl keeps the UDS dispatcher alive and applies the
/// extended session's S3 timeout handling. Jobs restricted to the extended session mask
/// are consequently also allowed in this session.
#[cfg(feature = "programming-session")]
static APP_PROGRAMMING_SESSION: DiagSession = DiagSession::new(
    SessionType::Programming,
    APP_PROGRAMMING_SESSION_INDEX,
    app_programming_is_transition_possible,
    app_programming_transition_result,
);

/// The sessions the library names, for `DiagnosticSessionControl`.
pub static DIAG_SESSIONS: DiagSessions = DiagSessions {
    application_default: &APPLICATION_DEFAULT_SESSION,
    application_extended: &APPLICATION_EXTENDED_SESSION,
    programming: &PROGRAMMING_SESSION,
};

/// `DiagSession::ALL_SESSIONS()`.
pub const ALL_SESSIONS: DiagSessionMask = DiagSessionMask::ALL_SESSIONS;

/// `DiagSession::APPLICATION_EXTENDED_SESSION_MASK()`: the extended session alone (and
/// with it every session that shares its index).
pub const APPLICATION_EXTENDED_SESSION_MASK: DiagSessionMask = DiagSessionMask::new(1 << 0x03);

// Default session.

fn default_is_transition_possible(target: SessionType) -> DiagReturnCode {
    match target {
        SessionType::Default | SessionType::Extended => DiagReturnCode::Ok,
        #[cfg(feature = "programming-session")]
        SessionType::Programming => DiagReturnCode::Ok,
        #[cfg(not(feature = "programming-session"))]
        SessionType::Programming => DiagReturnCode::IsoSubfunctionNotSupportedInActiveSession,
    }
}

fn default_transition_result(
    this: &'static DiagSession,
    target: SessionType,
) -> &'static DiagSession {
    match target {
        SessionType::Extended => &APPLICATION_EXTENDED_SESSION,
        #[cfg(feature = "programming-session")]
        SessionType::Programming => &APP_PROGRAMMING_SESSION,
        _ => this,
    }
}

// Extended session.

fn extended_is_transition_possible(target: SessionType) -> DiagReturnCode {
    match target {
        SessionType::Default | SessionType::Extended | SessionType::Programming => {
            DiagReturnCode::Ok
        }
    }
}

fn extended_transition_result(
    this: &'static DiagSession,
    target: SessionType,
) -> &'static DiagSession {
    match target {
        SessionType::Default => &APPLICATION_DEFAULT_SESSION,
        #[cfg(feature = "programming-session")]
        SessionType::Programming => &APP_PROGRAMMING_SESSION,
        #[cfg(not(feature = "programming-session"))]
        SessionType::Programming => &PROGRAMMING_SESSION,
        SessionType::Extended => this,
    }
}

// Programming session.

fn programming_is_transition_possible(target: SessionType) -> DiagReturnCode {
    match target {
        SessionType::Default | SessionType::Programming => DiagReturnCode::Ok,
        SessionType::Extended => DiagReturnCode::IsoSubfunctionNotSupported,
    }
}

fn programming_transition_result(
    this: &'static DiagSession,
    target: SessionType,
) -> &'static DiagSession {
    match target {
        SessionType::Default => &APPLICATION_DEFAULT_SESSION,
        _ => this,
    }
}

// Application programming session.

#[cfg(feature = "programming-session")]
fn app_programming_is_transition_possible(target: SessionType) -> DiagReturnCode {
    match target {
        SessionType::Default | SessionType::Extended | SessionType::Programming => {
            DiagReturnCode::Ok
        }
    }
}

#[cfg(feature = "programming-session")]
fn app_programming_transition_result(
    this: &'static DiagSession,
    target: SessionType,
) -> &'static DiagSession {
    match target {
        SessionType::Default => &APPLICATION_DEFAULT_SESSION,
        SessionType::Extended => &APPLICATION_EXTENDED_SESSION,
        SessionType::Programming => this,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [SessionType; 3] =
        [SessionType::Default, SessionType::Extended, SessionType::Programming];

    #[test]
    fn sessions_have_their_bytes_and_indices() {
        assert_eq!(APPLICATION_DEFAULT_SESSION.session_byte(), 0x01);
        assert_eq!(APPLICATION_DEFAULT_SESSION.to_index(), 0x01);
        assert_eq!(APPLICATION_EXTENDED_SESSION.session_byte(), 0x03);
        assert_eq!(APPLICATION_EXTENDED_SESSION.to_index(), 0x03);
        assert_eq!(PROGRAMMING_SESSION.session_byte(), 0x02);
        assert_eq!(PROGRAMMING_SESSION.to_index(), 0x04);
        assert!(APPLICATION_DEFAULT_SESSION != APPLICATION_EXTENDED_SESSION);
        assert!(core::ptr::eq(DIAG_SESSIONS.application_default, &APPLICATION_DEFAULT_SESSION));
        assert!(core::ptr::eq(DIAG_SESSIONS.application_extended, &APPLICATION_EXTENDED_SESSION));
        assert!(core::ptr::eq(DIAG_SESSIONS.programming, &PROGRAMMING_SESSION));
    }

    #[test]
    fn masks() {
        for session in
            [&APPLICATION_DEFAULT_SESSION, &APPLICATION_EXTENDED_SESSION, &PROGRAMMING_SESSION]
        {
            assert!(ALL_SESSIONS.matches(session));
        }
        assert!(APPLICATION_EXTENDED_SESSION_MASK.matches(&APPLICATION_EXTENDED_SESSION));
        assert!(!APPLICATION_EXTENDED_SESSION_MASK.matches(&APPLICATION_DEFAULT_SESSION));
        assert!(!APPLICATION_EXTENDED_SESSION_MASK.matches(&PROGRAMMING_SESSION));
        assert_eq!(
            APPLICATION_EXTENDED_SESSION_MASK,
            DiagSessionMask::EMPTY.with(&APPLICATION_EXTENDED_SESSION)
        );
    }

    #[cfg(feature = "programming-session")]
    #[test]
    fn the_application_programming_session_shares_the_extended_sessions_index() {
        let cut = APPLICATION_DEFAULT_SESSION.transition_result(SessionType::Programming);
        assert!(core::ptr::eq(cut, &APP_PROGRAMMING_SESSION));
        assert_eq!(cut.session_byte(), 0x02);
        assert_eq!(cut.session_type(), SessionType::Programming);
        assert_eq!(cut.to_index(), 0x03);
        // Equal to the extended session, though another object; not the library's
        // programming session.
        assert!(*cut == APPLICATION_EXTENDED_SESSION);
        assert!(!core::ptr::eq(cut, &APPLICATION_EXTENDED_SESSION));
        assert!(*cut != PROGRAMMING_SESSION);
        assert!(APPLICATION_EXTENDED_SESSION_MASK.matches(cut));
        for target in ALL {
            assert_eq!(cut.is_transition_possible(target), DiagReturnCode::Ok);
        }
        assert!(core::ptr::eq(
            cut.transition_result(SessionType::Default),
            &APPLICATION_DEFAULT_SESSION
        ));
        assert!(core::ptr::eq(
            cut.transition_result(SessionType::Extended),
            &APPLICATION_EXTENDED_SESSION
        ));
        assert!(core::ptr::eq(cut.transition_result(SessionType::Programming), cut));
    }

    #[test]
    fn default_session_transitions() {
        let cut = &APPLICATION_DEFAULT_SESSION;
        assert_eq!(cut.is_transition_possible(SessionType::Default), DiagReturnCode::Ok);
        assert_eq!(cut.is_transition_possible(SessionType::Extended), DiagReturnCode::Ok);
        #[cfg(feature = "programming-session")]
        assert_eq!(cut.is_transition_possible(SessionType::Programming), DiagReturnCode::Ok);
        #[cfg(not(feature = "programming-session"))]
        {
            assert_eq!(
                cut.is_transition_possible(SessionType::Programming),
                DiagReturnCode::IsoSubfunctionNotSupportedInActiveSession
            );
            assert!(core::ptr::eq(cut.transition_result(SessionType::Programming), cut));
        }
        assert!(core::ptr::eq(
            cut.transition_result(SessionType::Extended),
            &APPLICATION_EXTENDED_SESSION
        ));
        assert!(core::ptr::eq(cut.transition_result(SessionType::Default), cut));
    }

    #[test]
    fn extended_session_transitions() {
        let cut = &APPLICATION_EXTENDED_SESSION;
        for target in ALL {
            assert_eq!(cut.is_transition_possible(target), DiagReturnCode::Ok);
        }
        assert!(core::ptr::eq(
            cut.transition_result(SessionType::Default),
            &APPLICATION_DEFAULT_SESSION
        ));
        #[cfg(feature = "programming-session")]
        assert!(core::ptr::eq(
            cut.transition_result(SessionType::Programming),
            &APP_PROGRAMMING_SESSION
        ));
        #[cfg(not(feature = "programming-session"))]
        assert!(core::ptr::eq(
            cut.transition_result(SessionType::Programming),
            &PROGRAMMING_SESSION
        ));
        assert!(core::ptr::eq(cut.transition_result(SessionType::Extended), cut));
    }

    #[test]
    fn programming_session_transitions() {
        let cut = &PROGRAMMING_SESSION;
        assert_eq!(cut.is_transition_possible(SessionType::Default), DiagReturnCode::Ok);
        assert_eq!(cut.is_transition_possible(SessionType::Programming), DiagReturnCode::Ok);
        assert_eq!(
            cut.is_transition_possible(SessionType::Extended),
            DiagReturnCode::IsoSubfunctionNotSupported
        );
        assert!(core::ptr::eq(
            cut.transition_result(SessionType::Default),
            &APPLICATION_DEFAULT_SESSION
        ));
        assert!(core::ptr::eq(cut.transition_result(SessionType::Extended), cut));
        assert!(core::ptr::eq(cut.transition_result(SessionType::Programming), cut));
    }
}
