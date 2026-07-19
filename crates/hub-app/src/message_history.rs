use hub_core::ids::{AccountId, DeliveryId, PacketId};
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection, LocalMessageError, open_local_message};
use hub_store::{MessageArchiveStoreError, MessageArchiveUsage};

use crate::HubApp;

/// Decrypted device-local message body and its authenticated visible selectors.
#[derive(Clone, PartialEq, Eq)]
pub struct ConversationMessage {
    pub peer_account_id: AccountId,
    pub direction: LocalMessageDirection,
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub created_at_ms: u64,
    pub admitted_at_ms: u64,
    pub archive_seq: u64,
    pub text: String,
}

/// One bounded newest-first device-local conversation page.
#[derive(Clone, PartialEq, Eq)]
pub struct ConversationHistoryPage {
    pub messages: Vec<ConversationMessage>,
    pub next_before_seq: Option<u64>,
    pub read_through_seq: Option<u64>,
}

pub struct MessageHistoryUseCases<'app> {
    app: &'app HubApp,
}

impl<'app> MessageHistoryUseCases<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    pub fn page(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer: AccountId,
        before_seq: Option<u64>,
        limit: usize,
    ) -> Result<ConversationHistoryPage, MessageHistoryError> {
        let page =
            self.app
                .store()
                .message_archive()
                .page(local_account, peer, before_seq, limit)?;
        let messages = page
            .messages
            .into_iter()
            .map(|message| {
                let binding = message.binding(device)?;
                let text = open_local_message(device, &binding, message.sealed())?;
                Ok(ConversationMessage {
                    peer_account_id: message.peer_account_id(),
                    direction: message.direction(),
                    delivery_id: message.delivery_id(),
                    packet_id: message.packet_id(),
                    created_at_ms: message.created_at_ms(),
                    admitted_at_ms: message.admitted_at_ms(),
                    archive_seq: message.archive_seq(),
                    text,
                })
            })
            .collect::<Result<Vec<_>, MessageHistoryError>>()?;
        Ok(ConversationHistoryPage {
            messages,
            next_before_seq: page.next_before_seq,
            read_through_seq: page.read_through_seq,
        })
    }

    pub fn mark_read_through(
        &self,
        local_account: AccountId,
        peer: AccountId,
        archive_seq: u64,
    ) -> Result<u64, MessageHistoryError> {
        self.app
            .store()
            .message_archive()
            .mark_read_through(local_account, peer, archive_seq)
            .map_err(Into::into)
    }

    pub fn clear_conversation(
        &self,
        local_account: AccountId,
        peer: AccountId,
    ) -> Result<u64, MessageHistoryError> {
        self.app
            .store()
            .message_archive()
            .clear_conversation(local_account, peer)
            .map_err(Into::into)
    }

    pub fn usage(
        &self,
        local_account: AccountId,
        peer: AccountId,
    ) -> Result<MessageArchiveUsage, MessageHistoryError> {
        self.app
            .store()
            .message_archive()
            .usage(local_account, peer)
            .map_err(Into::into)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MessageHistoryError {
    #[error(transparent)]
    Store(#[from] MessageArchiveStoreError),
    #[error(transparent)]
    LocalMessage(#[from] LocalMessageError),
}
