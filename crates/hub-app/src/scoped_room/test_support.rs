//! Cross-module test support for ADR 0055 plan slice S11c's `LocalOnly`
//! real-iroh test (`crate::account_protocol_server::sibling_protocol_tests`),
//! which cannot reach this crate's own `mod authoring`: that module is
//! visible only within `scoped_room` and its descendants, and
//! `account_protocol_server`'s own test module is neither. Mirrors
//! `crate::sync::room_network::test_support`'s own precedent for exposing a
//! `scoped_room`-internal, test-only read across that exact boundary.

use std::collections::BTreeSet;

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_scoped_operation::SignedRoomScopedOperation,
};
use hub_store::Store;

use crate::HubApp;

use super::{ScopedRoomError, authoring, blocks, derived};

/// ADR 0055 plan slice S27: `scoped_attachment_fetch_tests`' own targeted-dial
/// test spawns accept-only runtimes
/// ([`super::ScopedRoomSessionRuntime::spawn_with_fanout`] with
/// `outbound_target_per_room: 0`) and, sitting outside `scoped_room`, cannot
/// name this `session_runtime`-internal type any other way.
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
    blocks::blocked_accounts(app).as_ref().clone()
}

/// SW-1b: leaves the message `create`'s derived rows as a build before an
/// edit derived its create's attachments left them for a winning text-only
/// edit -- without the attachment references -- and the room's repair
/// marker unset, for `scoped_attachment_fetch_tests`, which sit outside
/// `scoped_room`.
pub(crate) fn forget_attachment_references_as_an_older_build_did(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create: RoomOperationId,
) -> Result<(), ScopedRoomError> {
    derived::forget_references_as_an_older_build_did(app, room_id, channel_id, create)
}
