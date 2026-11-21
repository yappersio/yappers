//! Own-history portable authority, recipient keys and shared effect preparation.

use super::super::{
    MailboxError, MailboxRepository, MailboxResult,
    inbox_state::{self, ReceiveInput},
};
use super::{Effect, PreparedOwnHistory};
use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body},
    dm_history::{
        DM_SIBLING_COPY_CONTENT_TYPE, DecodedDmHistoryEntry, DmHistoryEntryKind, DmSiblingCopy,
    },
    mailbox::{
        copy::InnerKind, inbox::AckDisposition, storage_types::client_receive::ClientHeldIdentity,
    },
    wire::{ActivityDirection, PacketKind, PayloadClass},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource,
    mailbox::{AuthenticatedArtifact, verify_packet_artifact},
};

impl MailboxRepository<'_> {
    /// Authenticates and decrypts own-history before preparing the shared archive
    /// effect. Present targets with unavailable retained keys receive no ACK.
    /// `input.peer` must be this account; packet content is classified internally.
    pub fn prepare_own_history(
        &self,
        input: ReceiveInput<'_>,
        device: &DeviceKeyBundle,
        retained: &[&DeviceKeyBundle],
        entropy: &mut impl EntropySource,
    ) -> MailboxResult<PreparedOwnHistory> {
        self.prepare_own_history_mode(input, device, retained, entropy, None)
    }

    pub(super) fn prepare_own_history_mode(
        &self,
        input: ReceiveInput<'_>,
        device: &DeviceKeyBundle,
        retained: &[&DeviceKeyBundle],
        entropy: &mut impl EntropySource,
        replay: Option<super::super::parked::ParkedReplayWitness>,
    ) -> MailboxResult<PreparedOwnHistory> {
        if retained.len() > 32 || input.copy_keys.iter().any(|key| !key.grant().is_zero()) {
            return Err(MailboxError::InvalidInput("own-history key scope"));
        }
        if input.peer != input.account
            || input.inner.kind() != InnerKind::OWN_HISTORY
            || !input.header.grant_id.is_zero()
            || input.header.not_after != input.inner.not_after()
        {
            return Err(MailboxError::InvalidInput("own-history scope"));
        }
        let local = self.local_receive_witness(input.account, device)?;
        let evidence = input
            .inner
            .authority()
            .ok_or(MailboxError::PendingAuthority)?
            .decode()?;
        let certificate = evidence.certificate.decode()?;
        let current = self.control_authority_snapshot(
            input.account,
            input.account,
            certificate.device_id,
            certificate.device_generation,
        )?;
        let authority = current.as_ref().map(|value| value.fingerprint());
        let revoked = current.as_ref().is_some_and(|value| value.known_revoked());
        let artifact = match verify_packet_artifact(
            &evidence,
            input.inner.artifact(),
            input.account,
            input.account,
            super::super::control::certified_revocation(&certificate, revoked),
        )? {
            AuthenticatedArtifact::Known(value) => value,
            AuthenticatedArtifact::Unknown(value) => {
                return Err(MailboxError::Unsupported(value.unknown()));
            }
        };
        let packet = artifact.packet();
        if packet.kind != PacketKind::GENERIC
            || packet.payload_class != PayloadClass::INLINE
            || packet.sender_manifest_id != packet.recipient_manifest_id
            || packet.content_type.as_str() != DM_SIBLING_COPY_CONTENT_TYPE
            || packet.from_device == device.device_id()
                && packet.from_device_generation == device.generation()
        {
            return Err(MailboxError::InvalidInput("own-history carrier"));
        }
        let mut acks = if replay.is_some() {
            Vec::new()
        } else {
            inbox_state::derive_ack_rows(&input, packet.delivery_id, packet.delivery_revision)?
        };
        let held = ClientHeldIdentity {
            account: input.account,
            peer: input.account,
            logical_id: packet.delivery_id,
            revision: packet.delivery_revision,
            kind: InnerKind::OWN_HISTORY,
            packet_id: Some(packet.packet_id),
            artifact_hash: *blake3::hash(input.inner.artifact()).as_bytes(),
            not_after: input.inner.not_after(),
            received_at_ms: input.now_ms,
            ext: Default::default(),
        };
        let targeted = packet.recipient_key_slots.as_slice().iter().any(|slot| {
            slot.target_device == device.device_id()
                && slot.target_device_generation == device.generation()
        });
        if !targeted {
            for ack in &mut acks {
                ack.disposition = AckDisposition::NOT_ADDRESSED;
                ack.catchup_pending = true;
            }
            return Ok(PreparedOwnHistory {
                local,
                authority,
                held,
                acks,
                effect: Effect::NotAddressed,
                peer: None,
                replay,
            });
        }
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
            })
            .ok_or(hub_crypto::CryptoError::RecipientSlotNotFound)?;
        let opened = hub_crypto::decrypt_verified_mailbox_packet(
            decrypting,
            input.account,
            &artifact,
            input.now_ms,
        )?;
        let mut peer = None;
        let effect = if packet.schema_version != 1 {
            park(&input, packet.packet_id)?
        } else {
            match decode_canonical_body::<DmSiblingCopy>(opened.plaintext()) {
                Err(CanonicalWireError::Unknown(_)) => park(&input, packet.packet_id)?,
                Err(error) => return Err(error.into()),
                Ok(copy) if copy.entry.kind == DmHistoryEntryKind::SPACE_READS => {
                    // The account's own Space read positions name the account itself.
                    if copy.entry.peer != input.account {
                        return Err(MailboxError::InvalidInput("own-history space reads peer"));
                    }
                    match copy.entry.decode() {
                        Err(CanonicalWireError::Unknown(_)) => park(&input, packet.packet_id)?,
                        Err(error) => return Err(error.into()),
                        Ok(DecodedDmHistoryEntry::SpaceReads(reads)) => {
                            Effect::SpaceReads(Box::new(reads))
                        }
                        Ok(_) => return Err(MailboxError::InvalidInput("own-history kind")),
                    }
                }
                Ok(copy) => {
                    if copy.entry.peer == input.account {
                        return Err(MailboxError::InvalidInput("own-history peer"));
                    }
                    peer = Some(copy.entry.peer);
                    match copy.entry.decode() {
                        Err(CanonicalWireError::Unknown(_)) => park(&input, packet.packet_id)?,
                        Err(error) => return Err(error.into()),
                        Ok(decoded) => {
                            match &decoded {
                                DecodedDmHistoryEntry::Message(body)
                                    if body.direction != ActivityDirection::SENT =>
                                {
                                    return Err(MailboxError::InvalidInput(
                                        "own-history message direction",
                                    ));
                                }
                                DecodedDmHistoryEntry::Edit(body)
                                    if body.ext.direction != Some(ActivityDirection::SENT) =>
                                {
                                    return Err(MailboxError::InvalidInput(
                                        "own-history edit direction",
                                    ));
                                }
                                DecodedDmHistoryEntry::Reaction(body)
                                    if body.reactor != input.account =>
                                {
                                    return Err(MailboxError::InvalidInput(
                                        "own-history reaction author",
                                    ));
                                }
                                DecodedDmHistoryEntry::Poll(body)
                                    if body.author != input.account =>
                                {
                                    return Err(MailboxError::InvalidInput(
                                        "own-history poll author",
                                    ));
                                }
                                DecodedDmHistoryEntry::PollVote(body)
                                    if body.voter != input.account =>
                                {
                                    return Err(MailboxError::InvalidInput(
                                        "own-history poll voter",
                                    ));
                                }
                                DecodedDmHistoryEntry::PollEnd(body)
                                    if body.author != input.account =>
                                {
                                    return Err(MailboxError::InvalidInput(
                                        "own-history poll end author",
                                    ));
                                }
                                _ => {}
                            }
                            Effect::History(Box::new(
                                crate::message_archive::prepare_copied_history(
                                    self.store,
                                    device,
                                    crate::message_archive::CopiedHistorySource {
                                        account: input.account,
                                        peer: copy.entry.peer,
                                        sibling: packet.from_device,
                                        generation: packet.from_device_generation,
                                        admitted_at_ms: input.now_ms,
                                    },
                                    &decoded,
                                    entropy,
                                )?,
                            ))
                        }
                    }
                }
            }
        };
        Ok(PreparedOwnHistory {
            local,
            authority,
            held,
            acks,
            effect,
            peer,
            replay,
        })
    }
}

fn park(input: &ReceiveInput<'_>, packet: hub_core::ids::PacketId) -> MailboxResult<Effect> {
    Ok(Effect::Park(super::super::parked::prepare_parked_mailbox(
        input, packet,
    )?))
}
