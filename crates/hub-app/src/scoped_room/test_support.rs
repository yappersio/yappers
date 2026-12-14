//! Cross-module test support for ADR 0055 plan slice S11c's `LocalOnly`
//! real-iroh test (`crate::account_protocol_server::sibling_protocol_tests`),
//! which cannot reach this crate's own `mod authoring`: that module is
//! visible only within `scoped_room` and its descendants, and
//! `account_protocol_server`'s own test module is neither. Mirrors
//! `crate::sync::room_network::test_support`'s own precedent for exposing a
//! `scoped_room`-internal, test-only read across that exact boundary.

use std::{collections::BTreeSet, sync::Arc};

use hub_core::{
    ids::{AccountId, RoomId},
    room_scoped_operation::SignedRoomScopedOperation,
};
use hub_store::Store;

use crate::HubApp;

use super::{ScopedRoomError, authoring, blocks};

/// ADR 0055 plan slice S27: `scoped_attachment_fetch_tests`' own targeted-dial
/// test spawns accept-only runtimes
/// ([`super::ScopedRoomSessionRuntime::spawn_with_fanout`] with
/// `outbound_target_per_room: 0`) and, sitting outside `scoped_room`, cannot
/// name this `session_runtime`-internal type any other way.
#[cfg(windows)]
pub(crate) use super::session_runtime::ScopedSessionFanout;

/// `room_id`'s complete space-governance-scope operations, exactly what a
/// test importing another store's Space history (a genesis, an invite) into
/// a fresh store needs to hand to
/// [`super::ScopedRoomUseCases::import_operations`] -- the same read
/// `scoped_room::session_runtime_tests`'s own `join_space` reaches
/// directly, being a `scoped_room` descendant itself.
pub(crate) fn space_scope_operations_for_tests(
    store: &Store,
    room_id: RoomId,
) -> Result<Vec<SignedRoomScopedOperation>, ScopedRoomError> {
    authoring::fetch_scope_operations(store, authoring::space_scope(room_id))
}

/// Plan slice S40b: the local account's blocks as every Space surface reads
/// them (`super::blocks`), for `friend_private_decision`'s unblock tests,
/// which sit outside `scoped_room`.
pub(crate) fn blocked_accounts_for_tests(app: &HubApp) -> BTreeSet<AccountId> {
    match blocks::blocked_accounts(app).as_ref() {
        blocks::BlockedAccounts::Known(blocked) => blocked.clone(),
        blocks::BlockedAccounts::Unknown => panic!("test block index is unreadable"),
    }
}

/// `prefix` padded with four-byte characters to the most characters a message
/// text holds ([`hub_core::limits::MESSAGE_TEXT_CHARS`]): the largest text a
/// message may carry after that prefix. With an ASCII prefix it falls short
/// of `CHANNEL_MESSAGE_TEXT_BYTES` by three bytes a prefix character, since
/// the byte bound holds 4,000 four-byte characters exactly.
pub(crate) fn largest_text(prefix: &str) -> String {
    let mut text = prefix.to_owned();
    let rest = hub_core::limits::MESSAGE_TEXT_CHARS.saturating_sub(prefix.chars().count());
    text.extend(std::iter::repeat_n('\u{1f600}', rest));
    text
}

/// `prefix` padded to exactly `bytes` UTF-8 bytes with four-byte characters,
/// then ASCII for the rest: a message text at a byte bound that stays within
/// [`hub_core::limits::MESSAGE_TEXT_CHARS`] characters, as `"x".repeat(bytes)`
/// would not past 4,000 bytes.
pub(crate) fn text_of_bytes(prefix: &str, bytes: usize) -> String {
    let mut text = prefix.to_owned();
    let rest = bytes.saturating_sub(text.len());
    text.extend(std::iter::repeat_n('\u{1f600}', rest / 4));
    text.extend(std::iter::repeat_n('x', rest % 4));
    text
}

thread_local! {
    /// Test-only: authoring skips its own content check, as a modified
    /// client would, so a test can sign what an honest device refuses and
    /// prove every member refuses it too.
    pub(crate) static SKIP_AUTHORING_CHECK: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// Drives the permission worker and its trailing admission pass in synchronous fixtures.
pub(super) fn finish_deferred_index(app: &Arc<HubApp>, room: RoomId) {
    let lock = app.scoped_rooms().room_owner(room).unwrap();
    for _ in 0..128 {
        let step = {
            let _guard = lock.lock().unwrap();
            if !super::index::reconcile_index_upgrade_chunk(app, room).unwrap() {
                continue;
            }
            super::index::reconcile_permission_chunk(app, room).unwrap()
        };
        if !step.pending {
            if !app.scoped_room_runtime.pending_ids(room).is_empty()
                && (step.settled
                    || app
                        .scoped_room_runtime
                        .pending_sweep_due(room, tokio::time::Instant::now()))
            {
                app.scoped_rooms()
                    .import_operations(room, Vec::new(), Vec::new())
                    .unwrap();
            }
            return;
        }
    }
    panic!("fixture permission work did not finish");
}

/// A continuously runnable task can prevent a paused runtime from advancing
/// even its own timeout. Wake it independently without driving simulated time.
pub(super) async fn finishes_in(
    limit: std::time::Duration,
    case: impl std::future::Future<Output = ()>,
) -> bool {
    let (done, cancelled) = std::sync::mpsc::channel::<()>();
    let (alarm, fired) = tokio::sync::oneshot::channel();
    let timer = std::thread::spawn(move || {
        if matches!(
            cancelled.recv_timeout(limit),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ) {
            let _ = alarm.send(());
        }
    });
    let finished = tokio::select! {
        biased;
        _ = fired => false,
        () = Box::pin(case) => true,
    };
    drop(done);
    timer.join().expect("session test timer");
    finished
}

/// Retain the test's protocol deadlines and also bound setup and teardown.
pub(super) async fn bounded_session(case: impl std::future::Future<Output = ()>) {
    let limit = std::time::Duration::from_secs(180);
    assert!(
        finishes_in(limit, case).await,
        "session test exceeded {limit:?} of wall time"
    );
}

#[tokio::test(start_paused = true)]
async fn session_deadline_fires_without_any_virtual_clock_progress() {
    let before = tokio::time::Instant::now();
    let stalled = async {
        loop {
            tokio::task::yield_now().await;
        }
    };
    assert!(!finishes_in(std::time::Duration::from_millis(25), stalled).await);
    assert_eq!(tokio::time::Instant::now(), before);
    assert!(
        finishes_in(
            std::time::Duration::from_secs(5),
            tokio::time::sleep(std::time::Duration::from_secs(3_600))
        )
        .await
    );
}
