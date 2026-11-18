//! One gate for the events an account sends to the page.
//!
//! A page is bound to one account's session. An event of another session — an event of the
//! account that was open before a swap, or one whose session is not known yet — is dropped here,
//! so the page never shows one account's news under another.

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::account_host::AccountHost;

/// Whether a page bound to `bound` hears an event of `session`. Session 0 names no account.
pub(crate) fn page_hears(bound: u64, session: u64) -> bool {
    session != 0 && bound == session
}

/// Sends an account's event to the page, unless the page is not bound to that account.
pub(crate) fn emit_account<S: Serialize + Clone>(
    app: &AppHandle,
    session_id: u64,
    event: &str,
    payload: S,
) {
    let bound = app
        .try_state::<AccountHost>()
        .map_or(0, |host| host.ui_session());
    emit_if_heard(bound, session_id, event, payload, |event, payload| {
        let _ = app.emit(event, payload);
    });
}

/// The gate and the delivery, apart so a test sees exactly what would be sent.
pub(crate) fn emit_if_heard<S: Serialize>(
    bound: u64,
    session_id: u64,
    event: &str,
    payload: S,
    deliver: impl FnOnce(&str, S),
) {
    if page_hears(bound, session_id) {
        deliver(event, payload);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_bound_session_hears_the_event() {
        let cases = [
            (0, 0, false),
            (0, 1, false),
            (1, 0, false),
            (1, 1, true),
            (1, 2, false),
            (2, 1, false),
        ];
        for (bound, session, heard) in cases {
            assert_eq!(
                page_hears(bound, session),
                heard,
                "bound {bound}, session {session}"
            );
        }
    }

    #[test]
    fn an_event_of_another_session_or_of_session_zero_is_not_sent() {
        let mut sent = Vec::new();
        let mut sink = |event: &str, payload: u64| sent.push((event.to_owned(), payload));
        emit_if_heard(7, 8, "account-changed", 1, &mut sink);
        emit_if_heard(7, 0, "account-changed", 2, &mut sink);
        emit_if_heard(7, 7, "account-changed", 3, &mut sink);
        assert_eq!(sent, vec![("account-changed".to_owned(), 3)]);
    }
}
