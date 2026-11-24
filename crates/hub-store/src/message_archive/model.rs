use hub_core::{
    dm_history::DmHistoryLogId,
    ids::{AccountId, CiphertextBlobHash, ContentId, DeliveryId, DeviceId, PacketId},
};
use hub_crypto::{DeviceKeyBundle, LocalMessageBinding, LocalMessageDirection, SealedLocalMessage};

use crate::{Store, StoreError};

/// The most messages one archive page or account scan returns. The archive keeps every message
/// until the reader removes it; the peer's incoming bytes are its only bound.
pub const MAX_MESSAGE_ARCHIVE_PAGE: usize = 100;

/// What one peer may send into this account's archive: the sealed incoming records plus the
/// ciphertext size their files declare. A sender past it is refused; the account's own messages
/// and outgoing ones are never counted, so a stranger's flood cannot push local history out.
pub const MAX_INCOMING_DM_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;

/// What automatic DM attachment downloads may retain for one sender: the ciphertext their
/// archived files declare. Past it every new file waits for the reader's Download; explicit
/// downloads are never capped.
pub const MAX_AUTOMATIC_DM_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
/// What an archived DM's sealed body holds (test round 1, T29h): the whole
/// canonical plaintext of its content type, extension region included, opened
/// with `hub_crypto::open_local_message_body`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchivedMessageBody {
    /// The whole canonical `hub_core::direct_message::DirectMessage` of a DM
    /// with text and no files.
    Text,
    /// The whole canonical `hub_core::direct_message::DirectMessageAttachments`
    /// of a DM that carries files -- its caption, its files and the keys that
    /// open them -- opened with `hub_crypto::open_local_message_body`.
    Attachments,
    /// The whole canonical `hub_core::direct_message::DirectMessageGif` of a
    /// DM that carries one GIPHY reference.
    Gif,
}

/// #182: where an archived DM came from: a delivery this device admitted as usual, or a copy a
/// friend shared after a restore.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchivedMessageOrigin {
    Delivered,
    FriendCopy,
}

impl ArchivedMessageOrigin {
    /// Whether this record is a friend's shared copy.
    #[must_use]
    pub const fn is_friend_copy(self) -> bool {
        matches!(self, Self::FriendCopy)
    }

    pub(super) const fn code(self) -> u8 {
        match self {
            Self::Delivered => 0,
            Self::FriendCopy => 1,
        }
    }

    pub(super) fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Delivered),
            1 => Some(Self::FriendCopy),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivedMessage {
    pub(super) account_id: AccountId,
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
    pub(super) peer_account_id: AccountId,
    pub(super) direction: LocalMessageDirection,
    pub(super) delivery_id: DeliveryId,
    pub(super) packet_id: PacketId,
    pub(super) created_at_ms: u64,
    pub(super) admitted_at_ms: u64,
    pub(super) archive_seq: u64,
    /// The delivery this DM answers (test round 1, T20), `None` for one that
    /// answers nothing.
    pub(super) reply_to: Option<DeliveryId>,
    /// What `sealed` holds (test round 1, T29h).
    pub(super) body: ArchivedMessageBody,
    /// #182: a delivered message, or a friend's shared copy.
    pub(super) origin: ArchivedMessageOrigin,
    pub(super) sealed: SealedLocalMessage,
}

impl ArchivedMessage {
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub const fn device_id(&self) -> DeviceId {
        self.device_id
    }

    #[must_use]
    pub const fn device_generation(&self) -> u32 {
        self.device_generation
    }

    #[must_use]
    pub const fn peer_account_id(&self) -> AccountId {
        self.peer_account_id
    }

    #[must_use]
    pub const fn direction(&self) -> LocalMessageDirection {
        self.direction
    }

    #[must_use]
    pub const fn delivery_id(&self) -> DeliveryId {
        self.delivery_id
    }

    #[must_use]
    pub const fn packet_id(&self) -> PacketId {
        self.packet_id
    }

    #[must_use]
    pub const fn created_at_ms(&self) -> u64 {
        self.created_at_ms
    }

    #[must_use]
    pub const fn admitted_at_ms(&self) -> u64 {
        self.admitted_at_ms
    }

    /// #182: whether this record is a friend's shared copy rather than a delivery.
    #[must_use]
    pub const fn origin(&self) -> ArchivedMessageOrigin {
        self.origin
    }

    /// #182: whether this record is a friend's shared copy.
    #[must_use]
    pub const fn is_friend_copy(&self) -> bool {
        self.origin.is_friend_copy()
    }

    #[must_use]
    pub const fn archive_seq(&self) -> u64 {
        self.archive_seq
    }

