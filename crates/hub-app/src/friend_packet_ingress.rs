use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    HubApp, StateInvalidationScope, friend_ingress::validate_manifest_proof,
    supported_friend_content::SupportedFriendPacketContent,
};
use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body},
    friend::{FriendPacketBody, ReceiptBody},
    manifest::{DeviceManifest, ManifestProofBytes},
    profile_card::ProfileCard,
    receipt::{ReceiptUnsigned, ReceiptUnsignedExt},
    sender_authority::FinalizedArtifactAuthorityEvidence,
    wire::{ReceiptStatus, WireVersion},
};
use hub_crypto::{
    ContentOfferError, DeviceKeyBundle, OsEntropy, decrypt_verified_packet,
    verify_receipt_for_manifest,
};
use hub_net::{
    AuthenticatedTransportPeer, FriendPacketService, FriendPacketServiceError,
    PreparedFriendReceipt,
};
use hub_store::{
    InboxReceiveKind, InboxReceiveOutcome, LocalDiagnosticDirection,
    LocalDiagnosticFriendPacketFailure, LocalDiagnosticObservation, LocalDiagnosticOutcome,
    LocalDiagnosticProtocol, ProfileCachePutOutcome,
};
use hub_viewbase::ValidatedArtifactGovernance;

type Clock = fn() -> u64;

const MAX_RECEIPT_SEQUENCE_PREPARE_ATTEMPTS: usize = 8;

pub struct FriendPacketIngress {
    app: Arc<HubApp>,
    recipient: Arc<DeviceKeyBundle>,
    recipient_manifest: DeviceManifest,
    clock: Clock,
    typing_epoch: u64,
    #[cfg(test)]
    before_store_receive: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl std::fmt::Debug for FriendPacketIngress {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FriendPacketIngress")
            .field("data_dir", &self.app.data_dir())
            .field("recipient", &self.recipient)
            .field(
                "recipient_manifest_id",
                &self.recipient_manifest.manifest_id,
            )
            .finish_non_exhaustive()
    }
}

impl FriendPacketIngress {
    pub fn new(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_proof_bytes: ManifestProofBytes,
    ) -> Result<Self, FriendPacketIngressError> {
        Self::with_clock(app, recipient, recipient_proof_bytes, unix_time_ms)
    }

    pub fn with_clock(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_proof_bytes: ManifestProofBytes,
        clock: Clock,
    ) -> Result<Self, FriendPacketIngressError> {
        let validated = validate_manifest_proof(&recipient_proof_bytes)?;
        let recipient_authority = crate::CurrentManifestAuthority::from_manifest_and_operations(
            validated.manifest,
            validated.proof.governance_operations.into_inner(),
        )?;
        Self::with_authority_clock(app, recipient, recipient_authority, clock)
    }

    pub fn new_with_authority(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_authority: crate::CurrentManifestAuthority,
    ) -> Result<Self, FriendPacketIngressError> {
        Self::with_authority_clock(app, recipient, recipient_authority, unix_time_ms)
    }

