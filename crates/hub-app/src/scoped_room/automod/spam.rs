//! AutoMod's spam rules (2026-11-27), judged from stored records alone, so
//! every device holding the same messages holds the same ones, whatever
//! order they arrived in and across restarts. Nothing is kept in memory.
//!
//! - **Rate:** a message is in excess when its author's `rate_count`
//!   previous messages in the channel, by signed timeline position across
//!   its devices, all lie within [`ROOM_AUTOMOD_RATE_WINDOW_MS`] before it:
//!   one ranged read of at most `rate_count` of the author's own timeline
//!   rows (`super::super::index::author_positions_before`).
//! - **Repeat:** a message repeats when its author's `repeat_count - 1`
//!   previous messages in the channel all lie within the repeat window
//!   before it and all carry its text's hash: at most nine point reads of
//!   the hashes the decrypt worker files (`AUTOMOD_FINGERPRINTS`). A previous
//!   message whose hash is not filed yet -- its key or its decryption still
//!   pending -- leaves the verdict waiting rather than guessed: the message
//!   is held until the hash arrives, unless a filed hash already differs.
//!
//! A message stored after a later one re-judges it at the next read: every
//! verdict is a pure function of the stored rows.

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    limits::ROOM_AUTOMOD_RATE_WINDOW_MS,
};
use hub_store::{
    AUTOMOD_FINGERPRINT_BYTES, RoomScopedIndexTable as Table, automod_fingerprints_key,
};

use super::ScopedAutoModReason;
use crate::{
    HubApp,
    scoped_room::{ScopedRoomError, index},
};

/// The short hash of `text` the repeat rule compares.
#[must_use]
pub(in crate::scoped_room) fn text_fingerprint(text: &str) -> [u8; AUTOMOD_FINGERPRINT_BYTES] {
    let mut fingerprint = [0; AUTOMOD_FINGERPRINT_BYTES];
    fingerprint
        .copy_from_slice(&blake3::hash(text.as_bytes()).as_bytes()[..AUTOMOD_FINGERPRINT_BYTES]);
    fingerprint
}

/// The rules one judgement reads.
#[derive(Clone, Copy, Debug)]
pub(super) struct SpamRules {
    pub(super) repeat_count: u8,
    pub(super) repeat_window_seconds: u16,
    pub(super) rate_count: u8,
}

/// Why the message `operation_id` of `channel_id` (a create, or an edit
/// judged at its create's position), whose current text is `text`, is spam
/// under `rules`, if it is (see the module doc). A message this device does
/// not store as a listed create of `account_id` is judged by nothing.
pub(super) fn reasons(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
    operation_id: RoomOperationId,
    text: &str,
    rules: SpamRules,
) -> Result<Vec<ScopedAutoModReason>, ScopedRoomError> {
    let Some((created_at_ms, create_id, author)) =
        index::message_position(app, room_id, operation_id)?
    else {
        return Ok(Vec::new());
    };
    if author != account_id {
        return Ok(Vec::new());
    }
    let topic = index::channel_topic(room_id, channel_id)?;
    let store = app.store();
    let position = (created_at_ms, create_id);
    let mut reasons = Vec::new();
    if rules.repeat_count > 1 {
        let window_ms = u64::from(rules.repeat_window_seconds).saturating_mul(1_000);
        let wanted = usize::from(rules.repeat_count) - 1;
        let previous = index::author_positions_before(
            store,
            topic,
            account_id,
            position,
            created_at_ms.saturating_sub(window_ms),
            wanted,
        )?;
        if previous.len() == wanted {
            let fingerprint = text_fingerprint(text);
            let mut differs = false;
            for (previous_at_ms, previous_id) in previous {
                // A hash still to come (`None`) holds the message until it
                // is known; only a filed hash that differs clears it.
                if store
                    .room_scoped_index_get(
                        Table::AutoModFingerprints,
                        &automod_fingerprints_key(topic, previous_at_ms, previous_id),
                    )?
                    .is_some_and(|held| held.as_slice() != fingerprint.as_slice())
                {
                    differs = true;
                    break;
                }
            }
            if !differs {
                reasons.push(ScopedAutoModReason::Repeat);
            }
        }
    }
    if rules.rate_count > 0 {
        let wanted = usize::from(rules.rate_count);
        let previous = index::author_positions_before(
            store,
            topic,
            account_id,
            position,
            created_at_ms.saturating_sub(ROOM_AUTOMOD_RATE_WINDOW_MS),
            wanted,
        )?;
        if previous.len() == wanted {
            reasons.push(ScopedAutoModReason::Rate);
        }
    }
    Ok(reasons)
}