    #[must_use]
    pub const fn reply_to(&self) -> Option<DeliveryId> {
        self.reply_to
    }

    #[must_use]
    pub const fn body(&self) -> ArchivedMessageBody {
        self.body
    }

    #[must_use]
    pub const fn sealed(&self) -> &SealedLocalMessage {
        &self.sealed
    }

    /// This message's place in its conversation's timeline.
    #[must_use]
    pub const fn cursor(&self) -> MessageArchiveCursor {
        MessageArchiveCursor {
            created_at_ms: self.created_at_ms,
            archive_seq: self.archive_seq,
        }
    }

    pub fn binding(
        &self,
        device: &DeviceKeyBundle,
    ) -> Result<LocalMessageBinding, MessageArchiveStoreError> {
        if device.device_id() != self.device_id || device.generation() != self.device_generation {
            return Err(MessageArchiveStoreError::WrongDevice);
        }
        Ok(LocalMessageBinding::new(
            device,
            self.account_id,
            self.peer_account_id,
            self.direction,
            self.delivery_id,
            self.packet_id,
            self.created_at_ms,
            self.admitted_at_ms,
            self.archive_seq,
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageArchiveInsertOutcome {
    Inserted {
        archive_seq: u64,
    },
    AlreadyPresent {
        archive_seq: u64,
    },
    /// Its author deleted the DM for everyone (P-MULTI-DEVICE-DM, D4): a tombstone, or a delete
    /// that waited for it, keeps it out of the archive.
    Deleted,
}

/// The archive sequence an edit overlay's seal is bound under: no record ever takes it, so an
/// overlay never opens as a record, and its seal does not depend on the record it edits.
pub(super) const EDIT_BINDING_SEQ: u64 = u64::MAX;

/// The newest edit of an archived DM (P-MULTI-DEVICE-DM, D4): its new text, sealed with this
/// device's key under the edit's own delivery, packet and time, as an overlay on the untouched
/// record of `target`. For a DM that carries files the text is its new caption.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivedEdit {
    pub(super) account_id: AccountId,
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
    pub(super) peer_account_id: AccountId,
    /// Who wrote the edit, as the DM it edits: only its author edits a DM.
    pub(super) direction: LocalMessageDirection,
    pub(super) target: DeliveryId,
    pub(super) edit_delivery_id: DeliveryId,
    pub(super) edit_packet_id: PacketId,
    pub(super) edited_at_ms: u64,
    pub(super) admitted_at_ms: u64,
    pub(super) sealed: SealedLocalMessage,
}

impl ArchivedEdit {
    #[must_use]
    pub const fn peer_account_id(&self) -> AccountId {
        self.peer_account_id
    }

    #[must_use]
    pub const fn direction(&self) -> LocalMessageDirection {
        self.direction
    }

    #[must_use]
    pub const fn target(&self) -> DeliveryId {
        self.target
    }

    #[must_use]
    pub const fn edit_delivery_id(&self) -> DeliveryId {
        self.edit_delivery_id
    }

    #[must_use]
    pub const fn edit_packet_id(&self) -> PacketId {
        self.edit_packet_id
    }

    #[must_use]
    pub const fn edited_at_ms(&self) -> u64 {
        self.edited_at_ms
    }

    #[must_use]
    pub const fn sealed(&self) -> &SealedLocalMessage {
        &self.sealed
    }

    /// Whether this edit wins over `other` of the same DM: the newer by edit time, then by edit
    /// delivery.
    pub(super) fn supersedes(&self, other: &Self) -> bool {
        (self.edited_at_ms, self.edit_delivery_id.as_bytes())
            > (other.edited_at_ms, other.edit_delivery_id.as_bytes())
    }

    /// The binding the text is sealed under; opened with `hub_crypto::open_local_message`.
    pub fn binding(
        &self,
        device: &DeviceKeyBundle,
    ) -> Result<LocalMessageBinding, MessageArchiveStoreError> {
        if device.device_id() != self.device_id || device.generation() != self.device_generation {
            return Err(MessageArchiveStoreError::WrongDevice);
        }
        Ok(LocalMessageBinding::new(
            device,
            self.account_id,
            self.peer_account_id,
            self.direction,
            self.edit_delivery_id,
            self.edit_packet_id,
            self.edited_at_ms,
            self.admitted_at_ms,
            EDIT_BINDING_SEQ,
        ))
    }
}

/// A place in a conversation's timeline (P-MULTI-DEVICE-DM, D3): messages are ordered by when
/// they were written, then by archive sequence, so a DM a sibling backfills lands among the
/// messages written around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MessageArchiveCursor {
    pub created_at_ms: u64,
    pub archive_seq: u64,
}

/// One newest-first page of a conversation's timeline. `next_before` resumes the older messages,
/// `None` once the oldest was read; `read_through_seq` is in archive sequence, which unread
/// counting keeps (arrival order).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageArchivePage {
    pub messages: Vec<ArchivedMessage>,
    /// The newest edit of each message of the page that has one.
    pub edits: Vec<ArchivedEdit>,
    pub next_before: Option<MessageArchiveCursor>,
    pub read_through_seq: Option<u64>,
    /// Incoming backfill at or before this sibling-synced creation time is already read.
    pub read_through_created_at_ms: Option<u64>,
}

/// A DM a sibling device of the same account holds, copied into this device's archive
/// (P-MULTI-DEVICE-DM, D2): the identity it has on the sibling and the plaintext of its content
/// type, from a `hub_core::dm_history::DmHistoryMessage`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopiedArchiveMessage<'body> {
    /// The sibling device whose DM history log holds it (P-ACCOUNT-LOG D2).
    pub sibling_device_id: DeviceId,
    pub sibling_device_generation: u32,
    pub peer_account_id: AccountId,
    pub direction: LocalMessageDirection,
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub created_at_ms: u64,
    pub content_type: &'body str,
    pub body: &'body [u8],
}

