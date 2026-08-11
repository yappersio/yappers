use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use hub_core::{
    audio::{
        AUDIO_ACCEPT_CONTENT_TYPE, AUDIO_OFFER_CONTENT_TYPE, AUDIO_REJECT_CONTENT_TYPE,
        AUDIO_STOP_CONTENT_TYPE,
    },
    codec::{CanonicalWireError, decode_canonical_body},
    content::{CONTENT_OFFER_CONTENT_TYPE, CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE, ContentOffer},
    content_provider::CONTENT_PROVIDER_CLAIM_CONTENT_TYPE,
    friend::{FriendPacketBody, ReceiptBody},
    manifest::{DeviceManifest, ManifestProofBytes},
    manifest_authority::ManifestAuthorityPage,
    packet::PacketEnvelope,
    receipt::ReceiptUnsigned,
    room_join::{
        ROOM_INVITE_CONTENT_TYPE, ROOM_JOIN_GRANTED_CONTENT_TYPE, ROOM_JOIN_REQUEST_CONTENT_TYPE,
    },
    stream::{
        STREAM_ACCEPT_CONTENT_TYPE, STREAM_OFFER_CONTENT_TYPE, STREAM_REJECT_CONTENT_TYPE,
        STREAM_STOP_CONTENT_TYPE,
    },
    wire::{ReceiptStatus, WireVersion},
};
use hub_crypto::{
    ContentOfferError, DeviceKeyBundle, OsEntropy, decrypt_verified_packet, open_content_offer,
    verify_receipt_for_manifest,
};
use hub_net::{
    AuthenticatedTransportPeer, FriendPacketService, FriendPacketServiceError, FriendReceipt,
};
use hub_store::{
    InboxReceiveKind, LocalDiagnosticDirection, LocalDiagnosticFriendPacketFailure,
    LocalDiagnosticObservation, LocalDiagnosticOutcome, LocalDiagnosticProtocol,
    MESSAGE_ARCHIVE_CONTENT_TYPE,
};
use hub_viewbase::validate_complete_governance;

use crate::{
    HubApp, StateInvalidationScope,
    friend_ingress::{
        ValidatedManifestAuthority, validate_manifest_authority, validate_manifest_proof,
    },
};

type Clock = fn() -> u64;

pub struct FriendPacketIngress {
    app: Arc<HubApp>,
    recipient: Arc<DeviceKeyBundle>,
    recipient_authority: crate::CurrentManifestAuthority,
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
            recipient_authority,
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

    pub fn receive(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
    ) -> Result<ReceiptBody, FriendPacketIngressError> {
        Ok(self
            .receive_with_authority_pages(peer, body, Vec::new())?
            .body)
    }

    pub fn receive_with_authority_pages(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
        authority_pages: Vec<ManifestAuthorityPage>,
    ) -> Result<FriendReceipt, FriendPacketIngressError> {
        let now_ms = (self.clock)();
        let byte_count = u64::try_from(body.packet.ciphertext.len()).unwrap_or(u64::MAX);
        let result = self.receive_inner(Some(peer.endpoint_id()), body, authority_pages, now_ms);
        self.record_diagnostic(now_ms, byte_count, &result);
        result
    }

    pub fn receive_from_mailbox(
        &self,
        body: FriendPacketBody,
    ) -> Result<ReceiptBody, FriendPacketIngressError> {
        Ok(self
            .receive_from_mailbox_with_authority_pages(body, Vec::new())?
            .body)
    }

    pub fn receive_from_mailbox_with_authority_pages(
        &self,
        body: FriendPacketBody,
        authority_pages: Vec<ManifestAuthorityPage>,
    ) -> Result<FriendReceipt, FriendPacketIngressError> {
        let now_ms = (self.clock)();
        let byte_count = u64::try_from(body.packet.ciphertext.len()).unwrap_or(u64::MAX);
        let result = self.receive_inner(None, body, authority_pages, now_ms);
        self.record_diagnostic(now_ms, byte_count, &result);
        result
    }

