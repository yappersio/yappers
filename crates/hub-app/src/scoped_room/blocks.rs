//! Plan slice S40: blocks in Spaces. A block is the local account's own
//! decision -- a row of the block index its account view writes
//! (P-NO-CAPS D2), the index DMs and the mailbox already refuse a sender by
//! -- and it stays local: nothing is authored, sent or filtered in a Space's governance or
//! sync for it. Only what this device does itself changes:
//!
//! - **Sessions.** The session runtime never dials a device of a blocked
//!   account, and ends a live session with it once the block lands. Its
//!   inbound handshake is refused as a stranger's to the Space is -- the
//!   same `UNAUTHORIZED` close, at the same step, after the same governance
//!   read, before this device says anything of itself -- so its dialer backs
//!   off as from any peer that will not have it. The join exchange with a
//!   blocked issuer or joiner is refused the same way. After an unblock the
//!   next reconcile pass dials it again. The Space still converges: every
//!   other member relays what the blocked member writes and what it is
//!   sent.
//! - **Messages.** Every message view -- a page, a search result, a pinned
//!   item -- carries `blocked_author`; the content stays readable, and the
//!   UI collapses it.
//! - **Voice** (ADR 0055 decision 52): a blocked member stays in the channel
//!   and its links stay, but this device drops its frames, a local mute, and
//!   its participant row carries `blocked` for the notice. Nothing is sent
//!   to anyone.
//! - **Presence and typing** from a blocked account are filtered: its
//!   presence reads as a member's that hides its status, and it is never
//!   shown typing.
//! - **Yapps** (owner decision 2026-11-26): a block never filters a shared
//!   Yapp's state or realtime: a blocked member's app updates apply and its
//!   frames are delivered and forwarded like anyone's, so the state stays one
//!   for every member. It only hides the card's summary line from that
//!   author. A Yapp is never told who is blocked: blocks are private, and an
//!   app could send the list to every member.
//!
//! ## What a blocked account can still infer
//!
//! Nothing here tells it of the block, but a Space's other members relay
//! the blocker's presence and operations to it, so it may see the blocker
//! online, writing and in a voice channel while its own device never holds
//! a session with the blocker's. A peer it cannot reach, one whose session
//! cap is full and one that has not admitted it yet look alike from its
//! side, yet over time the pattern can suggest a block. Hiding that would
//! take filtering the Space's sync, which a block never does.
//!
//! ## The cached set
//!
//! Every check above reads [`blocked_accounts`]: the set as last read from
//! the block index of the local account's current account view, shared
//! behind an `Arc`, so a check costs one lock and one lookup, never a store
//! read. Every change of the account view -- a block authored here, one a
//! sibling's account sync brought -- publishes the local account's `AccountProjection`
//! invalidation, and publishing one marks the set stale before anyone hears
//! of it (`HubApp::publish_state_invalidation`), so the next check reads it
//! again, once, whoever asks. A read that raced an invalidation is used but
//! never kept. Nor is a read that failed: the set last read stands -- an
//! error never lifts a block -- and the next check reads again. Before any
//! successful read, peer sharing and presence are deferred.

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use hub_core::ids::AccountId;

use crate::{HubApp, StateInvalidation, StateInvalidationScope};

/// A cold read failure denies every peer until the index can be read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::scoped_room) enum BlockedAccounts {
    #[default]
    Unknown,
    Known(BTreeSet<AccountId>),
}

impl BlockedAccounts {
    pub(in crate::scoped_room) fn contains(&self, peer: &AccountId) -> bool {
        match self {
            Self::Unknown => true,
            Self::Known(blocked) => blocked.contains(peer),
        }
    }

    pub(in crate::scoped_room) fn is_empty(&self) -> bool {
        matches!(self, Self::Known(blocked) if blocked.is_empty())
    }
}

impl From<BTreeSet<AccountId>> for BlockedAccounts {
    fn from(blocked: BTreeSet<AccountId>) -> Self {
        Self::Known(blocked)
    }
}

/// The local account's blocks as last read (see the module doc). Held by
/// `registry::ScopedRoomRuntime`.
#[derive(Default)]
pub(crate) struct ScopedBlocks {
    state: Mutex<BlocksState>,
}