/// One file an archived DM carries, as the archive's audience index keeps it (R-FRIEND-3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArchivedAttachmentRef {
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub content_id: ContentId,
    pub ciphertext_bytes: u64,
}

/// One account that may fetch a DM file from this device (R-FRIEND-3): the conversation peer
/// of an archived DM that carries the file, sent or received, with that file's identity as the
/// DM names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArchivedAttachmentAudience {
    pub peer_account_id: AccountId,
    pub delivery_id: DeliveryId,
    pub direction: LocalMessageDirection,
    pub content_id: ContentId,
    pub ciphertext_bytes: u64,
}

/// The DMs whose files a repaired audience index lost and does not hold again yet: archive
/// sequences after `after_seq` through `through_seq`. hub-app opens them with the device key and
/// hands their files to `MessageArchiveRepository::index_backfilled_attachments`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttachmentIndexBackfill {
    pub after_seq: u64,
    pub through_seq: u64,
}

/// One row of this device's DM history log, with what it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageArchiveHistoryEntry {
    Reaction {
        history_seq: u64,
        reaction: super::reactions::ArchivedReaction,
    },
    /// A DM this device holds: its sealed record, which only this device's key opens.
    Message {
        history_seq: u64,
        message: ArchivedMessage,
    },
    /// The newest edit of a DM this device holds: its sealed overlay.
    Edit {
        history_seq: u64,
        edit: ArchivedEdit,
    },
    /// A DM deleted for everyone.
    Delete {
        history_seq: u64,
        peer_account_id: AccountId,
        target: DeliveryId,
        deleted_at_ms: u64,
    },
    Read {
        history_seq: u64,
        peer_account_id: AccountId,
        through_created_at_ms: u64,
    },
    /// #142: one target's pin register, as its own devices replay it.
    Pin {
        history_seq: u64,
        peer_account_id: AccountId,
        target: DeliveryId,
        pin_delivery_id: DeliveryId,
        actor: AccountId,
        pinned: bool,
        changed_at_ms: u64,
    },
    /// #182: a friend device's local share decision.
    ShareDecision {
        history_seq: u64,
        peer_account_id: AccountId,
        decision: hub_core::dm_history_share::DmHistoryShareDecision,
    },
    /// Polls: a DM poll definition.
    Poll {
        history_seq: u64,
        definition: super::polls::ArchivedPollDefinition,
    },
    /// Polls: one voter's latest state.
    PollVote {
        history_seq: u64,
        vote: super::polls::ArchivedPollVote,
    },
    /// Polls: an author's early end.
    PollEnd {
        history_seq: u64,
        end: super::polls::ArchivedPollEnd,
    },
    /// Note 33, S3: one mini app state update, as its author's own devices replay it. The
    /// row stays sealed; the reader opens it with the device it holds (review H4).
    AppUpdate {
        history_seq: u64,
        peer_account_id: AccountId,
        update: ArchivedAppUpdate,
    },
    /// The account's own newest Space read positions (owner decision 2026-11-21), read from
    /// the read-marker table when the row is served: latest-state, never a log of reads.
    SpaceReads {
        history_seq: u64,
        account_id: AccountId,
        reads: hub_core::sibling_wake::SiblingWakeReads,
    },
}

