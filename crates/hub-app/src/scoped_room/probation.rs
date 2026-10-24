//! 6e E3: what a newcomer on probation may post
//! ([`super::member_profiles::on_newcomer_probation`]): for a day after its
//! join, in a Space with a new-member wait in force, no links, no
//! attachments and no more than [`NEWCOMER_MENTIONS`] mentions in a
//! message, and no friend requests to members who are not friends.
//!
//! Content is encrypted, so this cannot be a verdict: the honest composer
//! refuses what probation forbids before content is signed (here), and
//! every reader shows a newcomer's message accordingly
//! ([`super::ScopedMessageView::newcomer`]): its links as plain text, its
//! attachments not fetched on their own, and no notification for its
//! mentions. A reader judges the author's probation at the message's own
//! lane position, never by current state (`index::moderation`).
//!
//! Links and mentions are read from the text as the desktop reads them: a
//! link is a web address (`http://`, `https://` or `www.`), and a mention
//! is an `@` that starts a word followed by a letter, a digit or `_`.

use hub_core::{ids::RoomId, room_scope::RoomScopeIdBody};
use hub_crypto::DeviceKeyBundle;
use hub_room::{LaneChainId, NEWCOMER_MENTIONS};

use super::{
    ScopedMessageView, ScopedRoomError, ScopedRoomUseCases, authoring, governance, index,
    member_profiles::on_newcomer_probation, voice_presence::presence_now_ms,
};

/// What probation forbids a message (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedNewcomerRestriction {
    Links,
    Attachments,
    Mentions,
}

impl ScopedRoomUseCases {
    /// Refuses text using the reader's judgment at its signed position.
    pub(super) fn refuse_newcomer_text(
        &self,
        room_id: RoomId,
        text: &str,
        until: impl FnOnce() -> Result<Option<u64>, ScopedRoomError>,
    ) -> Result<(), ScopedRoomError> {
        let restriction = if carries_link(text) {
            ScopedNewcomerRestriction::Links
        } else if mention_count(text) > NEWCOMER_MENTIONS {
            ScopedNewcomerRestriction::Mentions
        } else {
            return Ok(());
        };
        refuse_on_probation(room_id, until()?, restriction)
    }

    /// File safety, newcomer rule: whether `view`'s author was a newcomer on
    /// probation when it sent the message and still is. While it is, a reader
    /// holds back its risky files ([`crate::newcomer_risky_file`]): no
    /// download, preview or save. An honest newcomer sends no files at all
    /// (below); this guards readers against a client that does.
    pub fn newcomer_holds_files(
        &self,
        room_id: RoomId,
        view: &ScopedMessageView,
    ) -> Result<bool, ScopedRoomError> {
        // An unreadable clock holds the file rather than releasing it.
        match presence_now_ms() {
            Some(now_ms) => self.newcomer_holds_files_at(room_id, view, now_ms),
            None => Ok(view.newcomer),
        }
    }

    /// [`Self::newcomer_holds_files`] at `now_ms`.
    pub(super) fn newcomer_holds_files_at(
        &self,
        room_id: RoomId,
        view: &ScopedMessageView,
        now_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        if !view.newcomer {
            return Ok(false);
        }
        let state = governance::state(&self.app, room_id)?;
        Ok(on_newcomer_probation(
            &state,
            view.author_account_id,
            now_ms,
        ))
    }

    /// Refuses attachments using the same signed-position judgment.
    pub(super) fn refuse_newcomer_attachments(
        &self,
        room_id: RoomId,
        until_ms: Option<u64>,
    ) -> Result<(), ScopedRoomError> {
        refuse_on_probation(room_id, until_ms, ScopedNewcomerRestriction::Attachments)
    }

    /// Called after the real lane anchor is prepared, before signing content.
    pub(super) fn authoring_newcomer_until(
        &self,
        device: &DeviceKeyBundle,
        writer: RoomScopeIdBody,
        now_ms: u64,
    ) -> Result<Option<u64>, ScopedRoomError> {
        let missing = || ScopedRoomError::Pending { missing: 1 };
        let lane = LaneChainId {
            channel_id: writer.channel_id.ok_or_else(missing)?,
            account_id: writer.subject_account_id.ok_or_else(missing)?,
            membership: writer.authority_grant_id.ok_or_else(missing)?,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let (seq, _) = authoring::next_author_step(
            self.app.store(),
            writer,
            lane.account_id,
            lane.device_id,
            lane.device_generation,
        )?;
        index::moderation::newcomer_until_at(&self.app, writer.room_id, lane.at(seq), now_ms)
    }
}

fn refuse_on_probation(
    room_id: RoomId,
    until_ms: Option<u64>,
    restriction: ScopedNewcomerRestriction,
) -> Result<(), ScopedRoomError> {
    #[cfg(feature = "swarm-hooks")]
    if crate::swarm_hooks::skips(crate::swarm_hooks::SKIP_NEWCOMER_CONTENT) {
        return Ok(());
    }
    let Some(until_ms) = until_ms else {
        return Ok(());
    };
    Err(ScopedRoomError::NewcomerProbation {
        room_id,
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
