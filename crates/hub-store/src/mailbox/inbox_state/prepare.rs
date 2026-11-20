//! Crypto and local encryption run before the durable writer transaction.

use super::super::{MailboxError, MailboxRepository, MailboxResult};
use super::{PreparedReceive, ReceiveContent, ReceiveInput, types::Effect};
use hub_core::mailbox::{
    copy::InnerKind, inbox::AckDisposition, storage_types::client_receive::ClientHeldIdentity,
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, LocalMessageDirection,
    mailbox::{AuthenticatedArtifact, verify_packet_artifact},
};

impl MailboxRepository<'_> {
    /// Authenticates the author before decryption, prepares the existing archive
    /// effect outside the writer, and derives all matching IDs from signed packet
    /// metadata. A future unaddressable artifact remains quarantine work, never ACK.
    pub fn prepare_receive(
        &self,
        input: ReceiveInput<'_>,
        device: &DeviceKeyBundle,
        entropy: &mut impl EntropySource,
    ) -> MailboxResult<PreparedReceive> {
        self.prepare_receive_with_keys(input, device, &[], entropy)
    }

    /// Uses bounded retained keys only for a signed slot naming this same local
    /// device and generation. Current local lifecycle still selects `device`.
    pub fn prepare_receive_with_keys(
        &self,
        input: ReceiveInput<'_>,
        device: &DeviceKeyBundle,
        retained: &[&DeviceKeyBundle],
        entropy: &mut impl EntropySource,
    ) -> MailboxResult<PreparedReceive> {
        let now_ms = input.now_ms;
        self.prepare_receive_mode(input, device, retained, entropy, None, now_ms)
    }

    /// Reopens an immutable locally quarantined packet at its original observation
    /// time while current authority, semantic controls and new receipt work use
    /// the present clock. This never renews the original Inner/ACK deadline.
    pub fn prepare_receive_retry(
        &self,
        input: ReceiveInput<'_>,
        device: &DeviceKeyBundle,
        retained: &[&DeviceKeyBundle],
        entropy: &mut impl EntropySource,
        current_now_ms: u64,
    ) -> MailboxResult<PreparedReceive> {
        if input.now_ms > current_now_ms {
            return Err(MailboxError::InvalidInput(
                "receive observation is in the future",
            ));
        }
        self.prepare_receive_mode(input, device, retained, entropy, None, current_now_ms)
    }

    /// Reinterprets a proof-bearing parked packet under current local/author
    /// authority. Original acceptance time preserves its immutable expiry; no
    /// transport ACK or outward receipt can be created by this closed mode.
    pub fn prepare_receive_replay(
        &self,
        parked: &super::super::parked::ParkedMailbox,
        device: &DeviceKeyBundle,
        retained: &[&DeviceKeyBundle],
        entropy: &mut impl EntropySource,
        content: ReceiveContent,
    ) -> MailboxResult<PreparedReceive> {
        let witness = parked.replay_witness()?;
        let header = parked.header()?;
        let inner = parked.inner()?;
        let input = ReceiveInput {
            account: parked.account(),
            peer: parked.peer(),
            store: parked.store(),
            header: &header,
            inner: &inner,
            copy_keys: &[],
            now_ms: parked.accepted_at_ms(),
            receipt_delay_ms: 5000,
            content,
        };
        let prepared = self.prepare_receive_mode(
            input,
            device,
            retained,
            entropy,
            Some(witness),
            parked.accepted_at_ms(),
        )?;
        if prepared.held.packet_id != Some(parked.packet_id()) {
            return Err(MailboxError::ImmutableConflict);
        }
        Ok(prepared)
    }

    fn prepare_receive_mode(
        &self,
        input: ReceiveInput<'_>,
        device: &DeviceKeyBundle,
        retained: &[&DeviceKeyBundle],
        entropy: &mut impl EntropySource,
        replay: Option<super::super::parked::ParkedReplayWitness>,
        effect_now_ms: u64,
    ) -> MailboxResult<PreparedReceive> {
        if retained.len() > 32 {
            return Err(MailboxError::InvalidInput("retained receive key bound"));
        }
        let local = self.local_receive_witness(input.account, device)?;
        if input.inner.kind() != InnerKind::PACKET {
            return Err(MailboxError::InvalidInput("packet receive effect required"));
        }
        if input.header.not_after != input.inner.not_after()
            || (replay.is_none() && !(1..=2).contains(&input.copy_keys.len()))
            || !(5000..=30000).contains(&input.receipt_delay_ms)
        {
            return Err(MailboxError::InvalidInput("receive bounds"));
        }
        let evidence = input
            .inner
            .authority()
            .ok_or(MailboxError::PendingAuthority)?
            .decode()?;
        let certificate = evidence.certificate.decode()?;
        let witness = self.control_authority_snapshot(
            input.account,
            input.peer,
            certificate.device_id,
            certificate.device_generation,
        )?;
        let fingerprint = witness.as_ref().map(|w| w.fingerprint());
        let revoked = witness.as_ref().is_some_and(|w| w.known_revoked());
        let artifact = match verify_packet_artifact(
            &evidence,
            input.inner.artifact(),
            input.peer,
            input.account,
            super::super::control::certified_revocation(&certificate, revoked),
        )? {
            AuthenticatedArtifact::Known(artifact) => artifact,
            AuthenticatedArtifact::Unknown(artifact) => {
                return Err(MailboxError::Unsupported(artifact.unknown()));
            }
        };
        let packet = artifact.packet();
        let mut acks = if replay.is_none() {
            super::derive_ack_rows(&input, packet.delivery_id, packet.delivery_revision)?
        } else {
            Vec::new()
        };
        let held = ClientHeldIdentity {
            account: input.account,
            peer: input.peer,
            logical_id: packet.delivery_id,
            revision: packet.delivery_revision,
            kind: input.inner.kind(),
            packet_id: Some(packet.packet_id),
            artifact_hash: *blake3::hash(input.inner.artifact()).as_bytes(),
            not_after: input.inner.not_after(),
            received_at_ms: input.now_ms,
            ext: Default::default(),
        };
        // Every peer-authored packet, including non-DM content, observes the
        // same authenticated historical block interval and writer recheck.
        let dm_authored_at_ms = Some(packet.created_at_ms);
        if let Some(authored) = dm_authored_at_ms
            && self
                .store
                .sent_while_blocked(input.account, input.peer, authored)?
        {
            return Ok(PreparedReceive {
                replay,
                local,
                account: input.account,
                peer: input.peer,
                authority: fingerprint,
                packet: None,
                receipt: None,
                receipt_seq: None,
                held,
                acks,
                effect: Effect::Rejected,
                receipt_not_before_ms: effect_now_ms.saturating_add(input.receipt_delay_ms),
                effect_now_ms,
                dm_authored_at_ms,
            });
        }
        if input.content == ReceiveContent::RelationshipDecision {
            if packet.kind != hub_core::wire::PacketKind::FRIEND_DECISION
                || self
                    .store
                    .inbox()
                    .lookup_authoritative_receipt_for_exact_envelope(
                        packet,
                        input.account,
                        device.device_id(),
                        device.generation(),
                    )?
                    .is_none()
            {
                return Err(MailboxError::PendingAuthority);
            }
        } else if !self
            .store
            .account_views()
            .accepted_contact_since_published(input.account, input.peer)?
        {
            return Err(crate::InboxStoreError::ContactNotAccepted.into());
        }
        let targeted = packet.recipient_key_slots.as_slice().iter().any(|slot| {
            slot.target_device == device.device_id()
                && slot.target_device_generation == device.generation()
        });
        let decrypting = std::iter::once(device)
            .chain(retained.iter().copied())
            .find(|candidate| {
                candidate.device_id() == device.device_id()
                    && candidate.generation() == device.generation()
                    && packet.recipient_key_slots.as_slice().iter().any(|slot| {
                        slot.target_device == device.device_id()
                            && slot.target_device_generation == device.generation()
                            && slot.encryption_key_id == candidate.encryption_key().key_id()
                    })
            });
        if targeted && decrypting.is_none() {
            return Err(hub_crypto::CryptoError::RecipientSlotNotFound.into());
        }
        let opened = match hub_crypto::decrypt_verified_mailbox_packet(
            decrypting.unwrap_or(device),
            input.account,
            &artifact,
            input.now_ms,
        ) {
            Ok(packet) => packet,
            Err(hub_crypto::CryptoError::RecipientSlotNotFound) => {
                if replay.is_some() {
                    return Err(MailboxError::PendingAuthority);
                }
                for ack in &mut acks {
                    ack.disposition = AckDisposition::NOT_ADDRESSED;
                    ack.catchup_pending = true;
                }
                return Ok(PreparedReceive {
                    replay,
                    local,
                    account: input.account,
                    peer: input.peer,
                    authority: fingerprint,
                    packet: None,
                    receipt: None,
                    receipt_seq: None,
                    held,
                    acks,
                    effect: Effect::NotAddressed,
                    receipt_not_before_ms: effect_now_ms.saturating_add(input.receipt_delay_ms),
                    effect_now_ms,
                    dm_authored_at_ms,
                });
            }
            Err(error) => return Err(error.into()),
        };
        let (receipt, receipt_seq) = if replay.is_none() {
            let sequence = self.store.inbox().next_receipt_sequence(&opened)?;
            (
                Some(hub_crypto::local_mailbox_receipt(
                    device,
                    &opened,
                    sequence,
                    effect_now_ms,
                )?),
                Some(sequence),
            )
        } else {
            (None, None)
        };
        let content = if input.content == ReceiveContent::DirectMessage
            && crate::message_archive::direct_message_body_has_unknown(
                opened.envelope().content_type.as_str(),
                opened.plaintext(),
            )? {
            ReceiveContent::UnknownContent
        } else {
            input.content
        };
        let effect = match content {
            ReceiveContent::RelationshipDecision => Effect::RelationshipDecision,
            ReceiveContent::DirectMessage => {
                Effect::Message(Box::new(crate::message_archive::prepare_direct_message(
                    self.store,
                    device,
                    input.account,
                    LocalMessageDirection::Incoming,
                    opened.envelope(),
                    opened.plaintext(),
                    effect_now_ms,
                    entropy,
                )?))
            }
            ReceiveContent::UnknownContent => Effect::Park(
                super::super::parked::prepare_parked_mailbox(&input, opened.envelope().packet_id)?,
            ),
            ReceiveContent::OtherKnown => {
                match crate::inbox::content::prepare(&opened, device, effect_now_ms, entropy) {
                    Ok(Some(effect)) if replay.is_some() && !effect.replay_safe() => {
                        Effect::Park(super::super::parked::prepare_parked_mailbox(
                            &input,
                            opened.envelope().packet_id,
                        )?)
                    }
                    Ok(Some(effect)) => Effect::Other(Box::new(effect)),
                    Ok(None) => {
                        return Err(MailboxError::InvalidInput(
                            "friend content category mismatch",
                        ));
                    }
                    Err(crate::InboxStoreError::Canonical(
                        hub_core::codec::CanonicalWireError::Unknown(_),
                    )) => Effect::Park(super::super::parked::prepare_parked_mailbox(
                        &input,
                        opened.envelope().packet_id,
                    )?),
                    Err(error) => return Err(error.into()),
                }
            }
        };
        Ok(PreparedReceive {
            replay,
            local,
            account: input.account,
            peer: input.peer,
            authority: fingerprint,
            packet: Some(opened),
            receipt,
            receipt_seq,
            held,
            acks,
            effect,
            receipt_not_before_ms: effect_now_ms.saturating_add(input.receipt_delay_ms),
            effect_now_ms,
            dm_authored_at_ms,
        })
    }
}