/// One stored mini app update row a history page names, still sealed with the device's
/// mini app key. A page needs no key; [`Self::open`] needs the device that sealed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivedAppUpdate {
    account: AccountId,
    instance: hub_core::webxdc::WebxdcInstanceId,
    local_serial: u64,
    row: Vec<u8>,
}

impl ArchivedAppUpdate {
    pub(super) const fn new(
        account: AccountId,
        instance: hub_core::webxdc::WebxdcInstanceId,
        local_serial: u64,
        row: Vec<u8>,
    ) -> Self {
        Self {
            account,
            instance,
            local_serial,
            row,
        }
    }

    /// The instance the update belongs to.
    #[must_use]
    pub const fn instance(&self) -> hub_core::webxdc::WebxdcInstanceId {
        self.instance
    }

    /// The update as its author's own devices replay it, opened with `device`'s key.
    pub fn open(
        &self,
        device: &hub_crypto::DeviceKeyBundle,
    ) -> Result<hub_core::webxdc::DirectMessageAppUpdate, MessageArchiveStoreError> {
        let key = hub_crypto::WebxdcStorageKey::for_device(device);
        let update =
            crate::webxdc_state::decode_update(&self.row, &key, self.account, &self.instance)
                .map_err(|_| MessageArchiveStoreError::Corrupt("mini app update row"))?;
        if update.local_serial != self.local_serial {
            return Err(MessageArchiveStoreError::Corrupt("mini app update row"));
        }
        Ok(hub_core::webxdc::DirectMessageAppUpdate {
            version: hub_core::wire::WireVersion::new(),
            instance: self.instance,
            serial: update.author_serial,
            payload: hub_core::bounded::BoundedBytes::new(update.payload)
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            summary: hub_core::bounded::BoundedString::new(update.summary)
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            seen: hub_core::bounded::BoundedVec::new(update.seen)
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            ext: Default::default(),
        })
    }
}

impl MessageArchiveHistoryEntry {
    #[must_use]
    pub const fn history_seq(&self) -> u64 {
        match self {
            Self::Reaction { history_seq, .. }
            | Self::Message { history_seq, .. }
            | Self::Edit { history_seq, .. }
            | Self::Delete { history_seq, .. }
            | Self::Read { history_seq, .. }
            | Self::Pin { history_seq, .. }
            | Self::ShareDecision { history_seq, .. }
            | Self::Poll { history_seq, .. }
            | Self::PollVote { history_seq, .. }
            | Self::PollEnd { history_seq, .. }
            | Self::AppUpdate { history_seq, .. }
            | Self::SpaceReads { history_seq, .. } => *history_seq,
        }
    }
}

/// The rows of this device's DM history log after a sequence, oldest first, read in one
/// transaction: `next_seq` is where the next read resumes, at least the last entry's sequence,
/// and `head_seq` the newest sequence the log allocated, at least `next_seq`. Rows a newer event
/// replaced, or whose DM left the archive, leave gaps.
/// #182: one bounded range read for a share page, and whether the range ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageArchiveTimelinePage {
    pub entries: Vec<MessageArchiveHistoryEntry>,
    pub exhausted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageArchiveHistoryPage {
    pub log_id: DmHistoryLogId,
    pub entries: Vec<MessageArchiveHistoryEntry>,
    pub next_seq: u64,
    pub head_seq: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageArchiveUsage {
    pub total_messages: u64,
    pub total_encoded_bytes: u64,
    pub conversation_messages: u64,
    pub conversation_encoded_bytes: u64,
    /// Ciphertext the peer's archived files declare; the automatic-download budget reads it.
    pub conversation_incoming_attachment_bytes: u64,
}

pub struct MessageArchiveRepository<'store> {
    pub(super) store: &'store Store,
}

impl<'store> MessageArchiveRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }
}

#[derive(Clone)]
pub(super) struct RecordMetadata {
    pub account_id: AccountId,
    pub peer_account_id: AccountId,
    pub delivery_id: DeliveryId,
    pub direction: LocalMessageDirection,
    pub created_at_ms: u64,
    pub archive_seq: u64,
    pub encoded_bytes: u64,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct ConversationUsage {
    pub records: u64,
    pub bytes: u64,
    /// Sealed records the peer sent, and the ciphertext their files declare. Only these count
    /// against [`MAX_INCOMING_DM_ARCHIVE_BYTES`]; the account's own writes are never bounded.
    pub incoming_records: u64,
    pub incoming_bytes: u64,
    pub incoming_attachment_bytes: u64,
}

impl ConversationUsage {
    pub fn remove(&mut self, bytes: u64) -> Result<(), MessageArchiveStoreError> {
        self.records = self
            .records
            .checked_sub(1)
            .ok_or(MessageArchiveStoreError::Corrupt(
                "conversation usage underflow",
            ))?;
        self.bytes = self
            .bytes
            .checked_sub(bytes)
            .ok_or(MessageArchiveStoreError::Corrupt(
                "conversation usage underflow",
            ))?;
        Ok(())
    }

