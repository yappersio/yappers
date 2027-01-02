//! Compact mailbox participation; allocation, authoring and commits remain in the house outbox.
#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use crate::mailbox::send_intent::{
    AuthoredPacket, CompactSend, PacketSendOptions, insert_compact_send_in_write,
};

pub(super) fn prepare_compact(
    envelope: &PacketEnvelope,
    options: Option<PacketSendOptions>,
) -> Result<Option<CompactSend>, OutboxStoreError> {
    options
        .map(|options| {
            CompactSend::packet(envelope, options)
                .map_err(|error| OutboxStoreError::Mailbox(Box::new(error)))
        })
        .transpose()
}

pub(super) fn insert_compact(
    tx: &redb::WriteTransaction,
    draft: Option<&CompactSend>,
    packet: &PacketEnvelope,
) -> Result<(), OutboxStoreError> {
    if let Some(draft) = draft {
        let mut owned = draft.clone();
        if packet.kind == hub_core::wire::PacketKind::FRIEND_DECISION {
            let ticket = crate::mailbox::tickets::load_ticket_in_write(
                tx,
                packet.from_account,
                packet.to_account,
            );
            let ticket = match ticket {
                Ok(ticket) => ticket,
                Err(
                    crate::mailbox::MailboxError::PendingAuthority
                    | crate::mailbox::MailboxError::Unsupported(_)
                    | crate::mailbox::MailboxError::Canonical(
                        hub_core::codec::CanonicalWireError::Unknown(_),
                    ),
                ) => None,
                Err(error) => return Err(OutboxStoreError::Mailbox(Box::new(error))),
            };
            if let Some(ticket) = ticket {
                owned = owned
                    .with_ticket_snapshot(
                        &ticket
                            .stores()
                            .map_err(|error| OutboxStoreError::Mailbox(Box::new(error)))?,
                    )
                    .map_err(|error| OutboxStoreError::Mailbox(Box::new(error)))?;
            }
        }
        match insert_compact_send_in_write(tx, &owned) {
            Ok(_) => {}
            Err(crate::mailbox::MailboxError::Capacity(crate::mailbox::MailboxPool::Metadata)) => {
                crate::mailbox::send_intent::mark_unavailable(tx, draft.key())
                    .map_err(|error| OutboxStoreError::Mailbox(Box::new(error)))?;
            }
            Err(error) => return Err(OutboxStoreError::Mailbox(Box::new(error))),
        }
    }
    Ok(())
}

/// The follow-up shares the exact reply capability activated by the acceptance writer.
pub(super) fn insert_follow_up(
    tx: &redb::WriteTransaction,
    draft: &CompactSend,
    packet: &PacketEnvelope,
) -> Result<(), OutboxStoreError> {
    let prepare = || {
        let ticket = crate::mailbox::tickets::load_ticket_in_write(
            tx,
            packet.from_account,
            packet.to_account,
        )?
        .ok_or(crate::mailbox::MailboxError::PendingAuthority)?;
        let draft = draft
            .after_decision(packet)?
            .with_ticket_snapshot(&ticket.stores()?)?;
        insert_compact_send_in_write(tx, &draft)?;
        tx.open_table(crate::schema::OUTBOX_FOLLOW_UPS)?.insert(
            packet.delivery_id.as_bytes().as_slice(),
            draft.key().encode().as_slice(),
        )?;
        Ok::<_, crate::mailbox::MailboxError>(())
    };
    prepare().map_err(|error| OutboxStoreError::Mailbox(Box::new(error)))
}

