//! Read-only conversation metadata is projected only from authenticated held mailbox custody.
use super::super::{MailboxRepository, MailboxResult, schema};
use hub_core::{
    codec::{CanonicalBody, decode_canonical_body},
    ids::{AccountId, DeliveryId, PacketId},
    mailbox::{
        copy::InnerKind,
        inspect::inspect_inner,
        storage_types::{client_parked::ClientParkedMailbox, client_receive::ClientHeldIdentity},
    },
    packet::PacketEnvelope,
    wire::ContentType,
};
use redb::ReadableDatabase;

/// Small read-only metadata from an opaque mailbox packet already durably held.
pub struct MailboxPlaceholder {
    /// Authenticated logical message identity.
    pub logical_id: DeliveryId,
    /// Exact authenticated encrypted packet identity.
    pub packet_id: PacketId,
    /// Signed content label; the UI decides which unknown labels are visible.
    pub content_type: ContentType,
    /// Signed authored time.
    pub created_at_ms: u64,
    /// Original local custody time used for stable oldest-first projection.
    pub received_at_ms: u64,
}
impl MailboxRepository<'_> {
    /// Projects at most the house per-peer parked limit without changing full proof
    /// bytes or claiming semantic effects. Only one bounded encrypted row is decoded
    /// at a time; malformed/future rows never hide independent later placeholders.
    pub fn mailbox_placeholders(
        &self,
        account: AccountId,
        peer: AccountId,
    ) -> MailboxResult<Vec<MailboxPlaceholder>> {
        let database = self.store.database();
        let read = database.begin_read()?;
        let table = read.open_table(crate::schema::PARKED_UNKNOWN)?;
        let held = read.open_table(schema::MAILBOX_RECEIVE_IDENTITIES)?;
        let blocks = read.open_table(crate::schema::ACCOUNT_BLOCK_INTERVALS)?;
        let start = crate::ParkedUnknownKey {
            category: crate::ParkedUnknownCategory::MailboxContent,
            peer,
            parked_at_ms: 0,
            item: [0; 32],
        }
        .encode();
        let end = crate::ParkedUnknownKey {
            category: crate::ParkedUnknownCategory::MailboxContent,
            peer,
            parked_at_ms: u64::MAX,
            item: [255; 32],
        }
        .encode();
        let mut result = Vec::new();
        for item in table
            .range(start.as_slice()..=end.as_slice())?
            .take(crate::MAX_PARKED_UNKNOWN_PER_PEER)
        {
            let (key, value) = item?;
            if value.value().len() > ClientParkedMailbox::MAX_BODY_BYTES + 4 {
                continue;
            }
            let Ok(key) = crate::ParkedUnknownKey::decode(key.value()) else {
                continue;
            };
            let Some((_, bytes)) = crate::parked_unknown::decode_value(value.value()) else {
                continue;
            };
            let Ok(body) = decode_canonical_body::<ClientParkedMailbox>(&bytes) else {
                continue;
            };
            if body.account != account || body.peer != peer || key.peer != peer {
                continue;
            }
            let Ok(inner) = inspect_inner(body.inner.as_slice()) else {
                continue;
            };
            if inner.kind() != InnerKind::PACKET {
                continue;
            }
            let Ok(packet) = decode_canonical_body::<PacketEnvelope>(inner.artifact()) else {
                continue;
            };
            if packet.from_account != peer
                || packet.to_account != account
                || packet.packet_id.as_bytes() != &key.item
            {
                continue;
            }
            let id = super::identity(
                account,
                peer,
                packet.delivery_id,
                packet.delivery_revision,
                InnerKind::PACKET,
            );
            let Some(raw) = held.get(super::held_key(account, &id).as_slice())? else {
                continue;
            };
            let Ok(witness) = decode_canonical_body::<ClientHeldIdentity>(raw.value()) else {
                continue;
            };
            if witness.account != account
                || witness.peer != peer
                || witness.packet_id != Some(packet.packet_id)
                || witness.logical_id != packet.delivery_id
                || witness.revision != packet.delivery_revision
                || witness.kind != InnerKind::PACKET
                || witness.received_at_ms != key.parked_at_ms
                || witness.not_after != inner.not_after()
                || witness.artifact_hash != *blake3::hash(inner.artifact()).as_bytes()
            {
                continue;
            }
            if crate::account_blocks::sent_while_blocked_in(
                &blocks,
                account,
                peer,
                packet.created_at_ms,
            )? {
                continue;
            }
            match crate::message_archive::incoming_history_suppressed(
                &read,
                account,
                peer,
                packet.delivery_id,
                packet.created_at_ms,
                key.parked_at_ms,
            ) {
                Ok(true) => continue,
                Ok(false) => {}
                Err(crate::MessageArchiveStoreError::Store(error)) => return Err(error.into()),
                Err(_) => continue,
            }
            result.push(MailboxPlaceholder {
                logical_id: packet.delivery_id,
                packet_id: packet.packet_id,
                content_type: packet.content_type,
                created_at_ms: packet.created_at_ms,
                received_at_ms: key.parked_at_ms,
            });
        }
        Ok(result)
    }
}