    pub fn add(&mut self, bytes: u64) -> Result<(), MessageArchiveStoreError> {
        self.records = self
            .records
            .checked_add(1)
            .ok_or(MessageArchiveStoreError::Corrupt(
                "conversation usage overflow",
            ))?;
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .ok_or(MessageArchiveStoreError::Corrupt(
                "conversation usage overflow",
            ))?;
        Ok(())
    }

    /// Adds one incoming record and the ciphertext its files declare, refusing a sender past the
    /// per-peer archive bound.
    pub fn add_incoming(
        &mut self,
        bytes: u64,
        attachment_bytes: u64,
    ) -> Result<(), MessageArchiveStoreError> {
        let next_bytes =
            self.incoming_bytes
                .checked_add(bytes)
                .ok_or(MessageArchiveStoreError::Corrupt(
                    "conversation usage overflow",
                ))?;
        let next_attachments = self
            .incoming_attachment_bytes
            .checked_add(attachment_bytes)
            .ok_or(MessageArchiveStoreError::Corrupt(
                "conversation usage overflow",
            ))?;
        if next_bytes.saturating_add(next_attachments) > MAX_INCOMING_DM_ARCHIVE_BYTES {
            return Err(MessageArchiveStoreError::ConversationFull);
        }
        self.incoming_records =
            self.incoming_records
                .checked_add(1)
                .ok_or(MessageArchiveStoreError::Corrupt(
                    "conversation usage overflow",
                ))?;
        self.incoming_bytes = next_bytes;
        self.incoming_attachment_bytes = next_attachments;
        Ok(())
    }

    /// Removes one incoming record and its declared attachment bytes.
    pub fn remove_incoming(
        &mut self,
        bytes: u64,
        attachment_bytes: u64,
    ) -> Result<(), MessageArchiveStoreError> {
        self.incoming_records =
            self.incoming_records
                .checked_sub(1)
                .ok_or(MessageArchiveStoreError::Corrupt(
                    "conversation usage underflow",
                ))?;
        self.incoming_bytes =
            self.incoming_bytes
                .checked_sub(bytes)
                .ok_or(MessageArchiveStoreError::Corrupt(
                    "conversation usage underflow",
                ))?;
        self.incoming_attachment_bytes = self
            .incoming_attachment_bytes
            .checked_sub(attachment_bytes)
            .ok_or(MessageArchiveStoreError::Corrupt(
                "conversation usage underflow",
            ))?;
        Ok(())
    }
}

/// The DM history log's id and the sequence its next row takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LogMeta {
    pub log_id: DmHistoryLogId,
    pub next_seq: u64,
}

impl LogMeta {
    /// The newest sequence the log allocated, 0 for a log that never held a row.
    pub const fn head_seq(&self) -> u64 {
        self.next_seq - 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct GlobalUsage {
    pub next_seq: u64,
    pub last_admitted_at_ms: u64,
    pub records: u64,
    pub bytes: u64,
}

/// Opaque admission result that can be applied without message-body crypto.
pub(crate) struct PreparedMessageArchiveInsert {
    kind: PreparedMessageArchiveInsertKind,
    digest: [u8; 32],
    pending_reactions: Option<super::reactions::PreparedPendingReactions>,
    pending_digest: Option<[u8; 32]>,
    pending_polls: Option<super::polls::PreparedPendingPolls>,
    pending_polls_digest: Option<[u8; 32]>,
    /// Note 33, S3: the mini app instance a DM with app metadata names, written
    /// in the same commit as the DM. Derived from the body, never caller input.
    webxdc: Option<Box<PreparedWebxdcInstance>>,
    /// The device key that seals a waiting mini app update replayed when this DM
    /// creates its instance.
    webxdc_key: Option<hub_crypto::WebxdcStorageKey>,
}

/// The instance row an admitted DM with app metadata writes beside the DM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PreparedWebxdcInstance {
    pub account: AccountId,
    pub instance: hub_core::webxdc::WebxdcInstanceId,
    pub created_by: AccountId,
    pub peer: AccountId,
    pub message_delivery_id: DeliveryId,
    pub salt: hub_core::webxdc::WebxdcSalt,
    pub manifest_name: String,
    pub icon_hash: Option<[u8; 32]>,
    /// BLAKE3 of the plaintext `.xdc` bytes named by the DM's app metadata.
    pub bundle_hash: [u8; 32],
    pub bundle: hub_core::direct_message::DirectMessageAttachment,
    pub created_at_ms: u64,
}

enum PreparedMessageArchiveInsertKind {
    Existing {
        message: ArchivedMessage,
        encoded: Vec<u8>,
    },
    Insert {
        expected_global: GlobalUsage,
        message: ArchivedMessage,
        encoded: Vec<u8>,
        attachments: Vec<ArchivedAttachmentRef>,
    },
    /// #182: a held friend copy replaced in place by an authoritative delivery.
    Replace {
        message: ArchivedMessage,
        encoded: Vec<u8>,
        attachments: Vec<ArchivedAttachmentRef>,
    },
}

/// What a prepared new record writes: the usage it expects, the record, its encoding and the
/// files it carries.
pub(super) struct PreparedRecord<'prepared> {
    pub expected_global: GlobalUsage,
    pub message: &'prepared ArchivedMessage,
    pub encoded: &'prepared [u8],
    pub attachments: &'prepared [ArchivedAttachmentRef],
}

