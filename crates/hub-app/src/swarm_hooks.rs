//! Test-only seams for the bot swarm's spammer bots (`apps/yappers-swarm`,
//! P-SPAM-DEFENSE-2 section 5), compiled only with the `swarm-hooks`
//! feature, which no shipped build enables.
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

use std::sync::atomic::{AtomicU8, Ordering};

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
