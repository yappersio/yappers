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
    content::ContentOffer,
    friend::{FriendPacketBody, ReceiptBody},
    manifest::{DeviceManifest, ManifestProofBytes},
    receipt::ReceiptUnsigned,
    sender_authority::FinalizedArtifactAuthorityEvidence,
    wire::{ReceiptStatus, WireVersion},
};
use hub_crypto::{
    ContentOfferError, DeviceKeyBundle, OsEntropy, decrypt_verified_packet, open_content_offer,
    verify_receipt_for_manifest,
};
use hub_net::{
    AuthenticatedTransportPeer, FriendPacketService, FriendPacketServiceError,
    PreparedFriendReceipt,
};
use hub_store::{
    InboxReceiveKind, InboxReceiveOutcome, LocalDiagnosticDirection,
    LocalDiagnosticFriendPacketFailure, LocalDiagnosticObservation, LocalDiagnosticOutcome,
    LocalDiagnosticProtocol,
};
use hub_viewbase::ValidatedArtifactGovernance;

type Clock = fn() -> u64;

const MAX_RECEIPT_SEQUENCE_PREPARE_ATTEMPTS: usize = 8;

pub struct FriendPacketIngress {
    app: Arc<HubApp>,
    recipient: Arc<DeviceKeyBundle>,
    recipient_manifest: DeviceManifest,
    clock: Clock,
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
        let room_lifecycle_id = match content {
            SupportedFriendPacketContent::RoomInvite => {
                Some(decode_canonical_body::<hub_core::room_join::RoomInvite>(&plaintext)?.room_id)
            }
            SupportedFriendPacketContent::RoomJoinRequest => Some(
                decode_canonical_body::<hub_core::room_join::RoomJoinRequest>(&plaintext)?.room_id,
            ),
            SupportedFriendPacketContent::RoomJoinGranted => Some(
                decode_canonical_body::<hub_core::room_join::RoomJoinGranted>(&plaintext)?
                    .bootstrap_membership
                    .room_id,
            ),
            SupportedFriendPacketContent::TextPlain
            | SupportedFriendPacketContent::ContentOffer
            | SupportedFriendPacketContent::ContentProviderClaim
            | SupportedFriendPacketContent::ContentVerifiedReceipt
            | SupportedFriendPacketContent::StreamOffer
            | SupportedFriendPacketContent::StreamAccept
            | SupportedFriendPacketContent::StreamReject
            | SupportedFriendPacketContent::StreamStop
            | SupportedFriendPacketContent::AudioOffer
            | SupportedFriendPacketContent::AudioAccept
            | SupportedFriendPacketContent::AudioReject
            | SupportedFriendPacketContent::AudioStop
            | SupportedFriendPacketContent::Opaque => None,
        };
        #[cfg(test)]
        if let Some(hook) = &self.before_store_receive {
            hook();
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
                    Ok(outcome) => break outcome,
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
                Ok(match content {
                    SupportedFriendPacketContent::TextPlain => self
                        .app
                        .store()
                        .inbox()
                        .receive_text_message_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &self.recipient,
                            &plaintext,
                            now_ms,
                            &mut OsEntropy,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::RoomJoinRequest => self
                        .app
                        .store()
                        .inbox()
                        .receive_room_join_request_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &plaintext,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::RoomJoinGranted => self
                        .app
                        .store()
                        .inbox()
                        .receive_room_join_granted_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &plaintext,
                            now_ms,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::RoomInvite => self
                        .app
                        .store()
                        .inbox()
                        .receive_room_invite_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &plaintext,
                            now_ms,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::ContentOffer => {
                        let offer = decode_canonical_body::<ContentOffer>(&plaintext)?;
                        open_content_offer(&self.recipient, &self.recipient_manifest, &offer)?;
                        self.app
                            .store()
                            .inbox()
                            .receive_content_offer_with_prepared_authority(
                                &verified_packet,
                                &prepared_accepted,
                                &plaintext,
                                now_ms,
                                build_receipt,
                            )?
                    }
                    SupportedFriendPacketContent::ContentProviderClaim => self
                        .app
                        .store()
                        .inbox()
                        .receive_content_provider_claim_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &plaintext,
                            now_ms,
                            build_receipt,
                        )?,
                    SupportedFriendPacketContent::ContentVerifiedReceipt => self
                        .app
                        .store()
                        .inbox()
                        .receive_content_verified_receipt_with_prepared_authority(
                            &verified_packet,
                            &prepared_accepted,
                            &plaintext,
                            now_ms,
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
                    SupportedFriendPacketContent::Opaque => self
                        .app
                        .store()
                        .inbox()
                        .receive_from_accepted_contact_with_prepared_accepted_artifact_ingress(
                            &verified_packet,
                            &prepared_accepted,
                            build_receipt,
                        )?,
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
        // Receipt and envelope are durable; a failed derived publication is restart-recoverable.
        let _ = self.app.activity().publish_received(
            &self.recipient,
            &self.recipient_manifest,
            envelope,
            &outcome.receipt,
        );
        if outcome.kind == InboxReceiveKind::NewDelivery
            && content == SupportedFriendPacketContent::TextPlain
        {
            let _ = self.app.publish_state_invalidation(
                envelope.to_account,
                [StateInvalidationScope::Conversation {
                    peer_account_id: envelope.from_account,
                }],
            );
        }
        if outcome.kind == InboxReceiveKind::NewDelivery {
            if content == SupportedFriendPacketContent::RoomJoinGranted {
                self.app
                    .signal_room_join_bootstrap(envelope.to_account, envelope.from_account);
            }
            if let Some(room_id) = room_lifecycle_id {
                self.app.publish_room_invalidation(
                    envelope.to_account,
                    crate::RoomInvalidation::Lifecycle { room_id },
                );
            }
        }
        self.prepare_durable_receipt(outcome.receipt)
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
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
        authority: FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendPacketServiceError> {
        self.receive_with_finalized_authority(peer, body, &authority)
            .map_err(|_| {
                FriendPacketServiceError::Rejected("invalid or unauthorized friend packet")
            })
    }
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

#[cfg(test)]
#[test]
fn accepted_packet_handlers_require_compound_artifact_ingress() {
    let ingress = include_str!("friend_packet_ingress.rs");
    let inbox = include_str!("../../hub-store/src/inbox/repository.rs");
    let account_view = include_str!("../../hub-store/src/account_view.rs");
    assert!(!ingress.contains("prepared_accepted.authority(),"));
    assert!(account_view.contains("artifact_subject() != ArtifactSubject::packet(packet_id)"));
    for handler in [
        "receive_text_message_with_prepared_authority",
        "receive_room_join_request_with_prepared_authority",
        "receive_room_join_granted_with_prepared_authority",
        "receive_room_invite_with_prepared_authority",
        "receive_content_offer_with_prepared_authority",
        "receive_content_provider_claim_with_prepared_authority",
        "receive_content_verified_receipt_with_prepared_authority",
        "receive_stream_offer_with_prepared_authority",
        "receive_stream_accept_with_prepared_authority",
        "receive_stream_reject_with_prepared_authority",
        "receive_stream_stop_with_prepared_authority",
        "receive_audio_offer_with_prepared_authority",
        "receive_audio_accept_with_prepared_authority",
        "receive_audio_reject_with_prepared_authority",
        "receive_audio_stop_with_prepared_authority",
    ] {
        let start = inbox.find(handler).expect("accepted handler exists");
        let signature = &inbox[start..start + 320];
        assert!(signature.contains("PreparedAcceptedArtifactIngress"));
    }
}

#[cfg(test)]
#[test]
fn receipt_crypto_is_prepared_before_typed_store_dispatch() {
    let ingress = include_str!("friend_packet_ingress.rs");
    let sequence = ingress
        .find("next_receipt_sequence(&verified_packet)")
        .expect("receipt sequence preparation exists");
    let signing = ingress[sequence..]
        .find("self.recipient.sign_receipt")
        .map(|offset| sequence + offset)
        .expect("receipt signing exists");
    let verification = ingress[signing..]
        .find("verify_receipt_for_manifest")
        .map(|offset| signing + offset)
        .expect("receipt verification exists");
    let dispatch = ingress[verification..]
        .find("let dispatch: Result<InboxReceiveOutcome, FriendPacketIngressError>")
        .map(|offset| verification + offset)
        .expect("typed store dispatch exists");
    let receipt_closure_start = ingress[verification..dispatch]
        .find("let build_receipt = move")
        .map(|offset| verification + offset)
        .expect("prepared receipt closure exists");
    let receipt_closure = &ingress[receipt_closure_start..dispatch];

    assert!(sequence < signing && signing < verification && verification < dispatch);
    assert!(!receipt_closure.contains("sign_receipt("));
    assert!(!receipt_closure.contains("verify_receipt_for_manifest("));
    assert!(ingress.contains("MAX_RECEIPT_SEQUENCE_PREPARE_ATTEMPTS: usize = 8"));
    assert!(ingress.contains("InboxStoreError::PreparedReceiptStateChanged"));
    let authoritative_lookup = ingress
        .find("lookup_authoritative_receipt(&verified_packet)")
        .expect("authoritative receipt lookup exists");
    let content_match = ingress[authoritative_lookup..]
        .find("match content")
        .map(|offset| authoritative_lookup + offset)
        .expect("typed content dispatch exists");
    let secondary_lookup = ["lookup", "_receipt("].concat();
    assert!(authoritative_lookup < content_match);
    assert!(
        ingress[authoritative_lookup..content_match]
            .contains("receive_authoritative_duplicate_with_prepared_accepted_artifact_ingress")
    );
    let receive_loop_end = ingress[content_match..]
        .find("// Receipt and envelope are durable")
        .map(|offset| content_match + offset)
        .expect("receipt loop end exists");
    let receipt_loop = &ingress[sequence..receive_loop_end];
    let archive_prepared_state = receipt_loop
        .find("MessageArchiveStoreError::PreparedStateChanged")
        .expect("archive prepared-state retry exists");
    assert!(
        receipt_loop[archive_prepared_state..]
            .contains("receipt_prepare_attempts < MAX_RECEIPT_SEQUENCE_PREPARE_ATTEMPTS")
    );
    assert!(!ingress.contains(&secondary_lookup));
}

#[cfg(test)]
#[test]
fn mailbox_durable_receipt_recovery_precedes_content_expiry_decrypt_and_current_authority() {
    let source = include_str!("friend_packet_ingress.rs");
    let receive = source.split_once("fn receive_inner(").unwrap().1;
    let lookup = receive
        .find("lookup_authoritative_receipt_for_exact_envelope")
        .unwrap();
    let immutable = receive.find("body.validate_immutable_shape()").unwrap();
    let full_after_miss = receive[lookup..]
        .find("body.validate_shape()")
        .map(|offset| lookup + offset)
        .unwrap();
    let content = receive
        .find("SupportedFriendPacketContent::validate")
        .unwrap();
    let current_authority = receive
        .find("prepare_mailbox_packet_artifact_authority_ingress")
        .unwrap();
    let decrypt = receive.find("decrypt_verified_packet(").unwrap();
    assert!(immutable < lookup);
    assert!(lookup < full_after_miss);
    assert!(lookup < content);
    assert!(lookup < current_authority);
    assert!(lookup < decrypt);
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
        | crate::FriendIngressError::PreparedReceiptAuthority(_) => {
            LocalDiagnosticFriendPacketFailure::LocalAuthority
        }
        crate::FriendIngressError::PeerGovernance(_)
        | crate::FriendIngressError::ArtifactAuthority(_)
        | crate::FriendIngressError::ArtifactGovernance(_)
        | crate::FriendIngressError::HistoricalArtifactGovernance(_)
        | crate::FriendIngressError::PeerAuthorityUnavailable
        | crate::FriendIngressError::PeerAuthorityRefreshRequired
        | crate::FriendIngressError::PeerAuthorityInvalid
        | crate::FriendIngressError::PeerManifestNotCurrent
        | crate::FriendIngressError::CurrentPeerDeviceInactive
        | crate::FriendIngressError::PeerDeviceAuthorityMismatch => {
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