impl PreparedMessageArchiveInsert {
    pub(super) fn existing(message: ArchivedMessage, encoded: Vec<u8>) -> Self {
        let kind = PreparedMessageArchiveInsertKind::Existing { message, encoded };
        let digest = prepared_digest(&kind);
        Self {
            kind,
            digest,
            pending_reactions: None,
            pending_digest: None,
            webxdc: None,
            webxdc_key: None,
            pending_polls: None,
            pending_polls_digest: None,
        }
    }
    pub(super) fn insert(
        expected_global: GlobalUsage,
        message: ArchivedMessage,
        encoded: Vec<u8>,
        attachments: Vec<ArchivedAttachmentRef>,
    ) -> Self {
        let kind = PreparedMessageArchiveInsertKind::Insert {
            expected_global,
            message,
            encoded,
            attachments,
        };
        let digest = prepared_digest(&kind);
        Self {
            kind,
            digest,
            pending_reactions: None,
            pending_digest: None,
            webxdc: None,
            webxdc_key: None,
            pending_polls: None,
            pending_polls_digest: None,
        }
    }

    /// #182: a held friend copy replaced by the authoritative copy at the same archive sequence.
    pub(super) fn replace(
        message: ArchivedMessage,
        encoded: Vec<u8>,
        attachments: Vec<ArchivedAttachmentRef>,
    ) -> Self {
        let kind = PreparedMessageArchiveInsertKind::Replace {
            message,
            encoded,
            attachments,
        };
        let digest = prepared_digest(&kind);
        Self {
            kind,
            digest,
            pending_reactions: None,
            pending_digest: None,
            webxdc: None,
            webxdc_key: None,
            pending_polls: None,
            pending_polls_digest: None,
        }
    }

    pub(super) fn with_pending_reactions(
        mut self,
        plan: super::reactions::PreparedPendingReactions,
    ) -> Result<Self, MessageArchiveStoreError> {
        let message = match &self.kind {
            PreparedMessageArchiveInsertKind::Existing { message, .. }
            | PreparedMessageArchiveInsertKind::Insert { message, .. }
            | PreparedMessageArchiveInsertKind::Replace { message, .. } => message,
        };
        if !plan.matches_record(message) {
            return Err(MessageArchiveStoreError::PreparedStateChanged);
        }
        self.pending_digest = Some(plan.fingerprint()?);
        self.pending_reactions = Some(plan);
        Ok(self)
    }
    pub(super) fn webxdc(&self) -> Option<&PreparedWebxdcInstance> {
        self.webxdc.as_deref()
    }

    /// Note 33, S3: write the DM's mini app instance row in the same commit.
    pub(super) fn with_webxdc(
        mut self,
        webxdc: Option<PreparedWebxdcInstance>,
        key: hub_crypto::WebxdcStorageKey,
    ) -> Self {
        self.webxdc = webxdc.map(Box::new);
        self.webxdc_key = self.webxdc.as_ref().map(|_| key);
        self
    }

    pub(super) fn webxdc_key(&self) -> Option<&hub_crypto::WebxdcStorageKey> {
        self.webxdc_key.as_ref()
    }

    pub(super) fn pending_reactions(&self) -> Option<&super::reactions::PreparedPendingReactions> {
        self.pending_reactions.as_ref()
    }

