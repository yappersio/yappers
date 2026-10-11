//! Test-only seams for the bot swarm (`apps/yappers-swarm`): its spammer
//! bots (P-SPAM-DEFENSE-2 section 5) and its fault schedule (audit
//! assurance item AS-2), compiled only with the `swarm-hooks` feature, which
//! no shipped build enables. The network and storage faults live in
//! `hub_net::swarm_hooks` and `hub_store::swarm_hooks`; this module keeps
//! the modified-client switches below and the corrupted backup offer
//! ([`set_corrupt_backup_offers`]).
//!
//! A spammer bot stands for a modified client: it skips refusals an honest
//! client makes before it signs anything, so the swarm can check that every
//! honest receiver enforces the rule on its own. Each switch below names one
//! client-side refusal. All are off until a bot turns them on, and only the
//! swarm's spammer bots do, so a build with the feature behaves exactly as
//! one without it until then.
//!
//! - [`SKIP_PACING`]: `ScopedRoomUseCases::refuse_paced_send` (slow mode,
//!   the per-author rate limit and the new-member wait). Readers judge a
//!   paced create where it rests (`hub_room::content_moderation`).
//! - [`SKIP_NEWCOMER_CONTENT`]: newcomer probation's refusal of links, more
//!   than `NEWCOMER_MENTIONS` mentions and attachments (`probation`).
//!   Readers mark such a message `newcomer` and show it accordingly.
//! - [`SKIP_NEWCOMER_FRIEND_REQUEST`]: newcomer probation's refusal of a
//!   friend request to a Space member who is not a friend
//!   (`AccountShortCodeClient::member_friend_invite`). The member's device
//!   hands a member on probation no friend invite
//!   (`scoped_room::member_profiles`'s `member_invite_for`, R-FRIEND-1), and
//!   does not count one as sharing a Space (`friend_request_policy`).

use std::{
    borrow::Cow,
    sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
};

/// Skip the composer's pacing refusal (see the module doc).
pub const SKIP_PACING: u8 = 1 << 0;
/// Skip newcomer probation's refusal of links, mentions and attachments.
pub const SKIP_NEWCOMER_CONTENT: u8 = 1 << 1;
/// Skip newcomer probation's refusal of a friend request to a member.
pub const SKIP_NEWCOMER_FRIEND_REQUEST: u8 = 1 << 2;
/// Every switch.
pub const ALL: u8 = SKIP_PACING | SKIP_NEWCOMER_CONTENT | SKIP_NEWCOMER_FRIEND_REQUEST;

static MODIFIED_CLIENT: AtomicU8 = AtomicU8::new(0);

/// Sets the client-side refusals this process skips, as a bit set of the
/// constants above (0 restores an honest client).
pub fn set_modified_client(flags: u8) {
    MODIFIED_CLIENT.store(flags & ALL, Ordering::Release);
}

/// The client-side refusals this process skips.
#[must_use]
pub fn modified_client() -> u8 {
    MODIFIED_CLIENT.load(Ordering::Acquire)
}

/// Whether this process skips the refusal `flag` names.
pub(crate) fn skips(flag: u8) -> bool {
    modified_client() & flag != 0
}

static CORRUPT_BACKUP_OFFERS: AtomicBool = AtomicBool::new(false);
static CORRUPTED_OFFERS: AtomicU64 = AtomicU64::new(0);

/// While on, every backup this process offers a backup buddy goes out with
/// one byte flipped: the buddy must refuse it and keep the copy it holds.
pub fn set_corrupt_backup_offers(on: bool) {
    CORRUPT_BACKUP_OFFERS.store(on, Ordering::Release);
}

/// Backup offers corrupted so far in this process.
#[must_use]
pub fn corrupted_backup_offers() -> u64 {
    CORRUPTED_OFFERS.load(Ordering::Acquire)
}

/// The file a backup offer sends: `file`, or a corrupted copy of it.
pub(crate) fn backup_offer(file: &[u8]) -> Cow<'_, [u8]> {
    if !CORRUPT_BACKUP_OFFERS.load(Ordering::Acquire) || file.is_empty() {
        return Cow::Borrowed(file);
    }
    CORRUPTED_OFFERS.fetch_add(1, Ordering::AcqRel);
    let mut corrupted = file.to_vec();
    let last = corrupted.len() - 1;
    corrupted[last] ^= 0x5a;
    Cow::Owned(corrupted)
}
