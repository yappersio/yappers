//! Delivery evidence for the retained conversation window, independent of activity retention.
use super::*;
use hub_core::ids::DeliveryId;

/// Matches the desktop's bounded retained conversation window.
pub const MAX_MESSAGE_DELIVERY_QUERY: usize = 800;

/// Current local delivery evidence for one archived outgoing DM.
pub struct MessageDelivery {
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub state: NetworkActivityState,
    pub local_delivery: Option<LocalDeliveryDetails>,
}

impl NetworkActivityUseCases<'_> {
    /// Point reads for the loaded messages; never scans the global activity log.
    pub fn message_deliveries(
        &self,
        account: AccountId,
        peer: AccountId,
        ids: &[DeliveryId],
    ) -> Result<Vec<MessageDelivery>, ActivityQueryError> {
        if ids.len() > MAX_MESSAGE_DELIVERY_QUERY {
            return Err(ActivityQueryError::InvalidMessageLimit);
        }
        let repository = self.app.store().outbox();
        let mut result = Vec::with_capacity(ids.len());
        for &id in ids {
            let Some(message) = self.app.store().message_archive().message(account, id)? else {
                continue;
            };
            if message.peer_account_id() != peer
                || message.direction() != hub_crypto::LocalMessageDirection::Outgoing
            {
                continue;
            }
            let status = repository.status(id).map_err(NetworkActivityError::from)?;
            let fact = if let Some(status) = status {
                let receipt = repository
                    .archived_received_receipt_identity(id)
                    .map_err(NetworkActivityError::from)?;
                let pending = repository.get(id).map_err(NetworkActivityError::from)?;
                let revision = if let Some(pending) = pending {
                    let envelope = &pending.envelope;
                    if status.state != OutboxState::Pending
                        || envelope.from_account != account
                        || envelope.to_account != peer
                        || !crate::message_history::is_direct_message_packet(envelope)
                    {
                        return Err(
                            NetworkActivityError::ConflictingDelivery { delivery_id: id }.into(),
                        );
                    }
                    if status.attempt_count != pending.attempt_count
                        || status.next_retry_at_ms != pending.next_retry_at_ms
                    {
                        return Err(NetworkActivityError::InconsistentOutbox.into());
                    }
                    envelope.delivery_revision
                } else {
                    if status.state == OutboxState::Pending {
                        return Err(NetworkActivityError::InconsistentOutbox.into());
                    }
                    receipt.map_or(0, |receipt| receipt.delivery_revision)
                };
                self.outgoing_fact(account, id, revision, status, receipt)?
            } else {
                None
            };
            result.push(MessageDelivery {
                delivery_id: id,
                packet_id: message.packet_id(),
                state: project_state(ActivityDirection::SENT, fact),
                local_delivery: match fact {
                    Some(LocalActivityFact::Outbox {
                        status,
                        mailbox_stored,
                        progress,
                        ..
                    }) => Some(local_delivery_details(status, mailbox_stored, progress)),
                    _ => None,
                },
            });
        }
        Ok(result)
    }
}
