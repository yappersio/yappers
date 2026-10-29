//! Materialization binds typed immutable artifacts to their compact local identity.

use super::*;
use hub_core::{
    bounded::BoundedVec,
    mailbox::{receipt::DeviceReceipt, request::TicketExchange},
    packet::PacketEnvelope,
};

pub(super) struct ArtifactBinding {
    pub(super) targets: Option<BoundedVec<CanonicalBytes<ClientSendTarget, 101>, 32>>,
    pub(super) manifest: Option<[u8; 32]>,
    pub(super) expiry: Option<u64>,
}

pub(super) fn bind(row: &ClientSendRow, bytes: &[u8]) -> MailboxResult<ArtifactBinding> {
    if row.artifact_hash != [0; 32] && row.artifact_hash != *blake3::hash(bytes).as_bytes() {
        return Err(MailboxError::ImmutableConflict);
    }
    match row.kind {
        InnerKind::PACKET | InnerKind::OWN_HISTORY => {
            let packet: PacketEnvelope = decode_canonical_body(bytes)?;
            if packet.from_account != row.account
                || packet.to_account != row.peer
                || packet.delivery_id != row.logical_id
                || packet.delivery_revision != row.revision
                || packet.created_at_ms != row.created_at_ms
                || row.kind == InnerKind::OWN_HISTORY
                    && (packet.from_account != packet.to_account
                        || packet
                            .recipient_key_slots
                            .as_slice()
                            .iter()
                            .any(|slot| slot.target_device == packet.from_device))
            {
                return Err(MailboxError::ImmutableConflict);
            }
            let manifest = *packet.recipient_manifest_id.as_bytes();
            if row.target_manifest != [0; 32] && row.target_manifest != manifest {
                return Err(MailboxError::ImmutableConflict);
            }
            let mut targets = packet
                .recipient_key_slots
                .as_slice()
                .iter()
                .map(|slot| (slot.target_device, slot.target_device_generation))
                .collect::<Vec<_>>();
            targets.sort();
            targets.dedup();
            if !row.targets.is_empty() {
                let existing = row
                    .targets
                    .as_slice()
                    .iter()
                    .map(|target| {
                        let target = target.decode()?;
                        Ok((target.device, target.generation))
                    })
                    .collect::<MailboxResult<Vec<_>>>()?;
                if existing != targets {
                    return Err(MailboxError::ImmutableConflict);
                }
            }
            let targets = BoundedVec::new(
                targets
                    .into_iter()
                    .map(|(device, generation)| {
                        CanonicalBytes::from_value(&ClientSendTarget {
                            device,
                            generation,
                            ext: Default::default(),
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            )
            .map_err(|_| MailboxError::InvalidInput("target snapshot bound"))?;
            Ok(ArtifactBinding {
                targets: Some(targets),
                manifest: Some(manifest),
                expiry: packet.expires_at_ms,
            })
        }
        InnerKind::RECEIPT => {
            let receipt: DeviceReceipt = decode_canonical_body(bytes)?;
            let logical = hub_crypto::mailbox::receipt_logical_id(&receipt.unsigned_bytes()?)?;
            if receipt.recipient != row.account
                || receipt.sender != row.peer
                || logical != *row.logical_id.as_bytes()
                || row.revision != 0
            {
                return Err(MailboxError::ImmutableConflict);
            }
            Ok(ArtifactBinding {
                targets: None,
                manifest: None,
                expiry: None,
            })
        }
        InnerKind::TICKET_EXCHANGE => {
            let exchange: TicketExchange = decode_canonical_body(bytes)?;
            if exchange.sender != row.account
                || exchange.recipient != row.peer
                || exchange.logical_id != row.logical_id
                || row.revision != 0
            {
                return Err(MailboxError::ImmutableConflict);
            }
            Ok(ArtifactBinding {
                targets: None,
                manifest: None,
                expiry: None,
            })
        }
        kind => Err(MailboxError::Unsupported(
            hub_core::codec::UnknownPart::Kind(kind.code()),
        )),
    }
}
