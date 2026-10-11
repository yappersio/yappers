//! 6e E3: what a newcomer on probation may post
//! ([`super::member_profiles::on_newcomer_probation`]): for a day after its
//! join, in a Space with a new-member wait in force, no links, no
//! attachments and no more than [`NEWCOMER_MENTIONS`] mentions in a
//! message, and no friend requests to members who are not friends.
//!
//! Content is encrypted, so this cannot be a verdict: the honest composer
//! refuses what probation forbids before anything is signed (here), and
//! every reader shows a newcomer's message accordingly
//! ([`super::ScopedMessageView::newcomer`]): its links as plain text, its
//! attachments not fetched on their own, and no notification for its
//! mentions. A reader judges the author's probation at the message's own
//! lane position, never by current state (`index::moderation`).
//!
//! Links and mentions are read from the text as the desktop reads them: a
//! link is a web address (`http://`, `https://` or `www.`), and a mention
//! is an `@` that starts a word followed by a letter, a digit or `_`.

use hub_core::ids::AccountId;
use hub_room::{GovernanceState, NEWCOMER_MENTIONS, NEWCOMER_PROBATION_MS};

use super::{ScopedRoomError, ScopedRoomUseCases, member_profiles::on_newcomer_probation};

/// What probation forbids a message (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedNewcomerRestriction {
    Links,
    Attachments,
    Mentions,
}

impl ScopedRoomUseCases {
    /// Refuses `text`, which `account_id` is about to send at `now_ms`,
    /// with [`ScopedRoomError::NewcomerProbation`] while the account is on
    /// probation and the text carries a link or too many mentions.
    pub(super) fn refuse_newcomer_text(
        &self,
        state: &GovernanceState,
        account_id: AccountId,
        text: &str,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let restriction = if carries_link(text) {
            ScopedNewcomerRestriction::Links
        } else if mention_count(text) > NEWCOMER_MENTIONS {
            ScopedNewcomerRestriction::Mentions
        } else {
            return Ok(());
        };
        refuse_on_probation(state, account_id, restriction, now_ms)
    }

    /// Refuses a message with attachments `account_id` is about to send at
    /// `now_ms` while the account is on probation.
    pub(super) fn refuse_newcomer_attachments(
        &self,
        state: &GovernanceState,
        account_id: AccountId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        refuse_on_probation(
            state,
            account_id,
            ScopedNewcomerRestriction::Attachments,
            now_ms,
        )
    }
}

fn refuse_on_probation(
    state: &GovernanceState,
    account_id: AccountId,
    restriction: ScopedNewcomerRestriction,
    now_ms: u64,
) -> Result<(), ScopedRoomError> {
    #[cfg(feature = "swarm-hooks")]
    if crate::swarm_hooks::skips(crate::swarm_hooks::SKIP_NEWCOMER_CONTENT) {
        return Ok(());
    }
    if !on_newcomer_probation(state, account_id, now_ms) {
        return Ok(());
    }
    let until_ms = state
        .membership(account_id)
        .and_then(|membership| state.joined_at(membership))
        .map_or(now_ms, |joined_at_ms| {
            joined_at_ms.saturating_add(NEWCOMER_PROBATION_MS)
        });
    Err(ScopedRoomError::NewcomerProbation {
        room_id: state.room_id(),
        restriction,
        until_ms,
    })
}

/// Whether `text` holds a web address.
fn carries_link(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["http://", "https://", "www."]
        .iter()
        .any(|marker| lower.contains(marker))
}

/// How many mentions `text` holds: each `@` that starts a word and is
/// followed by a letter, a digit or `_`.
fn mention_count(text: &str) -> usize {
    let mut count = 0;
    let mut previous: Option<char> = None;
    let mut chars = text.chars().peekable();
    while let Some(current) = chars.next() {
        let starts_word = previous.is_none_or(|before| !is_word_char(before) && before != '.');
        if current == '@' && starts_word && chars.peek().is_some_and(|next| is_word_char(*next)) {
            count += 1;
        }
        previous = Some(current);
    }
    count
}

fn is_word_char(value: char) -> bool {
    value.is_alphanumeric() || value == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_mentions_are_read_as_the_desktop_reads_them() {
        assert!(carries_link("see HTTPS://example.org"));
        assert!(carries_link("www.example.org"));
        assert!(!carries_link("example dot org"));
        assert_eq!(mention_count("@ada @Bob and @cem"), 3);
        assert_eq!(mention_count("@ada @bob @cem @dan"), 4);
        // An address and a lone `@` mention nobody.
        assert_eq!(mention_count("mail@caner.test @ 2 x.@y"), 0);
    }
}