impl OutboxRepository<'_> {
    /// Joins a signed relationship decision and compact send metadata in the
    /// existing document/outbox writer, preserving its authority and quota gates.
    pub(crate) fn enqueue_mailbox_relationship<E, F>(
        &self,
        input: crate::mailbox::send_intent::AuthoredRelationshipPacket<'_>,
        entropy: &mut E,
        mut build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        if input.follow_up.is_some()
            && !input.lane.accepted().iter().any(|event| {
                event.unsigned.event_id == input.event
                    && event.unsigned.id_body.event_kind
                        == hub_core::wire::RelationshipEventKind::CONTACT_ACCEPTED
            })
        {
            return Err(OutboxStoreError::EnvelopeMismatch);
        }
        let acceptance = input
            .acceptance
            .map(|plan| {
                input
                    .lane
                    .accepted()
                    .iter()
                    .find(|event| event.unsigned.event_id == input.event)
                    .map(|event| (plan, event))
                    .ok_or(OutboxStoreError::EnvelopeMismatch)
            })
            .transpose()?;
        self.enqueue_new_inner(
            input.sender,
            input.peer,
            entropy,
            |allocation, entropy| {
                let (packet, source) = build(allocation, entropy)?;
                if packet.kind != hub_core::wire::PacketKind::FRIEND_DECISION {
                    return Err(OutboxStoreError::EnvelopeMismatch);
                }
                Ok((packet, Some(source)))
            },
            Some((
                input.sender.account_id,
                input.event,
                input.lane,
                input.records,
                Some(input.growth),
            )),
            Some(input.expected_frontier),
            None,
            Some(EnqueueEffects {
                profile_publication: None,
                archive: None,
                mailbox: Some(input.mailbox),
                acceptance,
                follow_up: input.follow_up,
                dm_history_share: None,
                resync_answer: input.resync_answer,
                owed_app_update: None,
            }),
        )
    }
    pub(crate) fn enqueue_mailbox_message<E, F>(
        &self,
        input: AuthoredPacket<'_>,
        own_history: Option<&crate::mailbox::send_intent::OwnHistoryAuthor<'_>>,
        entropy: &mut E,
        mut build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.enqueue_new_inner(
            input.sender,
            input.peer,
            entropy,
            |allocation, entropy| {
                build(allocation, entropy).map(|(packet, source)| (packet, Some(source)))
            },
            None,
            Some(input.expected_frontier),
            None,
            Some(EnqueueEffects {
                profile_publication: None,
                follow_up: None,
                mailbox: Some(input.mailbox),
                acceptance: None,
                archive: Some(MessageArchiveHook {
                    own_history,
                    local_device: input.local_device,
                    content_type: input.content_type,
                    plaintext: input.plaintext,
                    admitted_at_ms: input.admitted_at_ms,
                    completes: input.completes,
                    carry_to_siblings: input.carry_to_siblings,
                    owed_poll: input.owed_poll,
                }),
                dm_history_share: None,
                resync_answer: false,
                owed_app_update: None,
            }),
        )
    }

    // The optional marker belongs to the same authority-checked enqueue transaction.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn enqueue_mailbox_packet<E, F>(
        &self,
        sender: SenderSelector,
        peer: AccountId,
        expected_frontier: &[GovernanceOpId],
        mailbox: PacketSendOptions,
        profile_publication: Option<crate::ProfileCardPublication>,
        dm_history_share: Option<crate::DmHistoryShareCommit<'_>>,
        owed_app_update: Option<&crate::WebxdcOwedPacket>,
        entropy: &mut E,
        mut build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnMut(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.enqueue_new_inner(
            sender,
            peer,
            entropy,
            |allocation, entropy| {
                let (packet, source) = build(allocation, entropy)?;
                if profile_publication.is_some()
                    && packet.content_type.as_str()
                        != hub_core::profile_card::PROFILE_CARD_CONTENT_TYPE
                {
                    return Err(OutboxStoreError::EnvelopeMismatch);
                }
                Ok((packet, Some(source)))
            },
            None,
            Some(expected_frontier),
            None,
            Some(EnqueueEffects {
                profile_publication,
                follow_up: None,
                archive: None,
                mailbox: Some(mailbox),
                acceptance: None,
                dm_history_share,
                resync_answer: false,
                owed_app_update,
            }),
        )
    }
}

pub(super) fn cancel_compact(
    tx: &redb::WriteTransaction,
    account: AccountId,
    delivery_id: DeliveryId,
    active_revision: u32,
    now_ms: u64,
) -> Result<(), OutboxStoreError> {
    if active_revision >= MAX_REVISIONS_PER_DELIVERY {
        return Err(OutboxStoreError::Corrupt(
            "mailbox cancellation revision bound",
        ));
    }
    for revision in 0..=active_revision {
        crate::mailbox::send_intent::cancel_revision_in_write(
            tx,
            crate::mailbox::send_intent::SendKey {
                account,
                logical_id: delivery_id,
                revision,
                kind: hub_core::mailbox::copy::InnerKind::PACKET,
            },
            now_ms,
        )
        .map_err(|error| OutboxStoreError::Mailbox(Box::new(error)))?;
    }
    Ok(())
}
