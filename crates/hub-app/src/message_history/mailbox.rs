//! Existing conversation placeholders include authenticated mailbox rows without dropping portable proof.
use super::*;

pub(super) fn placeholders(
    app: &HubApp,
    local_account: AccountId,
    peer: AccountId,
) -> Result<Vec<ConversationPlaceholder>, MessageHistoryError> {
    let rows = app
        .store()
        .parked_unknown(ParkedUnknownCategory::DirectMessageContent, peer)
        .map_err(MessageArchiveStoreError::from)?;
    let mut projected = BTreeMap::new();
    for row in rows {
        let Ok(envelope) = decode_canonical_body::<PacketEnvelope>(&row.bytes) else {
            continue;
        };
        if envelope.to_account == local_account
            && envelope.from_account == peer
            && shows_placeholder(envelope.content_type.as_str())
        {
            projected.insert(
                envelope.packet_id,
                (
                    row.key.parked_at_ms,
                    ConversationPlaceholder {
                        delivery_id: envelope.delivery_id,
                        packet_id: envelope.packet_id,
                        content_type: envelope.content_type.as_str().to_owned(),
                        created_at_ms: envelope.created_at_ms,
                    },
                ),
            );
        }
    }
    let mailbox = app
        .store()
        .mailbox()
        .mailbox_placeholders(local_account, peer)
        .map_err(|error| match error {
            hub_store::mailbox_next::MailboxError::Store(error) => {
                MessageArchiveStoreError::Store(error)
            }
            _ => MessageArchiveStoreError::Corrupt("mailbox placeholder projection failed"),
        })?;
    for row in mailbox {
        if shows_placeholder(row.content_type.as_str()) {
            projected.entry(row.packet_id).or_insert((
                row.received_at_ms,
                ConversationPlaceholder {
                    delivery_id: row.logical_id,
                    packet_id: row.packet_id,
                    content_type: row.content_type.as_str().to_owned(),
                    created_at_ms: row.created_at_ms,
                },
            ));
        }
    }
    let mut rows = projected.into_values().collect::<Vec<_>>();
    rows.sort_by_key(|(at, row)| (*at, row.packet_id));
    Ok(rows.into_iter().map(|(_, row)| row).collect())
}
