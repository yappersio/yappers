//! Per-conversation indexes of stickers this account may send again without
//! uploading another ciphertext.
//!
//! A DM index remembers, per conversation and sticker id, this account's own
//! earlier attachment. A Space index does the same per channel and current key
//! epoch, because an attachment's ciphertext only serves the epoch it was
//! encrypted under. Each is built from the local archive/projection once per
//! process, then only this account's own sends add entries; no page scan runs
//! on a re-send, and no network request is made. At most
//! [`MAX_DM_STICKER_CONVERSATIONS`] DM conversations are kept, least recently
//! used evicted first.

use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard, PoisonError},
};

use hub_core::{
    channel_message_payload::ChannelMessageAttachmentReference,
    direct_message::DirectMessageAttachment,
    ids::{AccountId, DeliveryId, RoomChannelId, RoomId},
};

/// One DM attachment this account may reuse: its marker's sticker id is the
/// map key. A copy loaded from the archive names the delivery to re-check its
/// bytes; a copy remembered from a send just staged is trusted by construction.
#[derive(Clone, Debug)]
pub(crate) struct ReusableDmSticker {
    pub(crate) delivery_id: Option<DeliveryId>,
    pub(crate) attachment: DirectMessageAttachment,
    /// Sends that hold this file right now: its staging send and any send
    /// that reused it before that one finished. A staged file
    /// (`delivery_id` `None`) is reusable only while one of them is live,
    /// and its outgoing pin is released only when the last one fails and no
    /// send was delivered with it.
    pub(crate) users: u32,
}

/// The most DM conversations whose sticker indexes are kept in memory.
pub(crate) const MAX_DM_STICKER_CONVERSATIONS: usize = 64;

#[derive(Default)]
struct DmConversation {
    loaded: bool,
    last_used: u64,
    by_id: BTreeMap<[u8; 32], ReusableDmSticker>,
}

#[derive(Default)]
struct DmIndexState {
    conversations: BTreeMap<(AccountId, AccountId), DmConversation>,
    clock: u64,
}

impl DmIndexState {
    /// The conversation's entry, marked most recently used. A new conversation
    /// evicts the least recently used one once the bound is reached.
    fn entry(&mut self, key: (AccountId, AccountId)) -> &mut DmConversation {
        self.clock = self.clock.wrapping_add(1);
        if !self.conversations.contains_key(&key)
            && self.conversations.len() >= MAX_DM_STICKER_CONVERSATIONS
            && let Some(oldest) = self
                .conversations
                .iter()
                .filter(|(_, conversation)| {
                    conversation.by_id.values().all(|entry| entry.users == 0)
                })
                .min_by_key(|(_, conversation)| conversation.last_used)
                .map(|(key, _)| *key)
        {
            self.conversations.remove(&oldest);
        }
        let clock = self.clock;
        let conversation = self.conversations.entry(key).or_default();
        conversation.last_used = clock;
        conversation
    }
}

/// This account's reusable DM sticker attachments by conversation.
#[derive(Default)]
pub(crate) struct DmStickerReuseIndex {
    state: Mutex<DmIndexState>,
}

impl DmStickerReuseIndex {
    fn state(&self) -> MutexGuard<'_, DmIndexState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the conversation's index has never been loaded in this
    /// process. It is loaded once, then kept current by this account's own
    /// sends; no later message count invalidates it.
    pub(crate) fn needs_load(&self, local: AccountId, peer: AccountId) -> bool {
        !self.state().entry((local, peer)).loaded
    }

    /// Installs the archive scan's entries, keeping any entry a send already
    /// remembered.
    pub(crate) fn install(
        &self,
        local: AccountId,
        peer: AccountId,
        entries: BTreeMap<[u8; 32], ReusableDmSticker>,
    ) {
        let mut state = self.state();
        let conversation = state.entry((local, peer));
        let mut by_id = std::mem::take(&mut conversation.by_id);
        by_id.extend(entries);
        conversation.by_id = by_id;
        conversation.loaded = true;
    }

    /// Takes the reusable file of `sticker_id` for one more send: a file a
    /// delivered DM names, or a staged one whose staging send is still live.
    /// A staged file no live send holds is forgotten. Every claim ends in
    /// [`Self::finish`].
    pub(crate) fn claim(
        &self,
        local: AccountId,
        peer: AccountId,
        sticker_id: &[u8; 32],
    ) -> Option<ReusableDmSticker> {
        let mut state = self.state();
        let by_id = &mut state.entry((local, peer)).by_id;
        let entry = by_id.get_mut(sticker_id)?;
        if entry.delivery_id.is_none() && entry.users == 0 {
            by_id.remove(sticker_id);
            return None;
        }
        entry.users = entry.users.saturating_add(1);
        Some(entry.clone())
    }

    /// Ends one send's hold on `sticker_id`'s file `content_id`: `delivered`
    /// names the DM it went out in, `None` when the send failed or was
    /// dropped. A delivered send makes a staged file a delivered one. Answers
    /// whether the file's outgoing pin is to be released: only when the last
    /// live send failed and no DM was ever delivered with the file, which is
    /// then forgotten too. The conversation's other stickers stay indexed.
    pub(crate) fn finish(
        &self,
        local: AccountId,
        peer: AccountId,
        sticker_id: &[u8; 32],
        content_id: hub_core::ids::ContentId,
        delivered: Option<DeliveryId>,
    ) -> bool {
        let mut state = self.state();
        let Some(conversation) = state.conversations.get_mut(&(local, peer)) else {
            return false;
        };
        let Some(entry) = conversation
            .by_id
            .get_mut(sticker_id)
            .filter(|entry| entry.attachment.content_id == content_id)
        else {
            return false;
        };
        entry.users = entry.users.saturating_sub(1);
        if delivered.is_some() {
            entry.delivery_id = entry.delivery_id.or(delivered);
            return false;
        }
        if entry.users == 0 && entry.delivery_id.is_none() {
            conversation.by_id.remove(sticker_id);
            return true;
        }
        false
    }