    pub(super) fn with_pending_polls(
        mut self,
        plan: super::polls::PreparedPendingPolls,
    ) -> Result<Self, MessageArchiveStoreError> {
        let message = match &self.kind {
            PreparedMessageArchiveInsertKind::Existing { message, .. }
            | PreparedMessageArchiveInsertKind::Insert { message, .. }
            | PreparedMessageArchiveInsertKind::Replace { message, .. } => message,
        };
        if !plan.matches_record(message) {
            return Err(MessageArchiveStoreError::PreparedStateChanged);
        }
        self.pending_polls_digest = Some(plan.fingerprint()?);
        self.pending_polls = Some(plan);
        Ok(self)
    }

    pub(super) fn pending_polls(&self) -> Option<&super::polls::PreparedPendingPolls> {
        self.pending_polls.as_ref()
    }

    pub(super) fn is_valid(&self) -> bool {
        self.digest == prepared_digest(&self.kind)
            && self
                .pending_reactions
                .as_ref()
                .map(|plan| plan.fingerprint().ok())
                == self.pending_digest.map(Some)
            && self
                .pending_polls
                .as_ref()
                .map(|plan| plan.fingerprint().ok())
                == self.pending_polls_digest.map(Some)
    }

    pub(super) fn existing_record(&self) -> Option<(&ArchivedMessage, &[u8])> {
        match &self.kind {
            PreparedMessageArchiveInsertKind::Existing { message, encoded } => {
                Some((message, encoded))
            }
            PreparedMessageArchiveInsertKind::Insert { .. }
            | PreparedMessageArchiveInsertKind::Replace { .. } => None,
        }
    }

    /// #182: the held record a replacement writes over, with its new encoding and files.
    pub(super) fn replace_record(&self) -> Option<PreparedRecord<'_>> {
        match &self.kind {
            PreparedMessageArchiveInsertKind::Replace {
                message,
                encoded,
                attachments,
            } => Some(PreparedRecord {
                expected_global: GlobalUsage {
                    next_seq: 0,
                    last_admitted_at_ms: 0,
                    records: 0,
                    bytes: 0,
                },
                message,
                encoded,
                attachments,
            }),
            _ => None,
        }
    }

    pub(super) fn insert_record(&self) -> Option<PreparedRecord<'_>> {
        match &self.kind {
            PreparedMessageArchiveInsertKind::Existing { .. }
            | PreparedMessageArchiveInsertKind::Replace { .. } => None,
            PreparedMessageArchiveInsertKind::Insert {
                expected_global,
                message,
                encoded,
                attachments,
            } => Some(PreparedRecord {
                expected_global: *expected_global,
                message,
                encoded,
                attachments,
            }),
        }
    }
}

fn prepared_digest(kind: &PreparedMessageArchiveInsertKind) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.message-archive-prepared-insert.v1");
    match kind {
        PreparedMessageArchiveInsertKind::Existing { message, encoded } => {
            hasher.update(&[1]);
            update_prepared_message_digest(&mut hasher, message, encoded);
        }
        PreparedMessageArchiveInsertKind::Insert {
            expected_global,
            message,
            encoded,
            attachments,
        } => {
            hasher.update(&[2]);
            hasher.update(&(attachments.len() as u64).to_be_bytes());
            for attachment in attachments {
                hasher.update(attachment.ciphertext_blob_hash.as_bytes());
                hasher.update(attachment.content_id.as_bytes());
                hasher.update(&attachment.ciphertext_bytes.to_be_bytes());
            }
            hasher.update(&expected_global.next_seq.to_be_bytes());
            hasher.update(&expected_global.last_admitted_at_ms.to_be_bytes());
            hasher.update(&expected_global.records.to_be_bytes());
            hasher.update(&expected_global.bytes.to_be_bytes());
            update_prepared_message_digest(&mut hasher, message, encoded);
        }
        PreparedMessageArchiveInsertKind::Replace {
            message,
            encoded,
            attachments,
        } => {
            hasher.update(&[3]);
            hasher.update(&(attachments.len() as u64).to_be_bytes());
            for attachment in attachments {
                hasher.update(attachment.ciphertext_blob_hash.as_bytes());
                hasher.update(attachment.content_id.as_bytes());
                hasher.update(&attachment.ciphertext_bytes.to_be_bytes());
            }
            update_prepared_message_digest(&mut hasher, message, encoded);
        }
    }
    *hasher.finalize().as_bytes()
}