    fn with_authority_clock(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_authority: crate::CurrentManifestAuthority,
        clock: Clock,
    ) -> Result<Self, FriendPacketIngressError> {
        let manifest = recipient_authority.manifest();
        let entry = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == recipient.device_id()
                    && entry.device_generation == recipient.generation()
            })
            .ok_or(FriendPacketIngressError::RecipientDeviceInactive)?;
        if entry.signing_public_key != recipient.signing_key().public_key()
            || entry.encryption_public_key != recipient.encryption_key().public_key()
        {
            return Err(FriendPacketIngressError::RecipientKeyMismatch);
        }
        let recipient_manifest = manifest.clone();
        Ok(Self {
            typing_epoch: app.dm_typing.epoch(),
            app,
            recipient,
            recipient_manifest,
            clock,
            #[cfg(test)]
            before_store_receive: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn with_before_store_receive_hook<F>(mut self, hook: F) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        self.before_store_receive = Some(Arc::new(hook));
        self
    }

    pub fn receive_with_finalized_authority(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
        authority: &FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendPacketIngressError> {
        let now_ms = (self.clock)();
        let byte_count = u64::try_from(body.packet.ciphertext.len()).unwrap_or(u64::MAX);
        let result = self.receive_inner(Some(peer.endpoint_id()), body, authority, now_ms);
        self.record_diagnostic(now_ms, byte_count, &result);
        result
    }

    pub fn receive_from_mailbox_with_finalized_authority(
        &self,
        body: FriendPacketBody,
        authority: &FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendPacketIngressError> {
        let now_ms = (self.clock)();
        let byte_count = u64::try_from(body.packet.ciphertext.len()).unwrap_or(u64::MAX);
        let result = self.receive_inner(None, body, authority, now_ms);
        self.record_diagnostic(now_ms, byte_count, &result);
        result
    }

    /// Independent fixture clocks, without changing the production fn-clock API or packet validation.
    #[cfg(test)]
    pub(crate) fn receive_at_with_finalized_authority_for_test(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
        authority: &FinalizedArtifactAuthorityEvidence,
        now_ms: u64,
    ) -> Result<PreparedFriendReceipt, FriendPacketIngressError> {
        let byte_count = u64::try_from(body.packet.ciphertext.len()).unwrap_or(u64::MAX);
        let result = self.receive_inner(Some(peer.endpoint_id()), body, authority, now_ms);
        self.record_diagnostic(now_ms, byte_count, &result);
        result
    }

    fn receive_inner(
        &self,
        authenticated_sender: Option<hub_core::ids::IrohEndpointId>,
        body: FriendPacketBody,
        authority: &FinalizedArtifactAuthorityEvidence,
        now_ms: u64,
    ) -> Result<PreparedFriendReceipt, FriendPacketIngressError> {
        if authenticated_sender.is_some() {
            body.validate_shape()?;
        } else {
            body.validate_immutable_shape()?;
        }
        let envelope = &body.packet;
        // A retained receipt/record is startup data, not permission to revive a
        // retired application protocol through the cached-receipt shortcut.
        if hub_core::friend::RETIRED_FRIEND_CONTENT_TYPES.contains(&envelope.content_type.as_str())
        {
            return Err(FriendPacketIngressError::UnsupportedFriendPacketContent);
        }
        if authenticated_sender.is_none() {
            let historical = hub_viewbase::ValidatedHistoricalArtifactGovernance::validate(
                &body.authority,
                authority,
            )?;
            hub_viewbase::evaluate_historical_packet_artifact_authority(envelope, &historical)
                .map_err(FriendPacketIngressError::HistoricalArtifactAuthority)?;
            let persisted = self
                .app
                .store()
                .inbox()
                .lookup_authoritative_receipt_for_exact_envelope(
                    envelope,
                    envelope.to_account,
                    self.recipient.device_id(),
                    self.recipient.generation(),
                );
            let persisted = match persisted {
                Ok(persisted) => persisted,
                Err(hub_store::InboxStoreError::PacketConflict) => {
                    return Err(FriendPacketIngressError::PersistedPacketConflict);
                }
                Err(error) => {
                    return Err(FriendPacketIngressError::PersistedReceiptLookup(Box::new(
                        error,
                    )));
                }
            };
            if let Some(receipt) = persisted {
                verify_receipt_for_manifest(&receipt, &self.recipient_manifest)
                    .map_err(FriendPacketIngressError::PersistedReceiptCrypto)?;
                return self.prepare_durable_receipt(receipt);
            }
            body.validate_shape()?;
        }
        let artifact_governance =
            ValidatedArtifactGovernance::validate(&body.authority, authority)?;
        let content = SupportedFriendPacketContent::validate(
            envelope.content_type.as_str(),
            envelope.schema_version,
            envelope.payload_class,
        )?;
        let prepared_authority = match authenticated_sender {
            Some(endpoint) => self
                .app
                .store()
                .peer_governance()
                .prepare_direct_packet_artifact_authority_ingress(
                    envelope.to_account,
                    envelope,
                    &artifact_governance,
                    endpoint,
                )?,
            None => self
                .app
                .store()
                .peer_governance()
                .prepare_mailbox_packet_artifact_authority_ingress(
                    envelope.to_account,
                    envelope,
                    &artifact_governance,
                )?,
        };
        let prepared_accepted = self.app.prepare_accepted_artifact_ingress(
            prepared_authority,
            envelope.to_account,
            envelope.from_account,
        )?;
        let (verified_packet, plaintext) = decrypt_verified_packet(
            &self.recipient,
            &self.recipient_manifest,
            prepared_accepted
                .authority()
                .evaluation()
                .historical()
                .manifest(),
            envelope,
            now_ms,
        )?;
        #[cfg(test)]
        if let Some(hook) = &self.before_store_receive {
            hook();
        }
        // A message its sender wrote while the receiving account blocked it is never shown, not
        // even after the unblock (swarm finding, 2026-10-11): receipted and dropped, so neither
        // the sender's outbox nor a mailbox offers it again. The time is the sender's signed one.
        let dropped = peer_authored_dm_item(content)
            && self
                .app
                .store()
                .sent_while_blocked(
                    envelope.to_account,
                    envelope.from_account,
                    envelope.created_at_ms,
                )
                .map_err(hub_store::InboxStoreError::Store)?;
        if dropped {
            tracing::info!(
                delivery = %crate::latency_trace::Short(envelope.delivery_id.as_bytes()),
                local = %crate::latency_trace::Short(envelope.to_account.as_bytes()),
                peer = %crate::latency_trace::Short(envelope.from_account.as_bytes()),
                "friend packet: written while its sender was blocked; receipted and dropped"
            );
        }
        let mut receipt_prepare_attempts = 0;
        let outcome = loop {
            receipt_prepare_attempts += 1;
            if let Some(receipt) = self
                .app
                .store()
                .inbox()
                .lookup_authoritative_receipt(&verified_packet)?
            {
                let verified_persisted_receipt =
                    verify_receipt_for_manifest(&receipt, &self.recipient_manifest)?;
                let duplicate_dispatch: Result<InboxReceiveOutcome, FriendPacketIngressError> =
                    self.app
                        .store()
                        .inbox()
                        .receive_authoritative_duplicate_with_prepared_accepted_artifact_ingress(
                            &verified_packet,
                            &prepared_accepted,
                            &verified_persisted_receipt,
                        )
                        .map_err(FriendPacketIngressError::from);
                match duplicate_dispatch {
                    Ok(outcome) => {
                        self.app.wake_inbox_processing();
                        break outcome;
                    }
                    Err(FriendPacketIngressError::Inbox(
                        hub_store::InboxStoreError::PreparedReceiptStateChanged
                        | hub_store::InboxStoreError::MessageArchive(
                            hub_store::MessageArchiveStoreError::PreparedStateChanged,
                        ),
                    )) if receipt_prepare_attempts < MAX_RECEIPT_SEQUENCE_PREPARE_ATTEMPTS => {
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
            let receipt_seq = self
                .app
                .store()
                .inbox()
                .next_receipt_sequence(&verified_packet)?;
            let receipt = self
                .recipient
                .sign_receipt(ReceiptUnsigned {
                    version: WireVersion::new(),
                    delivery_id: envelope.delivery_id,
                    delivery_revision: envelope.delivery_revision,
                    packet_id: envelope.packet_id,
                    sender_account: envelope.from_account,
                    receiver_account: envelope.to_account,
                    receiving_device: self.recipient.device_id(),
                    receiving_device_generation: self.recipient.generation(),
                    recipient_manifest_id: envelope.recipient_manifest_id,
                    receipt_seq,
                    status: ReceiptStatus::RECEIVED,
                    received_at_ms: now_ms,
                    ext: ReceiptUnsignedExt::owed_to(
                        envelope.from_device,
                        envelope.from_device_generation,
                    ),
                })
                .map_err(FriendPacketIngressError::LocalReceiptCrypto)?;
            let receipt = verify_receipt_for_manifest(&receipt, &self.recipient_manifest)
                .map_err(FriendPacketIngressError::LocalReceiptCrypto)?;
            let expected_envelope = envelope.clone();
            let build_receipt = move |context: hub_store::InboxReceiveContext<'_>| {
                if context.envelope != &expected_envelope || context.receipt_seq != receipt_seq {
                    return Err(hub_store::InboxStoreError::PreparedReceiptStateChanged);
                }
                Ok(receipt)
            };
            let dispatch: Result<InboxReceiveOutcome, FriendPacketIngressError> = (|| {
                if dropped {
                    return Ok(self
                        .app
                        .store()
                        .inbox()
                        .receive_dropped_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            build_receipt,
                        )?);
                }
                Ok(match content {
                    // P-MULTI-DEVICE-DM, D4: an edit or delete changes the archived DM it names,
                    // or waits for it.
                    SupportedFriendPacketContent::TextPlain
                    | SupportedFriendPacketContent::DirectMessageReply
                    | SupportedFriendPacketContent::DirectMessageAttachments
                    | SupportedFriendPacketContent::DirectMessageEdit
                    | SupportedFriendPacketContent::DirectMessageDelete
                    | SupportedFriendPacketContent::DirectMessageReaction => self
                        .app
                        .store()
                        .inbox()
                        .receive_direct_message_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &self.recipient,
                            &plaintext,
                            now_ms,
                            &mut OsEntropy,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::ProfileCard => self
                        .app
                        .store()
                        .inbox()
                        .receive_profile_card_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &plaintext,
                            build_receipt,
                        )?,
                    // P-ACCOUNT-BACKUP restore locators: the friend's grant is kept in the
                    // receipt's own commit.
                    SupportedFriendPacketContent::RestoreRendezvousGrant => self
                        .app
                        .store()
                        .inbox()
                        .receive_restore_rendezvous_grant_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &self.recipient,
                            &plaintext,
                            &mut OsEntropy,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::StreamOffer => self
                        .app
                        .store()
                        .inbox()
                        .receive_stream_offer_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &plaintext,
                            now_ms,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::StreamAccept => self
                        .app
                        .store()
                        .inbox()
                        .receive_stream_accept_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &plaintext,
                            now_ms,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::StreamReject => self
                        .app
                        .store()
                        .inbox()
                        .receive_stream_reject_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &plaintext,
                            now_ms,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::StreamStop => self
                        .app
                        .store()
                        .inbox()
                        .receive_stream_stop_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &plaintext,
                            now_ms,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::AudioOffer => self
                        .app
                        .store()
                        .inbox()
                        .receive_audio_offer_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &plaintext,
                            now_ms,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::AudioAccept => self
                        .app
                        .store()
                        .inbox()
                        .receive_audio_accept_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &plaintext,
                            now_ms,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::AudioReject => self
                        .app
                        .store()
                        .inbox()
                        .receive_audio_reject_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &plaintext,
                            now_ms,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::AudioStop => self
                        .app
                        .store()
                        .inbox()
                        .receive_audio_stop_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &plaintext,
                            now_ms,
                            build_receipt,
                        )?,
                    // P-FORWARD-COMPAT D9: receipted, so the sender's outbox completes, and
                    // parked for a build that knows it.
                    SupportedFriendPacketContent::Unknown => self
                        .app
                        .store()
                        .inbox()
                        .receive_unknown_content_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            now_ms,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::Opaque => {
                        let outcome = self
                            .app
                            .store()
                            .inbox()
                            .receive_from_accepted_contact_with_prepared_accepted_artifact_ingress(
                                &verified_packet,
                                &prepared_accepted,
                                build_receipt,
                            )?;
                        self.app.wake_inbox_processing();
                        outcome
                    }
                })
            })();
            match dispatch {
                Ok(outcome) => break outcome,
                Err(FriendPacketIngressError::Inbox(
                    hub_store::InboxStoreError::PreparedReceiptStateChanged
                    | hub_store::InboxStoreError::MessageArchive(
                        hub_store::MessageArchiveStoreError::PreparedStateChanged,
                    ),
                )) if receipt_prepare_attempts < MAX_RECEIPT_SEQUENCE_PREPARE_ATTEMPTS => continue,
                Err(error) => return Err(error),
            }
        };
        // Test round #13/#14: the packet moved the sender's governance (a device this one did
        // not know yet, say). Route reconcile refreshes the sender's stored card and routes now,
        // not at the next start.
        if prepared_accepted.authority().peer_delta().is_some() {
            self.app
                .notify_network_route_peer_changed(envelope.to_account, envelope.from_account);
        }
        if crate::message_history::is_direct_message_packet(&envelope) && !dropped {
            tracing::info!(
                delivery = %crate::latency_trace::Short(envelope.delivery_id.as_bytes()),
                local = %crate::latency_trace::Short(envelope.to_account.as_bytes()),
                peer = %crate::latency_trace::Short(envelope.from_account.as_bytes()),
                admission = ?outcome.kind,
                "dm receive: admitted and receipt persisted"
            );
        }
        // The receipt's commit wrote the packet's activity row (P-ACCOUNT-LOG AL2), and a DM's
        // message, its edit or delete, or the placeholder row of one this build does not know.
        if outcome.kind == InboxReceiveKind::NewDelivery && !dropped {
            if content == SupportedFriendPacketContent::DirectMessageDelete {
                // A deleted DM's files lose their pins unless another DM names them.
                self.app
                    .dm_pin_cleanup_requested
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            let shows_row = match content {
                SupportedFriendPacketContent::TextPlain
                | SupportedFriendPacketContent::DirectMessageReply
                | SupportedFriendPacketContent::DirectMessageAttachments
                | SupportedFriendPacketContent::DirectMessageEdit
                | SupportedFriendPacketContent::DirectMessageDelete
                | SupportedFriendPacketContent::DirectMessageReaction => true,
                SupportedFriendPacketContent::Unknown => {
                    crate::supported_friend_content::shows_placeholder(
                        envelope.content_type.as_str(),
                    )
                }
                _ => false,
            };
            let conversation = shows_row.then_some(StateInvalidationScope::Conversation {
                peer_account_id: envelope.from_account,
            });
            let _ = self.app.publish_state_invalidation(
                envelope.to_account,
                conversation
                    .into_iter()
                    .chain([StateInvalidationScope::Activity]),
            );
        }
        if content == SupportedFriendPacketContent::ProfileCard {
            self.cache_profile_card(envelope.to_account, &plaintext, now_ms);
        }
        self.prepare_durable_receipt(outcome.receipt)
    }

    /// Plan slice S47a: caches the profile card a stored packet carried --
    /// the receipt is durable whatever happens here, so the sender stops
    /// resending it. A card that is stale, of a contact no longer accepted, or
    /// that does not verify against the contact's current route is dropped;
    /// a new one refreshes the account projection, whose contacts show it.
    fn cache_profile_card(
        &self,
        local_account: hub_core::ids::AccountId,
        plaintext: &[u8],
        now_ms: u64,
    ) {
        // The store decoded this card before it took the packet.
        let Ok(card) = decode_canonical_body::<ProfileCard>(plaintext) else {
            return;
        };
        match self
            .app
            .profile_search()
            .cache_peer_profile_card(local_account, &card, now_ms)
        {
            Ok(ProfileCachePutOutcome::Inserted | ProfileCachePutOutcome::Updated) => {
                self.app.notify_account_projection_changed(local_account);
            }
            Ok(ProfileCachePutOutcome::AlreadyPresent) => {}
            Err(error) => {
                tracing::debug!(?error, "friend profile card: the card was not cached");
            }
        }
    }

    fn prepare_durable_receipt(
        &self,
        receipt: hub_core::receipt::Receipt,
    ) -> Result<PreparedFriendReceipt, FriendPacketIngressError> {
        let receipt_authority = self
            .app
            .prepare_receipt_authority(&receipt, &self.recipient)?;
        let receipt = ReceiptBody {
            version: WireVersion::new(),
            authority: receipt_authority.carrier,
            receipt,
        };
        receipt
            .validate_shape()
            .map_err(|_| FriendPacketIngressError::InvalidReceiptCarrier)?;
        Ok(PreparedFriendReceipt {
            body: receipt,
            authority_plan: receipt_authority.page_plan,
        })
    }

    fn record_diagnostic(
        &self,
        occurred_at_ms: u64,
        byte_count: u64,
        result: &Result<PreparedFriendReceipt, FriendPacketIngressError>,
    ) {
        let observation = LocalDiagnosticObservation {
            direction: LocalDiagnosticDirection::Inbound,
            protocol: LocalDiagnosticProtocol::FriendPacket,
            outcome: if result.is_ok() {
                LocalDiagnosticOutcome::Accepted
            } else {
                LocalDiagnosticOutcome::Rejected
            },
            room_sync_failure: None,
            byte_count,
            provider_detail: None,
            stream_detail: None,
        };
        let activity = self.app.activity();
        let account_id = self.recipient_manifest.id_body.account_id;
        let _ = match result {
            Ok(_) => activity.record_local_diagnostic(account_id, occurred_at_ms, observation),
            Err(error) => activity.record_friend_packet_rejection(
                account_id,
                occurred_at_ms,
                observation,
                error.diagnostic_failure(),
            ),
        };
    }
}

impl FriendPacketService for FriendPacketIngress {
    async fn handle_typing(
        &self,
        peer: AuthenticatedTransportPeer,
        body: hub_core::dm_typing::DmTypingNotice,
    ) -> Result<(), FriendPacketServiceError> {
        let at = tokio::time::Instant::now();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        // The shared account CPU lane admits at most two running/four queued
        // jobs BEFORE captures. Its permit moves INSIDE run_until's actual
        // non-abortable closure and survives every caller timeout/cancellation.
        let admission = self
            .app
            .document_cpu_lane
            .admit(deadline)
            .await
            .map_err(|_| {
                FriendPacketServiceError::Rejected("typing authority capacity unavailable")
            })?;
        let app = Arc::clone(&self.app);
        let device = crate::dm_typing::LocalTypingBinding::from_device(&self.recipient);
        let epoch = self.typing_epoch;
        admission
            .run_until(deadline, move || {
                if std::time::Instant::now() >= deadline {
                    return Err(crate::DmTypingError::Closed);
                }
                app.receive_dm_typing(epoch, device, peer.endpoint_id(), &body, at)
            })
            .await
            .map_err(|_| {
                FriendPacketServiceError::Rejected("typing authority work did not complete")
            })?
            .map_err(|_| {
                FriendPacketServiceError::Rejected("typing contact or owner is no longer current")
            })
    }
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
        authority: FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendPacketServiceError> {
        // LOW-5 (TH-32): the packet's work runs within the protocol's work permits.
        let _work = self
            .app
            .responder_work
            .admit(crate::responder_work::ResponderProtocol::FriendPacket)
            .await
            .ok_or(FriendPacketServiceError::Rejected("responder is closing"))?;
        self.receive_with_finalized_authority(peer, body, &authority)
            .map_err(|error| FriendPacketServiceError::Rejected(error.service_rejection()))
    }
}

/// Whether `content` is something its sender wrote on the DM side -- a DM, a reply, files, an
/// edit, a reaction or a delete for everyone -- which a block keeps from ever taking effect
/// (PM-16: a delete too, so a DM written before the block is not taken away by one written
/// during it). A call, a stream or a profile card written during a block has expired or been
/// replaced since.
fn peer_authored_dm_item(content: SupportedFriendPacketContent) -> bool {
    matches!(
        content,
        SupportedFriendPacketContent::TextPlain
            | SupportedFriendPacketContent::DirectMessageReply
            | SupportedFriendPacketContent::DirectMessageAttachments
            | SupportedFriendPacketContent::DirectMessageEdit
            | SupportedFriendPacketContent::DirectMessageReaction
            | SupportedFriendPacketContent::DirectMessageDelete
    )
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |value| {
            u64::try_from(value.as_millis()).unwrap_or(u64::MAX)
        })
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPacketIngressError {
    #[error("friend packet content is unsupported")]
    UnsupportedFriendPacketContent,
    #[error(transparent)]
    FriendIngress(#[from] crate::FriendIngressError),
    #[error(transparent)]
    Outer(#[from] hub_core::friend::FriendCarrierError),
    #[error(transparent)]
    RemoteCrypto(#[from] hub_crypto::CryptoError),
    #[error("local receipt preparation failed: {0}")]
    LocalReceiptCrypto(hub_crypto::CryptoError),
    #[error("durable persisted receipt verification failed: {0}")]
    PersistedReceiptCrypto(hub_crypto::CryptoError),
    #[error("mailbox redelivery reuses a packet id with different immutable envelope bytes")]
    PersistedPacketConflict,
    #[error("durable persisted receipt lookup failed: {0}")]
    PersistedReceiptLookup(Box<hub_store::InboxStoreError>),
    #[error(transparent)]
    ContentOffer(#[from] ContentOfferError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Inbox(#[from] hub_store::InboxStoreError),
    #[error(transparent)]
    PeerGovernance(#[from] hub_store::PeerGovernanceStoreError),
    #[error(transparent)]
    ArtifactAuthority(#[from] hub_store::ArtifactAuthorityIngressPrepareError),
    #[error(transparent)]
    ArtifactGovernance(#[from] hub_viewbase::ValidatedArtifactGovernanceError),
    #[error(transparent)]
    HistoricalArtifactGovernance(#[from] hub_viewbase::ValidatedHistoricalArtifactGovernanceError),
    #[error("historical packet authorship validation failed: {0}")]
    HistoricalArtifactAuthority(hub_viewbase::ArtifactAuthorityEvaluationError),
    #[error(transparent)]
    AcceptedArtifactIngress(#[from] crate::PrepareAcceptedArtifactIngressError),
    #[error(transparent)]
    PreparedReceiptAuthority(#[from] crate::PreparedReceiptAuthorityError),
    #[error("local recipient device is not active in proved manifest")]
    RecipientDeviceInactive,
    #[error("local recipient keys do not match proved manifest")]
    RecipientKeyMismatch,
    #[error("sender device is not active in proved manifest")]
    SenderDeviceInactive,
    #[error("locally trusted sender authority is unavailable")]
    SenderAuthorityUnavailable,
    #[error("locally trusted sender authority requires refresh")]
    SenderAuthorityRefreshRequired,
    #[error("locally trusted sender authority does not reduce to a valid current manifest")]
    SenderAuthorityInvalid,
    #[error("friend packet sender manifest is not the locally trusted current manifest")]
    SenderManifestNotCurrent,
    #[error("sender device is not active in the locally trusted current manifest")]
    CurrentSenderDeviceInactive,
    #[error("proved sender device entry does not match locally trusted current authority")]
    SenderDeviceAuthorityMismatch,
    #[error("authenticated Iroh peer does not match sender device route")]
    DeviceRouteMismatch,
    #[error("current peer governance is unavailable for provider claim admission")]
    PeerGovernanceUnavailable,
    #[error("generated receipt carrier is invalid")]
    InvalidReceiptCarrier,
    #[error(transparent)]
    LocalAuthority(#[from] crate::ManifestAuthorityError),
}

impl From<crate::supported_friend_content::UnsupportedFriendPacketContent>
    for FriendPacketIngressError
{
    fn from(_: crate::supported_friend_content::UnsupportedFriendPacketContent) -> Self {
        Self::UnsupportedFriendPacketContent
    }
}

impl FriendPacketIngressError {
    /// What the sending device is told. A packet from a peer this device does not hold as an
    /// accepted contact is mostly early, not forged: between new friends it can arrive before
    /// the acceptance does, or reach a sibling before that sibling learns the contact from the
    /// device that accepted. So can one that lands while this device publishes a contact
    /// change. The sender's retry or another device of this account takes it.
    fn service_rejection(&self) -> &'static str {
        const INVALID: &str = "invalid or unauthorized friend packet";
        const CHANGING: &str = "this device's contacts were changing while it took the packet";
        let Self::AcceptedArtifactIngress(error) = self else {
            return INVALID;
        };
        let evidence = match error {
            crate::PrepareAcceptedArtifactIngressError::Store(error) => match error.as_ref() {
                hub_store::PreparedAcceptedArtifactIngressError::ContactNotAccepted => {
                    return "the sender is not an accepted contact on this device yet";
                }
                hub_store::PreparedAcceptedArtifactIngressError::AccountEvidenceCasChanged => {
                    return CHANGING;
                }
                hub_store::PreparedAcceptedArtifactIngressError::Evidence(evidence) => evidence,
                _ => return INVALID,
            },
            crate::PrepareAcceptedArtifactIngressError::Evidence(evidence) => evidence,
            crate::PrepareAcceptedArtifactIngressError::Publication(_) => return INVALID,
        };
        match evidence {
            hub_store::AccountViewEvidenceStoreError::PublicationInFlight => CHANGING,
            _ => INVALID,
        }
    }

    const fn diagnostic_failure(&self) -> LocalDiagnosticFriendPacketFailure {
        match self {
            Self::Outer(_) => LocalDiagnosticFriendPacketFailure::Carrier,
            Self::LocalAuthority(_) => LocalDiagnosticFriendPacketFailure::LocalAuthority,
            Self::SenderDeviceInactive => LocalDiagnosticFriendPacketFailure::ManifestProof,
            Self::PeerGovernance(_)
            | Self::ArtifactAuthority(_)
            | Self::ArtifactGovernance(_)
            | Self::HistoricalArtifactGovernance(_)
            | Self::HistoricalArtifactAuthority(_)
            | Self::AcceptedArtifactIngress(_)
            | Self::SenderAuthorityUnavailable
            | Self::SenderAuthorityRefreshRequired
            | Self::SenderAuthorityInvalid
            | Self::SenderManifestNotCurrent
            | Self::CurrentSenderDeviceInactive
            | Self::SenderDeviceAuthorityMismatch
            | Self::PeerGovernanceUnavailable => {
                LocalDiagnosticFriendPacketFailure::SenderAuthority
            }
            Self::DeviceRouteMismatch => LocalDiagnosticFriendPacketFailure::DeviceRoute,
            Self::RemoteCrypto(_) => LocalDiagnosticFriendPacketFailure::PacketCrypto,
            Self::LocalReceiptCrypto(_)
            | Self::PersistedReceiptCrypto(_)
            | Self::PersistedReceiptLookup(_) => LocalDiagnosticFriendPacketFailure::Receipt,
            Self::PersistedPacketConflict => LocalDiagnosticFriendPacketFailure::Carrier,
            Self::FriendIngress(error) => friend_ingress_diagnostic_failure(error),
            Self::UnsupportedFriendPacketContent | Self::ContentOffer(_) | Self::Canonical(_) => {
                LocalDiagnosticFriendPacketFailure::Payload
            }
            Self::Inbox(_) => LocalDiagnosticFriendPacketFailure::DurableIngress,
            Self::RecipientDeviceInactive
            | Self::RecipientKeyMismatch
            | Self::PreparedReceiptAuthority(_) => {
                LocalDiagnosticFriendPacketFailure::LocalAuthority
            }
            Self::InvalidReceiptCarrier => LocalDiagnosticFriendPacketFailure::Receipt,
        }
    }
}

const fn friend_ingress_diagnostic_failure(
    error: &crate::FriendIngressError,
) -> LocalDiagnosticFriendPacketFailure {
    match error {
        crate::FriendIngressError::Outer(_) => LocalDiagnosticFriendPacketFailure::Carrier,
        crate::FriendIngressError::Governance(_)
        | crate::FriendIngressError::Manifest(_)
        | crate::FriendIngressError::Catalog(_)
        | crate::FriendIngressError::AuthorityShape(_)
        | crate::FriendIngressError::ManifestNotCurrent
        | crate::FriendIngressError::SenderDeviceInactive => {
            LocalDiagnosticFriendPacketFailure::ManifestProof
        }
        crate::FriendIngressError::LocalAuthority(_)
        | crate::FriendIngressError::PreparedReceiptAuthority(_)
        | crate::FriendIngressError::AccountView(_) => {
            LocalDiagnosticFriendPacketFailure::LocalAuthority
        }
        crate::FriendIngressError::PeerGovernance(_)
        | crate::FriendIngressError::ArtifactAuthority(_)
        | crate::FriendIngressError::ArtifactGovernance(_)
        | crate::FriendIngressError::HistoricalArtifactGovernance(_)
        | crate::FriendIngressError::PeerAuthorityUnavailable => {
            LocalDiagnosticFriendPacketFailure::SenderAuthority
        }
        crate::FriendIngressError::DeviceRouteMismatch => {
            LocalDiagnosticFriendPacketFailure::DeviceRoute
        }
        crate::FriendIngressError::RemoteCrypto(_)
        | crate::FriendIngressError::HistoricalArtifactAuthority(_) => {
            LocalDiagnosticFriendPacketFailure::PacketCrypto
        }
        crate::FriendIngressError::PersistedReceiptCrypto(_) => {
            LocalDiagnosticFriendPacketFailure::Receipt
        }
        crate::FriendIngressError::PersistedReceiptLookup(_) => {
            LocalDiagnosticFriendPacketFailure::DurableIngress
        }
        crate::FriendIngressError::PersistedPacketConflict => {
            LocalDiagnosticFriendPacketFailure::Carrier
        }
        crate::FriendIngressError::Canonical(_)
        | crate::FriendIngressError::Payload(_)
        | crate::FriendIngressError::HubCard(_)
        | crate::FriendIngressError::BootstrapHubCard(_)
        | crate::FriendIngressError::Lane(_)
        | crate::FriendIngressError::PublicationBuild(_)
        | crate::FriendIngressError::Limit(_)
        | crate::FriendIngressError::InvalidRelationshipProof
        | crate::FriendIngressError::RelationshipTargetRejected => {
            LocalDiagnosticFriendPacketFailure::Payload
        }
        crate::FriendIngressError::Inbox(_)
        | crate::FriendIngressError::Relationship(_)
        | crate::FriendIngressError::Publication(_)
        | crate::FriendIngressError::RelationshipHubCardReceive(_) => {
            LocalDiagnosticFriendPacketFailure::DurableIngress
        }
        crate::FriendIngressError::RecipientDeviceInactive
        | crate::FriendIngressError::RecipientKeyMismatch => {
            LocalDiagnosticFriendPacketFailure::LocalAuthority
        }
        crate::FriendIngressError::InvalidReceiptCarrier => {
            LocalDiagnosticFriendPacketFailure::Receipt
        }
    }
}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;

    #[test]
    fn every_friend_packet_ingress_error_variant_has_a_redacted_family() {
        use LocalDiagnosticFriendPacketFailure as Failure;

        let cases = [
            (
                FriendPacketIngressError::FriendIngress(
                    crate::FriendIngressError::PeerAuthorityUnavailable,
                ),
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::Outer(
                    hub_core::friend::FriendCarrierError::InvalidPacket,
                ),
                Failure::Carrier,
            ),
            (
                FriendPacketIngressError::RemoteCrypto(hub_crypto::CryptoError::InvalidSignature),
                Failure::PacketCrypto,
            ),
            (
                FriendPacketIngressError::ContentOffer(ContentOfferError::InvalidProtocolBody),
                Failure::Payload,
            ),
            (
                FriendPacketIngressError::Canonical(CanonicalWireError::NonCanonical),
                Failure::Payload,
            ),
            (
                FriendPacketIngressError::Inbox(hub_store::InboxStoreError::PacketConflict),
                Failure::DurableIngress,
            ),
            (
                FriendPacketIngressError::PeerGovernance(
                    hub_store::PeerGovernanceStoreError::InvalidEvidence,
                ),
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::RecipientDeviceInactive,
                Failure::LocalAuthority,
            ),
            (
                FriendPacketIngressError::RecipientKeyMismatch,
                Failure::LocalAuthority,
            ),
            (
                FriendPacketIngressError::SenderDeviceInactive,
                Failure::ManifestProof,
            ),
            (
                FriendPacketIngressError::SenderAuthorityUnavailable,
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::SenderAuthorityRefreshRequired,
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::SenderAuthorityInvalid,
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::SenderManifestNotCurrent,
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::CurrentSenderDeviceInactive,
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::SenderDeviceAuthorityMismatch,
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::DeviceRouteMismatch,
                Failure::DeviceRoute,
            ),
            (
                FriendPacketIngressError::PeerGovernanceUnavailable,
                Failure::SenderAuthority,
            ),
            (
                FriendPacketIngressError::InvalidReceiptCarrier,
                Failure::Receipt,
            ),
            (
                FriendPacketIngressError::LocalAuthority(
                    crate::ManifestAuthorityError::GovernanceFrontierMismatch,
                ),
                Failure::LocalAuthority,
            ),
        ];

        for (error, expected) in cases {
            assert_eq!(error.diagnostic_failure(), expected);
        }
    }

    #[test]
    fn nested_friend_ingress_families_remain_typed() {
        use LocalDiagnosticFriendPacketFailure as Failure;

        let cases = [
            (
                crate::FriendIngressError::Outer(
                    hub_core::friend::FriendCarrierError::InvalidPacket,
                ),
                Failure::Carrier,
            ),
            (
                crate::FriendIngressError::RemoteCrypto(hub_crypto::CryptoError::InvalidSignature),
                Failure::PacketCrypto,
            ),
            (
                crate::FriendIngressError::PeerAuthorityUnavailable,
                Failure::SenderAuthority,
            ),
            (
                crate::FriendIngressError::DeviceRouteMismatch,
                Failure::DeviceRoute,
            ),
            (
                crate::FriendIngressError::RecipientDeviceInactive,
                Failure::LocalAuthority,
            ),
            (
                crate::FriendIngressError::LocalAuthority(
                    crate::ManifestAuthorityError::GovernanceFrontierMismatch,
                ),
                Failure::LocalAuthority,
            ),
            (
                crate::FriendIngressError::InvalidReceiptCarrier,
                Failure::Receipt,
            ),
        ];

        for (error, expected) in cases {
            assert_eq!(friend_ingress_diagnostic_failure(&error), expected);
        }
    }
}
