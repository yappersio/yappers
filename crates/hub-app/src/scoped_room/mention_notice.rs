//! P-PRESENCE-SCALE D4: direct mention notices. When a message names
//! accounts by name, the mention picker hands their ids to the send, and the
//! author's device tells each of up to [`MENTION_NOTICE_ACCOUNTS`] of them
//! -- current members who read the channel -- that the message exists
//! (`MentionNotice`, frame 47, on the channel's topic): over every session
//! of the Space it holds with the account, at most
//! [`MENTION_NOTICE_DEVICES_PER_ACCOUNT`], or, holding none, after one short
//! dial the session runtime makes for it (`ScopedIntroductions`), the
//! notice waiting here up to [`PENDING_MENTION_MS`] for that session to
//! start. Role and everyone mentions send no notices: those reach their
//! readers with the message itself.
//!
//! A notice is a hint, never a notification. The receiver checks that the
//! session's peer reads the channel and that the channel is one of the
//! Space's, and fetches the message by id from that peer when it does not
//! hold it (`WantOps`). The notification itself comes only from the message
//! the receiver holds and decrypts, its own name matched there, exactly as
//! for any message arriving live, so a notice and the message's own arrival
//! never notify twice, and a notice naming no message, or one that does
//! not mention the receiver, notifies nothing.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    limits::{MENTION_NOTICE_ACCOUNTS, MENTION_NOTICE_DEVICES_PER_ACCOUNT},
    room_scope::derive_room_scope_id,
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind},
    wire::WireVersion,
};

use crate::HubApp;

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, gossip, governance, index,
    sync::{ScopedSyncError, WriterQueue, send_want_ops},
    viewing::channel_of,
    voice_presence::presence_now_ms,
};

/// How long a notice waits for a session with its account to start.
const PENDING_MENTION_MS: u64 = 30_000;

/// The most notices that wait in one room; a further one drops the oldest.
const MAX_PENDING_MENTIONS: usize = 64;

/// The notices waiting for a session with their account, per room (see the
/// module doc). Held by the registry, in memory only.
#[derive(Default)]
pub(super) struct ScopedMentions {
    pending: Mutex<BTreeMap<RoomId, Vec<PendingMention>>>,
}

/// One notice waiting for a session with `account_id`.
struct PendingMention {
    account_id: AccountId,
    frame: RoomScopedFrame,
    until_ms: u64,
}

impl ScopedMentions {
    fn state(&self) -> MutexGuard<'_, BTreeMap<RoomId, Vec<PendingMention>>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Holds `frame` for `account_id` in `room_id` until `now_ms` plus
    /// [`PENDING_MENTION_MS`].
    fn hold(&self, room_id: RoomId, account_id: AccountId, frame: RoomScopedFrame, now_ms: u64) {
        let mut pending = self.state();
        let waiting = pending.entry(room_id).or_default();
        waiting.retain(|mention| now_ms < mention.until_ms);
        if waiting.len() >= MAX_PENDING_MENTIONS {
            waiting.remove(0);
        }
        waiting.push(PendingMention {
            account_id,
            frame,
            until_ms: now_ms.saturating_add(PENDING_MENTION_MS),
        });
    }

    /// The notices still waiting at `now_ms` for `peer` in `room_id`, taken.
    fn take(&self, room_id: RoomId, peer: AccountId, now_ms: u64) -> Vec<RoomScopedFrame> {
        let mut pending = self.state();
        let Some(waiting) = pending.get_mut(&room_id) else {
            return Vec::new();
        };
        let mut taken = Vec::new();
        waiting.retain(|mention| {
            if now_ms >= mention.until_ms {
                return false;
            }
            if mention.account_id == peer {
                taken.push(mention.frame.clone());
                return false;
            }
            true
        });
        if waiting.is_empty() {
            pending.remove(&room_id);
        }
        taken
    }
}

#[cfg(test)]
impl ScopedMentions {
    /// How many notices wait for `account_id` in `room_id`, whatever their time.
    pub(super) fn waiting_for(&self, room_id: RoomId, account_id: AccountId) -> usize {
        self.state().get(&room_id).map_or(0, |waiting| {
            waiting
                .iter()
                .filter(|mention| mention.account_id == account_id)
                .count()
        })
    }
}

/// A session with `peer` in `room_id` started: the notices waiting for it go
/// out on `queue`.
pub(super) fn session_started(
    app: &HubApp,
    room_id: RoomId,
    peer: AccountId,
    queue: &WriterQueue,
) -> Result<(), ScopedSyncError> {
    let Some(now_ms) = presence_now_ms() else {
        return Ok(());
    };
    for frame in app
        .scoped_room_runtime
        .mentions()
        .take(room_id, peer, now_ms)
    {
        queue.enqueue_required(frame)?;
    }
    Ok(())
}

/// Takes the peer's `MentionNotice` naming `operation_id` on `topic` (see
/// the module doc): nothing when the peer does not read `topic` or it is no
/// channel of the Space, and a `WantOps` for the message when this device
/// does not hold it.
pub(super) fn received(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    readers: &gossip::GossipReaders,
    topic: RoomScopeId,
    operation_id: RoomOperationId,
    queue: &WriterQueue,
) -> Result<(), ScopedSyncError> {
    if !readers.reads(peer, &topic) {
        return Ok(());
    }
    let Some(channel) = channel_of(app, room_id, &topic) else {
        return Ok(());
    };
    if !app
        .scoped_room_runtime
        .session_priorities()
        .channel_muted(room_id, channel)
    {
        app.scoped_room_runtime
            .note_pending_mention(room_id, channel, operation_id);
    }
    if index::indexed_content_channel(app.store(), operation_id)?.is_none() {
        send_want_ops(queue, &[operation_id])?;
    }
    Ok(())
}

impl ScopedRoomUseCases {
    /// P-PRESENCE-SCALE D4: tells the accounts `mentioned` names -- the
    /// first [`MENTION_NOTICE_ACCOUNTS`] of them that are current members
    /// reading `channel_id`, the local account left out -- that the message
    /// `operation_id` this device just sent in `channel_id` of `room_id`
    /// names them (see `mention_notice`'s module doc). Best effort: a
    /// notice that reaches nobody leaves the mention to show when the
    /// message arrives.
    pub fn notify_mentions(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        operation_id: RoomOperationId,
        mentioned: &[AccountId],
    ) -> Result<(), ScopedRoomError> {
        let now_ms = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        let mut unique = BTreeSet::new();
        let accounts: Vec<AccountId> = mentioned
            .iter()
            .copied()
            .filter(|account_id| {
                *account_id != local_account_id
                    && unique.insert(*account_id)
                    && state.channel_access(*account_id, channel_id).is_some()
            })
            .take(MENTION_NOTICE_ACCOUNTS)
            .collect();
        let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel_id))?;
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::MentionNotice {
                topic,
                operation_id,
            },
        };
        let runtime = &self.app.scoped_room_runtime;
        let mut unreached = Vec::new();
        for account_id in accounts {
            let queues = runtime.viewing().peer_queues(room_id, account_id);
            if queues.is_empty() {
                runtime
                    .mentions()
                    .hold(room_id, account_id, frame.clone(), now_ms);
                unreached.push(account_id);
                continue;
            }
            for queue in queues.into_iter().take(MENTION_NOTICE_DEVICES_PER_ACCOUNT) {
                if let Err(error) = queue.enqueue_required(frame.clone()) {
                    tracing::debug!(?error, "scoped mention notice: a notice did not encode");
                }
            }
        }
        runtime
            .introductions()
            .request(local_account_id, room_id, unreached);
        Ok(())
    }
}