fn update_prepared_message_digest(
    hasher: &mut blake3::Hasher,
    message: &ArchivedMessage,
    encoded: &[u8],
) {
    hasher.update(message.account_id.as_bytes());
    hasher.update(message.device_id.as_bytes());
    hasher.update(&message.device_generation.to_be_bytes());
    hasher.update(message.peer_account_id.as_bytes());
    hasher.update(&[match message.direction {
        LocalMessageDirection::Incoming => 1,
        LocalMessageDirection::Outgoing => 2,
    }]);
    hasher.update(message.delivery_id.as_bytes());
    hasher.update(message.packet_id.as_bytes());
    hasher.update(&message.created_at_ms.to_be_bytes());
    hasher.update(&message.admitted_at_ms.to_be_bytes());
    hasher.update(&message.archive_seq.to_be_bytes());
    hasher.update(&[message.origin.code()]);
    match message.reply_to {
        Some(reply_to) => {
            hasher.update(&[1]);
            hasher.update(reply_to.as_bytes());
        }
        None => {
            hasher.update(&[0]);
        }
    }
    hasher.update(&[match message.body {
        ArchivedMessageBody::Text => 1,
        ArchivedMessageBody::Attachments => 2,
        ArchivedMessageBody::Gif => 3,
    }]);
    hasher.update(&(encoded.len() as u64).to_be_bytes());
    hasher.update(encoded);
}

impl GlobalUsage {
    pub const fn zero() -> Self {
        Self {
            next_seq: 1,
            last_admitted_at_ms: 0,
            records: 0,
            bytes: 0,
        }
    }

    pub fn add(&mut self, bytes: u64) -> Result<(), MessageArchiveStoreError> {
        self.records = self
            .records
            .checked_add(1)
            .ok_or(MessageArchiveStoreError::Corrupt("archive usage overflow"))?;
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .ok_or(MessageArchiveStoreError::Corrupt("archive usage overflow"))?;
        Ok(())
    }

    pub fn remove(&mut self, bytes: u64) -> Result<(), MessageArchiveStoreError> {
        self.records = self
            .records
            .checked_sub(1)
            .ok_or(MessageArchiveStoreError::Corrupt("archive usage underflow"))?;
        self.bytes = self
            .bytes
            .checked_sub(bytes)
            .ok_or(MessageArchiveStoreError::Corrupt("archive usage underflow"))?;
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MessageArchiveStoreError {
    #[error(transparent)]
    Governance(#[from] crate::GovernanceStoreError),
    #[error("reaction target is unavailable in this conversation")]
    ReactionTargetUnavailable,
    #[error("this actor's emoji limit for the target is reached")]
    ReactionAtCapacity,
    #[error("message archive local clock precedes the Unix epoch")]
    Clock,
    #[error("message archive local clock does not fit milliseconds")]
    ClockOutOfRange,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Outbox(Box<crate::OutboxStoreError>),
    #[error(transparent)]
    LocalMessage(#[from] hub_crypto::LocalMessageError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error("message archive accepts only validated generic inline DM envelopes")]
    InvalidEnvelope,
    #[error("message archive plaintext is not a valid bounded DM body")]
    InvalidPlaintext,
    /// A peer's edit dated past this device's clock skew: admissible from `due_at_ms`, until when
    /// a carrier holds it, as a message dated ahead waits for its time.
    #[error("message archive edit is not due before {due_at_ms}")]
    EditNotDue { due_at_ms: u64 },
    #[error("message archive envelope does not select the local device")]
    WrongDevice,
    #[error("message archive conversation selectors are invalid")]
    InvalidConversation,
    /// The peer's retained incoming records and declared file bytes reached the per-sender
    /// bound. The sender may resume after the reader removes older messages.
    #[error("this sender's archived messages reached the per-conversation byte bound")]
    ConversationFull,
    #[error("message archive page request is invalid")]
    InvalidPage,
    #[error("message archive read cursor is invalid")]
    InvalidCursor,
    #[error("message archive history log request is invalid")]
    InvalidHistoryRequest,
    #[error("copied edit without a direction hint needs its original message first")]
    CopiedEditNeedsOriginal,
    #[error("message archive delivery id conflicts with an existing record")]
    DeliveryConflict,
    /// P-MULTI-DEVICE-DM, D4: this device's own edit or delete names no DM of its own in the
    /// conversation.
    #[error("message archive edit or delete names no own message of the conversation")]
    ChangeRefused,
    #[error("message archive sequence allocator is exhausted")]
    SequenceExhausted,
    #[error("message archive prepared admission state changed before apply")]
    PreparedStateChanged,
    #[error("message archive stored record is invalid")]
    InvalidRecord,
    #[error("message archive index is corrupt: {0}")]
    Corrupt(&'static str),
    #[error(transparent)]
    Webxdc(#[from] crate::WebxdcStateError),
}

store_error_from_redb!(MessageArchiveStoreError);