#[derive(Default)]
struct BlocksState {
    /// Moves on with every [`ScopedBlocks::invalidate`].
    generation: u64,
    /// The set as read while `generation` was the first value; stale once
    /// it moved on.
    read: Option<(u64, Arc<BlockedAccounts>)>,
    /// Test-only: the set a read finds instead of the account view's.
    #[cfg(test)]
    set_for_test: Option<BTreeSet<AccountId>>,
    /// Test-only: every read fails, as when the account view does not read.
    #[cfg(test)]
    fail_reads_for_test: bool,
}

impl ScopedBlocks {
    fn state(&self) -> MutexGuard<'_, BlocksState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Marks the set stale: the local account's contacts may have changed.
    /// `HubApp::publish_state_invalidation` calls this for every
    /// `AccountProjection` invalidation before publishing it, so whoever it
    /// wakes reads the new set.
    pub(crate) fn invalidate(&self) {
        let mut state = self.state();
        state.generation = state.generation.wrapping_add(1);
    }
}

/// Every account the local account blocked, as its current account view
/// has it; read again only after an invalidation (see the module doc). While
/// the account view does not read, the set last read stands and every check
/// reads again; unknown before any read worked.
pub(super) fn blocked_accounts(app: &HubApp) -> Arc<BlockedAccounts> {
    let blocks = app.scoped_room_runtime.blocks();
    let (generation, last_read) = {
        let state = blocks.state();
        match &state.read {
            Some((read_at, blocked)) if *read_at == state.generation => {
                return Arc::clone(blocked);
            }
            read => (
                state.generation,
                read.as_ref().map(|(_, blocked)| Arc::clone(blocked)),
            ),
        }
    };
    let Some(blocked) = read_blocked_accounts(app) else {
        return last_read.unwrap_or_default();
    };
    let blocked = Arc::new(BlockedAccounts::Known(blocked));
    let mut state = blocks.state();
    if state.generation == generation {
        state.read = Some((generation, Arc::clone(&blocked)));
    }
    blocked
}

/// Whether the local account blocked `account_id`.
pub(crate) fn is_blocked(app: &HubApp, account_id: AccountId) -> bool {
    blocked_accounts(app).contains(&account_id)
}

/// Whether `invalidation` may change what [`blocked_accounts`] reads: the
/// local account's `AccountProjection`.
pub(super) fn changes_blocks(
    invalidation: &StateInvalidation,
    local_account_id: AccountId,
) -> bool {
    invalidation.account_id == local_account_id
        && invalidation
            .scopes
            .as_slice()
            .contains(&StateInvalidationScope::AccountProjection)
}

/// Reads the blocked accounts from the block index of the local account's
/// current account view, rebuilding a stale one first
/// (`HubApp::current_account_view`): `None` when either does not read.
/// Until the local identity reads, peer sharing is deferred too.
fn read_blocked_accounts(app: &HubApp) -> Option<BTreeSet<AccountId>> {
    #[cfg(test)]
    {
        let state = app.scoped_room_runtime.blocks().state();
        if state.fail_reads_for_test {
            return None;
        }
        if let Some(blocked) = &state.set_for_test {
            return Some(blocked.clone());
        }
    }
    let account_id = app.scoped_room_runtime.local_account_id(app.store()).ok()?;
    if let Err(error) = app.current_view(account_id) {
        tracing::warn!(
            ?error,
            "scoped blocks: the account view did not read; the blocks last read stand"
        );
        return None;
    }
    match app.store().account_blocks(account_id) {
        Ok(blocks) => Some(blocks.into_keys().collect()),
        Err(error) => {
            tracing::warn!(
                ?error,
                "scoped blocks: the block index did not read; the blocks last read stand"
            );
            None
        }
    }
}

/// Test-only: the local account of `app` blocks exactly `blocked` from now
/// on, as if its account view said so, and the change is announced as a
/// real block's is -- the session runtime and the voice links react to it.
/// A block authored for real is a signed account-core record and a rebuilt
/// account view, which these tests skip.
#[cfg(test)]
pub(super) fn set_blocked_for_test(app: &HubApp, blocked: &[AccountId]) {
    app.scoped_room_runtime.blocks().state().set_for_test = Some(blocked.iter().copied().collect());
    let account_id = app
        .scoped_room_runtime
        .local_account_id(app.store())
        .expect("a local account");
    app.notify_account_state_changed(account_id);
}

/// Test-only: while `fail`, every read of `app`'s blocks fails, as when the
/// account view does not read.
#[cfg(test)]
pub(super) fn fail_reads_for_test(app: &HubApp, fail: bool) {
    app.scoped_room_runtime.blocks().state().fail_reads_for_test = fail;
}
