use std::sync::atomic::Ordering;

use hub_app::{ConversationHistoryPage, ConversationMessage};
use hub_crypto::LocalMessageDirection;
use serde::Serialize;

use super::{
    DesktopState, DesktopStateError, StartupAccount, encode_id, map_device_unlock_error,
    parse_account_id,
};

const CONVERSATION_PAGE_MESSAGES: usize = 50;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationPageResponse {
    revision: u64,
    messages: Vec<ConversationMessageSnapshot>,
    next_before_seq: Option<String>,
    read_through_seq: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConversationMessageSnapshot {
    direction: ConversationDirectionSnapshot,
    peer_account_id: String,
    delivery_id: String,
    packet_id: String,
    created_at_ms: u64,
    admitted_at_ms: u64,
    archive_seq: String,
    text: String,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum ConversationDirectionSnapshot {
    Incoming,
    Outgoing,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkConversationReadResponse {
    revision: u64,
    read_through_seq: String,
}

impl MarkConversationReadResponse {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearConversationHistoryResponse {
    revision: u64,
    removed: u64,
}

impl ClearConversationHistoryResponse {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
}

impl DesktopState {
    pub async fn conversation_page(
        &self,
        peer_account_id: String,
        before_seq: Option<String>,
    ) -> Result<ConversationPageResponse, DesktopStateError> {
        let peer_account_id = parse_account_id(&peer_account_id)?;
        let before_seq = before_seq
            .map(|value| parse_archive_sequence(&value))
            .transpose()?;
        let _operation = self.operations.lock().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        let device = self
            .app
            .unlock_local_device_platform_user()
            .await
            .map_err(map_device_unlock_error)?;
        let page = self.app.message_history().page(
            device.signing_device(),
            identity.account_id(),
            peer_account_id,
            before_seq,
            CONVERSATION_PAGE_MESSAGES,
        );
        device.lock();
        let page = page.map_err(|_| DesktopStateError::MessageHistory)?;
        Ok(ConversationPageResponse::from((self.revision(), page)))
    }

    pub async fn mark_conversation_read(
        &self,
        peer_account_id: String,
        archive_seq: String,
    ) -> Result<MarkConversationReadResponse, DesktopStateError> {
        let peer_account_id = parse_account_id(&peer_account_id)?;
        let archive_seq = parse_archive_sequence(&archive_seq)?;
        let _operation = self.operations.lock().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        let read_through_seq = self
            .app
            .message_history()
            .mark_read_through(identity.account_id(), peer_account_id, archive_seq)
            .map_err(|_| DesktopStateError::MessageHistory)?;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(MarkConversationReadResponse {
            revision,
            read_through_seq: read_through_seq.to_string(),
        })
    }

    pub async fn clear_conversation_history(
        &self,
        peer_account_id: String,
    ) -> Result<ClearConversationHistoryResponse, DesktopStateError> {
        let peer_account_id = parse_account_id(&peer_account_id)?;
        let _operation = self.operations.lock().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        let removed = self
            .app
            .message_history()
            .clear_conversation(identity.account_id(), peer_account_id)
            .map_err(|_| DesktopStateError::MessageHistory)?;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(ClearConversationHistoryResponse { revision, removed })
    }
}

impl From<(u64, ConversationHistoryPage)> for ConversationPageResponse {
    fn from((revision, page): (u64, ConversationHistoryPage)) -> Self {
        Self {
            revision,
            messages: page
                .messages
                .into_iter()
                .map(ConversationMessageSnapshot::from)
                .collect(),
            next_before_seq: page.next_before_seq.map(|value| value.to_string()),
            read_through_seq: page.read_through_seq.map(|value| value.to_string()),
        }
    }
}

impl From<ConversationMessage> for ConversationMessageSnapshot {
    fn from(message: ConversationMessage) -> Self {
        Self {
            direction: message.direction.into(),
            peer_account_id: encode_id(message.peer_account_id.as_bytes()),
            delivery_id: encode_id(message.delivery_id.as_bytes()),
            packet_id: encode_id(message.packet_id.as_bytes()),
            created_at_ms: message.created_at_ms,
            admitted_at_ms: message.admitted_at_ms,
            archive_seq: message.archive_seq.to_string(),
            text: message.text,
        }
    }
}

impl From<LocalMessageDirection> for ConversationDirectionSnapshot {
    fn from(direction: LocalMessageDirection) -> Self {
        match direction {
            LocalMessageDirection::Incoming => Self::Incoming,
            LocalMessageDirection::Outgoing => Self::Outgoing,
        }
    }
}

fn parse_archive_sequence(value: &str) -> Result<u64, DesktopStateError> {
    if value.is_empty()
        || value.starts_with('0')
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(DesktopStateError::InvalidArchiveSequence);
    }
    value
        .parse()
        .map_err(|_| DesktopStateError::InvalidArchiveSequence)
}