    fn receive_inner(
        &self,
        authenticated_sender: Option<hub_core::ids::IrohEndpointId>,
        body: FriendPacketBody,
        authority_pages: Vec<ManifestAuthorityPage>,
        now_ms: u64,
    ) -> Result<FriendReceipt, FriendPacketIngressError> {
        body.validate_shape()?;
        let envelope = &body.packet;
        let sender =
            validate_manifest_authority(&body.sender_manifest_governance_proof, &authority_pages)?;
        let authority_guard =
            self.require_current_sender_authority(authenticated_sender, envelope, &sender)?;
        let (verified_packet, plaintext) = decrypt_verified_packet(
            &self.recipient,
            &self.recipient_manifest,
            &sender.manifest,
            envelope,
            now_ms,
        )?;
        let room_lifecycle_id = match envelope.content_type.as_str() {
            ROOM_INVITE_CONTENT_TYPE => {
                Some(decode_canonical_body::<hub_core::room_join::RoomInvite>(&plaintext)?.room_id)
            }
            ROOM_JOIN_REQUEST_CONTENT_TYPE => Some(
                decode_canonical_body::<hub_core::room_join::RoomJoinRequest>(&plaintext)?.room_id,
            ),
            ROOM_JOIN_GRANTED_CONTENT_TYPE => Some(
                decode_canonical_body::<hub_core::room_join::RoomJoinGranted>(&plaintext)?
                    .bootstrap_membership
                    .room_id,
            ),
            _ => None,
        };
        #[cfg(test)]
        if let Some(hook) = &self.before_store_receive {
            hook();
        }
        let build_receipt = |context: hub_store::InboxReceiveContext<'_>| {
            let receipt = self.recipient.sign_receipt(ReceiptUnsigned {
                version: WireVersion::new(),
                delivery_id: context.envelope.delivery_id,
                delivery_revision: context.envelope.delivery_revision,
                packet_id: context.envelope.packet_id,
                sender_account: context.envelope.from_account,
                receiver_account: context.envelope.to_account,
                receiving_device: self.recipient.device_id(),
                receiving_device_generation: self.recipient.generation(),
                recipient_manifest_id: context.envelope.recipient_manifest_id,
                receipt_seq: context.receipt_seq,
                status: ReceiptStatus::RECEIVED,
                received_at_ms: now_ms,
            })?;
            verify_receipt_for_manifest(&receipt, &self.recipient_manifest).map_err(Into::into)
        };
        let outcome = match envelope.content_type.as_str() {
            MESSAGE_ARCHIVE_CONTENT_TYPE => self.app.store().inbox().receive_text_message(
                &verified_packet,
                &authority_guard,
                &self.recipient,
                &plaintext,
                now_ms,
                &mut OsEntropy,
                build_receipt,
            )?,
            ROOM_JOIN_REQUEST_CONTENT_TYPE => self.app.store().inbox().receive_room_join_request(
                &verified_packet,
                &authority_guard,
                &plaintext,
                build_receipt,
            )?,
            ROOM_JOIN_GRANTED_CONTENT_TYPE => self.app.store().inbox().receive_room_join_granted(
                &verified_packet,
                &authority_guard,
                &plaintext,
                now_ms,
                build_receipt,
            )?,
            ROOM_INVITE_CONTENT_TYPE => self.app.store().inbox().receive_room_invite(
                &verified_packet,
                &authority_guard,
                &plaintext,
                now_ms,
                build_receipt,
            )?,
            CONTENT_OFFER_CONTENT_TYPE => {
                let offer = decode_canonical_body::<ContentOffer>(&plaintext)?;
                open_content_offer(&self.recipient, &self.recipient_manifest, &offer)?;
                self.app.store().inbox().receive_content_offer(
                    &verified_packet,
                    &authority_guard,
                    &plaintext,
                    now_ms,
                    build_receipt,
                )?
            }
            CONTENT_PROVIDER_CLAIM_CONTENT_TYPE => {
                let peer_authority = self
                    .app
                    .store()
                    .peer_governance()
                    .snapshot(envelope.to_account, envelope.from_account)?
                    .ok_or(FriendPacketIngressError::PeerGovernanceUnavailable)?;
                let room_authority_guard =
                    self.app.store().peer_governance().room_authority_guard(
                        envelope.to_account,
                        envelope.from_account,
                        &sender.operations,
                        &peer_authority.frontier,
                    )?;
                self.app.store().inbox().receive_content_provider_claim(
                    &verified_packet,
                    &authority_guard,
                    &plaintext,
                    &sender.governance,
                    &room_authority_guard,
                    now_ms,
                    build_receipt,
                )?
            }
            CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE => {
                self.app.store().inbox().receive_content_verified_receipt(
                    &verified_packet,
                    &authority_guard,
                    &plaintext,
                    now_ms,
                    build_receipt,
                )?
            }
            STREAM_OFFER_CONTENT_TYPE => self.app.store().inbox().receive_stream_offer(
                &verified_packet,
                &authority_guard,
                &plaintext,
                now_ms,
                build_receipt,
            )?,
            STREAM_ACCEPT_CONTENT_TYPE => self.app.store().inbox().receive_stream_accept(
                &verified_packet,
                &authority_guard,
                &plaintext,
                now_ms,
                build_receipt,
            )?,
            STREAM_REJECT_CONTENT_TYPE => self.app.store().inbox().receive_stream_reject(
                &verified_packet,
                &authority_guard,
                &plaintext,
                now_ms,
                build_receipt,
            )?,
            STREAM_STOP_CONTENT_TYPE => self.app.store().inbox().receive_stream_stop(
                &verified_packet,
                &authority_guard,
                &plaintext,
                now_ms,
                build_receipt,
            )?,
            AUDIO_OFFER_CONTENT_TYPE => self.app.store().inbox().receive_audio_offer(
                &verified_packet,
                &authority_guard,
                &plaintext,
                now_ms,
                build_receipt,
            )?,
            AUDIO_ACCEPT_CONTENT_TYPE => self.app.store().inbox().receive_audio_accept(
                &verified_packet,
                &authority_guard,
                &plaintext,
                now_ms,
                build_receipt,
            )?,
            AUDIO_REJECT_CONTENT_TYPE => self.app.store().inbox().receive_audio_reject(
                &verified_packet,
                &authority_guard,
                &plaintext,
                now_ms,
                build_receipt,
            )?,
            AUDIO_STOP_CONTENT_TYPE => self.app.store().inbox().receive_audio_stop(
                &verified_packet,
                &authority_guard,
                &plaintext,
                now_ms,
                build_receipt,
            )?,
            _ => self.app.store().inbox().receive_from_accepted_contact(
                &verified_packet,
                &authority_guard,
                build_receipt,
            )?,
        };
        // Receipt and envelope are durable; a failed derived publication is restart-recoverable.
        let _ = self.app.activity().publish_received(
            &self.recipient,
            &self.recipient_manifest,
            envelope,
            &outcome.receipt,
        );
        if outcome.kind == InboxReceiveKind::NewDelivery
            && envelope.content_type.as_str() == MESSAGE_ARCHIVE_CONTENT_TYPE
        {
            let _ = self.app.publish_state_invalidation(
                envelope.to_account,
                [StateInvalidationScope::Conversation {
                    peer_account_id: envelope.from_account,
                }],
            );
        }
        if outcome.kind == InboxReceiveKind::NewDelivery {
            if envelope.content_type.as_str() == ROOM_JOIN_GRANTED_CONTENT_TYPE {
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
        let receipt_authority = self
            .recipient_authority
            .for_receipt(&self.recipient, &outcome.receipt)?;
        let receipt = ReceiptBody {
            version: WireVersion::new(),
            receiver_manifest_governance_proof: receipt_authority.carrier,
            receipt: outcome.receipt,
        };
        receipt
            .validate_shape()
            .map_err(|_| FriendPacketIngressError::InvalidReceiptCarrier)?;
        Ok(FriendReceipt {
            body: receipt,
            authority_pages: receipt_authority.pages,
        })
    }

    fn require_current_sender_authority(
        &self,
        authenticated_sender: Option<hub_core::ids::IrohEndpointId>,
        envelope: &PacketEnvelope,
        sender: &ValidatedManifestAuthority,
    ) -> Result<hub_store::PeerGovernanceFrontierGuard, FriendPacketIngressError> {
        let (snapshot, authority_guard) = self
            .app
            .store()
            .peer_governance()
            .snapshot_with_guard(envelope.to_account, envelope.from_account)?;
        let snapshot = snapshot.ok_or(FriendPacketIngressError::SenderAuthorityUnavailable)?;
        if snapshot.frontier.refresh_required {
            return Err(FriendPacketIngressError::SenderAuthorityRefreshRequired);
        }
        let current_governance =
            validate_complete_governance(envelope.from_account, &snapshot.operations)
                .map_err(|_| FriendPacketIngressError::SenderAuthorityInvalid)?;
        let current_manifest = current_governance
            .authority_snapshot()
            .map_err(|_| FriendPacketIngressError::SenderAuthorityInvalid)?;
        let current_manifest = current_manifest.manifest();
        if current_manifest.manifest_id != envelope.sender_manifest_id {
            return Err(FriendPacketIngressError::SenderManifestNotCurrent);
        }
        let proved_entry = sender
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == envelope.from_device
                    && entry.device_generation == envelope.from_device_generation
            })
            .ok_or(FriendPacketIngressError::SenderDeviceInactive)?;
        let current_entry = current_manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == envelope.from_device
                    && entry.device_generation == envelope.from_device_generation
            })
            .ok_or(FriendPacketIngressError::CurrentSenderDeviceInactive)?;
        if current_entry != proved_entry {
            return Err(FriendPacketIngressError::SenderDeviceAuthorityMismatch);
        }
        if authenticated_sender.is_some_and(|endpoint_id| {
            current_entry.transport_binding.unsigned.iroh_endpoint_id != endpoint_id
        }) {
            return Err(FriendPacketIngressError::TransportBindingMismatch);
        }
        Ok(authority_guard)
    }

    fn record_diagnostic(
        &self,
        occurred_at_ms: u64,
        byte_count: u64,
        result: &Result<FriendReceipt, FriendPacketIngressError>,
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
        authority_pages: Vec<ManifestAuthorityPage>,
    ) -> Result<FriendReceipt, FriendPacketServiceError> {
        self.receive_with_authority_pages(peer, body, authority_pages)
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
    #[error(transparent)]
    FriendIngress(#[from] crate::FriendIngressError),
    #[error(transparent)]
    Outer(#[from] hub_core::friend::FriendCarrierError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    ContentOffer(#[from] ContentOfferError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Inbox(#[from] hub_store::InboxStoreError),
    #[error(transparent)]
    PeerGovernance(#[from] hub_store::PeerGovernanceStoreError),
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
    #[error("authenticated Iroh peer does not match sender transport binding")]
    TransportBindingMismatch,
    #[error("current peer governance is unavailable for provider claim admission")]
    PeerGovernanceUnavailable,
    #[error("generated receipt carrier is invalid")]
    InvalidReceiptCarrier,
    #[error(transparent)]
    LocalAuthority(#[from] crate::ManifestAuthorityError),
}

impl FriendPacketIngressError {
    const fn diagnostic_failure(&self) -> LocalDiagnosticFriendPacketFailure {
        match self {
            Self::Outer(_) => LocalDiagnosticFriendPacketFailure::Carrier,
            Self::LocalAuthority(_) => LocalDiagnosticFriendPacketFailure::LocalAuthority,
            Self::SenderDeviceInactive => LocalDiagnosticFriendPacketFailure::ManifestProof,
            Self::PeerGovernance(_)
            | Self::SenderAuthorityUnavailable
            | Self::SenderAuthorityRefreshRequired
            | Self::SenderAuthorityInvalid
            | Self::SenderManifestNotCurrent
            | Self::CurrentSenderDeviceInactive
            | Self::SenderDeviceAuthorityMismatch
            | Self::PeerGovernanceUnavailable => {
                LocalDiagnosticFriendPacketFailure::SenderAuthority
            }
            Self::TransportBindingMismatch => LocalDiagnosticFriendPacketFailure::TransportBinding,
            Self::Crypto(_) => LocalDiagnosticFriendPacketFailure::PacketCrypto,
            Self::FriendIngress(error) => friend_ingress_diagnostic_failure(error),
            Self::ContentOffer(_) | Self::Canonical(_) => {
                LocalDiagnosticFriendPacketFailure::Payload
            }
            Self::Inbox(_) => LocalDiagnosticFriendPacketFailure::DurableIngress,
            Self::RecipientDeviceInactive | Self::RecipientKeyMismatch => {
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
        crate::FriendIngressError::LocalAuthority(_) => {
            LocalDiagnosticFriendPacketFailure::LocalAuthority
        }
        crate::FriendIngressError::PeerGovernance(_)
        | crate::FriendIngressError::PeerAuthorityUnavailable
        | crate::FriendIngressError::PeerAuthorityRefreshRequired
        | crate::FriendIngressError::PeerAuthorityInvalid
        | crate::FriendIngressError::PeerManifestNotCurrent
        | crate::FriendIngressError::CurrentPeerDeviceInactive
        | crate::FriendIngressError::PeerDeviceAuthorityMismatch => {
            LocalDiagnosticFriendPacketFailure::SenderAuthority
        }
        crate::FriendIngressError::TransportBindingMismatch => {
            LocalDiagnosticFriendPacketFailure::TransportBinding
        }
        crate::FriendIngressError::Crypto(_) => LocalDiagnosticFriendPacketFailure::PacketCrypto,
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
        crate::FriendIngressError::Inbox(_) => LocalDiagnosticFriendPacketFailure::DurableIngress,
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
                FriendPacketIngressError::Crypto(hub_crypto::CryptoError::InvalidSignature),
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
                FriendPacketIngressError::TransportBindingMismatch,
                Failure::TransportBinding,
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
                crate::FriendIngressError::Crypto(hub_crypto::CryptoError::InvalidSignature),
                Failure::PacketCrypto,
            ),
            (
                crate::FriendIngressError::PeerAuthorityUnavailable,
                Failure::SenderAuthority,
            ),
            (
                crate::FriendIngressError::TransportBindingMismatch,
                Failure::TransportBinding,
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
