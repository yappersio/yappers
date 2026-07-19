use hub_core::ids::{AccountId, DeliveryId, DeviceId, PacketId};
use hub_crypto::{DeviceKeyBundle, LocalMessageBinding, LocalMessageDirection, SealedLocalMessage};

use crate::{Store, StoreError};

pub const MAX_MESSAGE_ARCHIVE_RECORDS: u64 = 50_000;
pub const MAX_MESSAGE_ARCHIVE_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_MESSAGES_PER_CONVERSATION: u64 = 10_000;
pub const MESSAGE_ARCHIVE_RETENTION_MS: u64 = 90 * 24 * 60 * 60 * 1_000;
pub const MAX_MESSAGE_ARCHIVE_PAGE: usize = 100;
pub const MESSAGE_ARCHIVE_CONTENT_TYPE: &str = "text/plain; charset=utf-8";

#[derive(Clone, Copy)]
pub(super) struct ArchiveLimits {
    pub total_records: u64,
    pub total_bytes: u64,
    pub conversation_records: u64,
    pub retention_ms: u64,
}

pub(super) const DEFAULT_LIMITS: ArchiveLimits = ArchiveLimits {
    total_records: MAX_MESSAGE_ARCHIVE_RECORDS,
    total_bytes: MAX_MESSAGE_ARCHIVE_BYTES,
    conversation_records: MAX_MESSAGES_PER_CONVERSATION,
    retention_ms: MESSAGE_ARCHIVE_RETENTION_MS,
};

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

    #[must_use]
    pub const fn archive_seq(&self) -> u64 {
        self.archive_seq
    }

    #[must_use]
    pub const fn sealed(&self) -> &SealedLocalMessage {
        &self.sealed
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
    Inserted { archive_seq: u64 },
    AlreadyPresent { archive_seq: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageArchivePage {
    pub messages: Vec<ArchivedMessage>,
    pub next_before_seq: Option<u64>,
    pub read_through_seq: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageArchiveUsage {
    pub total_messages: u64,
    pub total_encoded_bytes: u64,
    pub conversation_messages: u64,
    pub conversation_encoded_bytes: u64,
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
    pub archive_seq: u64,
    pub admitted_at_ms: u64,
    pub encoded_bytes: u64,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct ConversationUsage {
    pub records: u64,
    pub bytes: u64,
}

impl ConversationUsage {
    pub fn add(&mut self, bytes: u64) -> Result<(), MessageArchiveStoreError> {
        self.records = self
            .records
            .checked_add(1)
            .ok_or(MessageArchiveStoreError::QuotaExceeded)?;
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .ok_or(MessageArchiveStoreError::QuotaExceeded)?;
        Ok(())
    }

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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct GlobalUsage {
    pub next_seq: u64,
    pub last_admitted_at_ms: u64,
    pub records: u64,
    pub bytes: u64,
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
            .ok_or(MessageArchiveStoreError::QuotaExceeded)?;
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .ok_or(MessageArchiveStoreError::QuotaExceeded)?;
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
    Store(#[from] StoreError),
    #[error(transparent)]
    LocalMessage(#[from] hub_crypto::LocalMessageError),
    #[error("message archive accepts only validated generic inline UTF-8 text envelopes")]
    InvalidEnvelope,
    #[error("message archive plaintext is not valid bounded UTF-8")]
    InvalidPlaintext,
    #[error("message archive envelope does not select the local device")]
    WrongDevice,
    #[error("message archive conversation selectors are invalid")]
    InvalidConversation,
    #[error("message archive page request is invalid")]
    InvalidPage,
    #[error("message archive read cursor is invalid")]
    InvalidCursor,
    #[error("message archive delivery id conflicts with an existing record")]
    DeliveryConflict,
    #[error("message archive sequence allocator is exhausted")]
    SequenceExhausted,
    #[error("message archive hard quota cannot admit the record")]
    QuotaExceeded,
    #[error("message archive stored record is invalid")]
    InvalidRecord,
    #[error("message archive index is corrupt: {0}")]
    Corrupt(&'static str),
}