    /// Ends one send's hold on a claimed file it cannot use (its pin gone,
    /// or a delivered DM no longer decrypting to it). While another send
    /// still holds the file, the entry stays for that send's own end -- a
    /// staging send still live keeps its entry, or its failure could never
    /// release the pin. Otherwise the entry is forgotten; answers whether its
    /// outgoing pin is to be released (a staged file no DM went out with).
    pub(crate) fn refuse(
        &self,
        local: AccountId,
        peer: AccountId,
        sticker_id: &[u8; 32],
        content_id: hub_core::ids::ContentId,
    ) -> bool {
        let mut state = self.state();
        let Some(conversation) = state.conversations.get_mut(&(local, peer)) else {
            return false;
        };
        let Some(entry) = conversation
            .by_id
            .get_mut(sticker_id)
            .filter(|entry| entry.attachment.content_id == content_id)
        else {
            return false;
        };
        entry.users = entry.users.saturating_sub(1);
        if entry.users > 0 {
            return false;
        }
        let staged = entry.delivery_id.is_none();
        conversation.by_id.remove(sticker_id);
        staged
    }

    /// Remembers an attachment this call just staged for `sticker_id`.
    pub(crate) fn remember(
        &self,
        local: AccountId,
        peer: AccountId,
        sticker_id: [u8; 32],
        entry: ReusableDmSticker,
    ) {
        self.state()
            .entry((local, peer))
            .by_id
            .insert(sticker_id, entry);
    }

    pub(crate) fn forget_conversation(&self, local: AccountId, peer: AccountId) {
        self.state().conversations.remove(&(local, peer));
    }
}

/// One Space attachment this account may reuse in its channel and epoch.
#[derive(Clone, Debug)]
pub(crate) struct ReusableScopedSticker {
    pub(crate) reference: ChannelMessageAttachmentReference,
}

#[derive(Default)]
struct ScopedConversation {
    loaded: bool,
    by_id: BTreeMap<[u8; 32], ReusableScopedSticker>,
}

/// One Space channel's reusable stickers under one key epoch.
type ScopedConversations = BTreeMap<(RoomId, RoomChannelId, [u8; 32]), ScopedConversation>;

/// This account's reusable Space sticker attachments by channel and key epoch.
#[derive(Default)]
pub(crate) struct ScopedStickerReuseIndex {
    conversations: Mutex<ScopedConversations>,
}

impl ScopedStickerReuseIndex {
    fn conversations(&self) -> MutexGuard<'_, ScopedConversations> {
        self.conversations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn needs_load(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        epoch_id: [u8; 32],
    ) -> bool {
        self.conversations()
            .get(&(room_id, channel_id, epoch_id))
            .is_none_or(|conversation| !conversation.loaded)
    }

    pub(crate) fn install(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        epoch_id: [u8; 32],
        entries: BTreeMap<[u8; 32], ReusableScopedSticker>,
    ) {
        let mut conversations = self.conversations();
        // A channel reuses only its current epoch's attachments; older
        // epochs' entries can never be sent again.
        conversations.retain(|(room, channel, epoch), _| {
            *room != room_id || *channel != channel_id || *epoch == epoch_id
        });
        let conversation = conversations
            .entry((room_id, channel_id, epoch_id))
            .or_default();
        let mut by_id = std::mem::take(&mut conversation.by_id);
        by_id.extend(entries);
        conversation.by_id = by_id;
        conversation.loaded = true;
    }

    pub(crate) fn get(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        epoch_id: [u8; 32],
        sticker_id: &[u8; 32],
    ) -> Option<ReusableScopedSticker> {
        self.conversations()
            .get(&(room_id, channel_id, epoch_id))
            .filter(|conversation| conversation.loaded)
            .and_then(|conversation| conversation.by_id.get(sticker_id).cloned())
    }

    pub(crate) fn remember(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        epoch_id: [u8; 32],
        sticker_id: [u8; 32],
        entry: ReusableScopedSticker,
    ) {
        self.conversations()
            .entry((room_id, channel_id, epoch_id))
            .or_default()
            .by_id
            .insert(sticker_id, entry);
    }

    pub(crate) fn remove(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        epoch_id: [u8; 32],
        sticker_id: &[u8; 32],
    ) {
        if let Some(conversation) = self
            .conversations()
            .get_mut(&(room_id, channel_id, epoch_id))
        {
            conversation.by_id.remove(sticker_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dm_index_keeps_at_most_64_conversations() {
        let index = DmStickerReuseIndex::default();
        let conversation = |marker: u8| {
            (
                AccountId::from_bytes([marker; 32]),
                AccountId::from_bytes([marker.wrapping_add(1); 32]),
            )
        };
        for marker in 0..=u8::try_from(MAX_DM_STICKER_CONVERSATIONS).unwrap() {
            let _ = index.needs_load(conversation(marker).0, conversation(marker).1);
        }
        let state = index.state();
        assert_eq!(state.conversations.len(), MAX_DM_STICKER_CONVERSATIONS);
        assert!(
            !state.conversations.contains_key(&conversation(0)),
            "the least recently used conversation is evicted"
        );
        assert!(state.conversations.contains_key(&conversation(
            u8::try_from(MAX_DM_STICKER_CONVERSATIONS).unwrap()
        )));
    }
}
