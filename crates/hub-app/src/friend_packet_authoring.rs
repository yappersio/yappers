use std::sync::Arc;

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    content::{
        CONTENT_OFFER_CONTENT_TYPE, CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE, ContentOffer,
        ContentProviderHints, ContentVerifiedReceipt,
    },
    content_provider::{CONTENT_PROVIDER_CLAIM_CONTENT_TYPE, ContentProviderClaim},
    direct_message::{DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_REPLY_CONTENT_TYPE},
    friend::{
        FRIEND_DECISION_CONTENT_TYPE, FRIEND_REQUEST_CONTENT_TYPE, FriendDecisionPayload,
        FriendRequestPayload,
    },
    ids::{AccountId, DeliveryId},
    wire::{ContactState, ContentType, PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, PacketMetadata, SealedOutboxPayload, encrypt_packet_with_nonce,
    open_content_source, open_outbox_payload, reseal_content_offer, seal_outbox_payload,
};
use hub_store::{
    ContentTransferDirection, ContentTransferLeaseToken, ContentTransferRecord,
    ContentTransferState, MESSAGE_ARCHIVE_CONTENT_TYPE, OutboxDelivery, PublishedContent,
    SenderSelector,
};
use hub_viewbase::CompleteGovernance;

use crate::{
    CurrentManifestAuthority, HubApp, LocalManifestAuthority,
    friend_ingress::validate_local_manifest_authority,
};

pub struct FriendPacketAuthoring<'app> {
    app: &'app HubApp,
}

impl<'app> FriendPacketAuthoring<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue<E: EntropySource>(
        &self,
        device: Arc<DeviceKeyBundle>,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        peer_account: AccountId,
        content_type: ContentType,
        payload: &[u8],
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<OutboxDelivery, FriendPacketAuthoringError> {
        self.enqueue_with_payload_class(
            device.as_ref(),
            local_manifest_authority,
            peer_account,
            content_type,
            PayloadClass::INLINE,
            payload,
            created_at_ms,
            entropy,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_content_verified<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local_manifest_authority: &CurrentManifestAuthority,
        finalizing: &ContentTransferRecord,
        lease_token: ContentTransferLeaseToken,
        published: &PublishedContent,
        verified_at_ms: u64,
        entropy: &mut E,
    ) -> Result<OutboxDelivery, FriendPacketAuthoringError> {
        if finalizing.direction != ContentTransferDirection::Incoming
            || finalizing.state != ContentTransferState::Finalizing
        {
            return Err(FriendPacketAuthoringError::InvalidContentFinalization);
        }
        let local_manifest = local_manifest_authority.manifest();
        let local_account = local_manifest.id_body.account_id;
        validate_local_device(self.app, local_manifest, device)?;
        require_accepted_contact(self.app, local_account, finalizing.peer_account)?;
        let peer_route = self
            .app
            .store()
            .hub_cards()
            .current(finalizing.peer_account)?
            .ok_or(FriendPacketAuthoringError::PeerRouteUnavailable)?;
        let binding = &finalizing.offer.descriptor.binding;
        let receipt = ContentVerifiedReceipt {
            version: WireVersion::new(),
            content_id: binding.content_id,
            ciphertext_blob_hash: binding.ciphertext_blob_hash,
            ciphertext_bytes: binding.ciphertext_bytes,
            verified_at_ms,
        };
        let payload = encode_canonical_body(&receipt)?;
        let content_type = ContentType::new(CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE.to_owned())
            .map_err(|_| FriendPacketAuthoringError::InvalidProtocolConstant)?;
        let sender = SenderSelector {
            account_id: local_account,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let delivery = self.app.deliveries().enqueue_content_finalization(
            sender,
            finalizing.peer_account,
            local_manifest.id_body.governance_heads.as_slice(),
            finalizing.revision,
            lease_token,
            published,
            verified_at_ms,
            entropy,
            |allocation, entropy| {
                let envelope = encrypt_packet_with_nonce(
                    device,
                    local_manifest,
                    peer_route.manifest(),
                    PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: verified_at_ms,
                        expires_at_ms: None,
                        kind: PacketKind::GENERIC,
                        content_type: content_type.clone(),
                        schema_version: 1,
                        payload_class: PayloadClass::INLINE,
                    },
                    allocation.nonce,
                    &payload,
                    entropy,
                )?;
                let source = seal_outbox_payload(
                    device,
                    local_account,
                    allocation.delivery_id,
                    &payload,
                    entropy,
                )?
                .encode()?;
                Ok((envelope, source))
            },
        )?;
        let _ = self
            .app
            .activity()
            .publish_sent(device, local_manifest, &delivery.envelope);
        Ok(delivery)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn enqueue_content_provider_claim<E: EntropySource>(
        &self,
        device: Arc<DeviceKeyBundle>,
        local_manifest_authority: &CurrentManifestAuthority,
        peer_account: AccountId,
        expected_provider_revision: Option<u64>,
        provider_governance: &CompleteGovernance,
        provider_authority_guard: &hub_store::RoomAccountAuthorityGuard,
        claim: ContentProviderClaim,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<OutboxDelivery, FriendPacketAuthoringError> {
        let local_manifest = local_manifest_authority.manifest();
        let local_account = local_manifest.id_body.account_id;
        let payload = encode_canonical_body(&claim)?;
        let content_type = ContentType::new(CONTENT_PROVIDER_CLAIM_CONTENT_TYPE.to_owned())
            .map_err(|_| FriendPacketAuthoringError::InvalidProtocolConstant)?;
        validate_local_device(self.app, local_manifest, &device)?;
        require_accepted_contact(self.app, local_account, peer_account)?;
        let peer_route = self
            .app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(FriendPacketAuthoringError::PeerRouteUnavailable)?;
        let sender = SenderSelector {
            account_id: local_account,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let delivery = self.app.deliveries().enqueue_content_provider_claim(
            sender,
            peer_account,
            local_manifest.id_body.governance_heads.as_slice(),
            local_account,
            expected_provider_revision,
            provider_governance,
            provider_authority_guard,
            claim,
            created_at_ms,
            entropy,
            |allocation, entropy| {
                let envelope = encrypt_packet_with_nonce(
                    &device,
                    local_manifest,
                    peer_route.manifest(),
                    PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms,
                        expires_at_ms: None,
                        kind: PacketKind::GENERIC,
                        content_type: content_type.clone(),
                        schema_version: 1,
                        payload_class: PayloadClass::INLINE,
                    },
                    allocation.nonce,
                    &payload,
                    entropy,
                )?;
                let source = seal_outbox_payload(
                    &device,
                    local_account,
                    allocation.delivery_id,
                    &payload,
                    entropy,
                )?
                .encode()?;
                Ok((envelope, source))
            },
        )?;
        let _ = self
            .app
            .activity()
            .publish_sent(&device, local_manifest, &delivery.envelope);
        Ok(delivery)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn enqueue_with_payload_class<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        peer_account: AccountId,
        content_type: ContentType,
        payload_class: PayloadClass,
        payload: &[u8],
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<OutboxDelivery, FriendPacketAuthoringError> {
        crate::supported_friend_content::SupportedFriendPacketContent::validate(
            content_type.as_str(),
            1,
            payload_class,
        )?;
        let local = validate_local_manifest_authority(local_manifest_authority.into())?;
        let local_account = local.manifest.id_body.account_id;
        validate_local_device(self.app, &local.manifest, device)?;
        require_accepted_contact(self.app, local_account, peer_account)?;
        let peer_route = self
            .app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(FriendPacketAuthoringError::PeerRouteUnavailable)?;
        let sender = SenderSelector {
            account_id: local_account,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        // Test round 1, T20: a DM reply is archived like a plain DM; T29h: so
        // is a DM that carries files.
        let archive_text = payload_class == PayloadClass::INLINE
            && matches!(
                content_type.as_str(),
                MESSAGE_ARCHIVE_CONTENT_TYPE
                    | DIRECT_MESSAGE_REPLY_CONTENT_TYPE
                    | DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE
            );
        let build = |allocation: hub_store::OutboxAllocation, entropy: &mut E| {
            let envelope = encrypt_packet_with_nonce(
                device,
                &local.manifest,
                peer_route.manifest(),
                PacketMetadata {
                    delivery_id: allocation.delivery_id,
                    delivery_revision: allocation.delivery_revision,
                    packet_seq: allocation.packet_seq,
                    created_at_ms,
                    expires_at_ms: None,
                    kind: PacketKind::GENERIC,
                    content_type: content_type.clone(),
                    schema_version: 1,
                    payload_class,
                },
                allocation.nonce,
                payload,
                entropy,
            )?;
            let source = seal_outbox_payload(
                device,
                local_account,
                allocation.delivery_id,
                payload,
                entropy,
            )?
            .encode()?;
            Ok((envelope, source))
        };
        let deliveries = self.app.deliveries();
        let delivery = if archive_text {
            deliveries.enqueue_new_text_message_with_payload_source_at_governance_frontier(
                sender,
                peer_account,
                local.manifest.id_body.governance_heads.as_slice(),
                device,
                payload,
                created_at_ms,
                entropy,
                build,
            )
        } else {
            deliveries.enqueue_with_payload_source_at_governance_frontier(
                sender,
                peer_account,
                local.manifest.id_body.governance_heads.as_slice(),
                entropy,
                build,
            )
        }?;
        // Activity is derived from durable outbox evidence and can be recovered after a crash.
        let _ = self
            .app
            .activity()
            .publish_sent(device, &local.manifest, &delivery.envelope);
        Ok(delivery)
    }

    /// Re-encrypts pending delivery `delivery_id` for the recipient's current
    /// manifest when it names an older one, which the recipient cannot open:
    /// a generic packet, which needs an accepted contact, or a friend request
    /// or decision (test round 1, N3), which does not -- a request goes to a
    /// peer that is not a contact yet, and a removal to one that no longer
    /// is. A control packet keeps its sealed plaintext, so the refreshed
    /// packet carries the original relationship event, proof and request id.
    /// Returns nothing when the delivery already names the current manifest.
    pub async fn refresh_stale_recipient_manifest<E: EntropySource>(
        &self,
        device: Arc<DeviceKeyBundle>,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        delivery_id: DeliveryId,
        entropy: &mut E,
    ) -> Result<Option<OutboxDelivery>, FriendPacketAuthoringError> {
        let lock = self
            .app
            .delivery_lock(delivery_id)
            .ok_or(FriendPacketAuthoringError::CoordinationUnavailable)?;
        let _guard = lock.lock().await;
        let delivery = self
            .app
            .store()
            .outbox()
            .get(delivery_id)?
            .ok_or(FriendPacketAuthoringError::DeliveryUnavailable)?;
        let envelope = &delivery.envelope;
        let control = match envelope.kind {
            PacketKind::GENERIC => false,
            PacketKind::FRIEND_REQUEST | PacketKind::FRIEND_DECISION => true,
            _ => return Err(FriendPacketAuthoringError::UnsupportedDeliveryKind),
        };
        if control {
            validate_friend_control_metadata(envelope)?;
        } else {
            crate::supported_friend_content::SupportedFriendPacketContent::validate(
                envelope.content_type.as_str(),
                envelope.schema_version,
                envelope.payload_class,
            )?;
        }
        let local = validate_local_manifest_authority(local_manifest_authority.into())?;
        let local_account = local.manifest.id_body.account_id;
        validate_local_device(self.app, &local.manifest, &device)?;
        if envelope.from_account != local_account
            || envelope.from_device != device.device_id()
            || envelope.from_device_generation != device.generation()
        {
            return Err(FriendPacketAuthoringError::DeliverySenderMismatch);
        }
        if !control {
            require_accepted_contact(self.app, local_account, envelope.to_account)?;
        }
        let peer_route = self
            .app
            .store()
            .hub_cards()
            .current(envelope.to_account)?
            .ok_or(FriendPacketAuthoringError::PeerRouteUnavailable)?;
        if envelope.recipient_manifest_id == peer_route.manifest_id() {
            return Ok(None);
        }

        let source = self
            .app
            .store()
            .outbox()
            .payload_source(delivery_id)?
            .ok_or(FriendPacketAuthoringError::PayloadSourceUnavailable)?;
        let sealed = SealedOutboxPayload::decode(&source)?;
        let plaintext = open_outbox_payload(&device, local_account, delivery_id, &sealed)?;
        let old = envelope.clone();
        if control {
            validate_friend_control_payload(&old, &plaintext)?;
        } else if old.payload_class == PayloadClass::CONTENT_REF {
            if old.content_type.as_str() != CONTENT_OFFER_CONTENT_TYPE {
                return Err(FriendPacketAuthoringError::UnsupportedContentReference);
            }
            let existing = decode_canonical_body::<ContentOffer>(&plaintext)?;
            let transfer = self
                .app
                .store()
                .content_transfers()
                .get(existing.descriptor.binding.content_id)?
                .ok_or(FriendPacketAuthoringError::ContentSourceUnavailable)?;
            if transfer.offer != existing {
                return Err(FriendPacketAuthoringError::ContentOfferMismatch);
            }
            let content_source = transfer
                .source()
                .ok_or(FriendPacketAuthoringError::ContentSourceUnavailable)?;
            let content_key = open_content_source(
                &device,
                local_account,
                existing.descriptor.binding.content_id,
                content_source,
            )?;
            let mut resealed =
                reseal_content_offer(&existing, &content_key, peer_route.manifest(), entropy)?;
            local
                .manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .find(|entry| {
                    entry.device_id == device.device_id()
                        && entry.device_generation == device.generation()
                })
                .ok_or(FriendPacketAuthoringError::LocalDeviceInactive)?;
            resealed.descriptor.provider_hints = ContentProviderHints::new(Vec::new())
                .map_err(|_| FriendPacketAuthoringError::InvalidProviderHints)?;
            resealed
                .validate_shape()
                .map_err(|_| FriendPacketAuthoringError::InvalidProviderHints)?;
            let resealed_payload = encode_canonical_body(&resealed)?;
            let replacement_source = seal_outbox_payload(
                &device,
                local_account,
                delivery_id,
                &resealed_payload,
                entropy,
            )?
            .encode()?;
            let refreshed = self
                .app
                .deliveries()
                .refresh_content_offer_at_governance_frontier(
                    delivery_id,
                    local.manifest.id_body.governance_heads.as_slice(),
                    old.created_at_ms,
                    entropy,
                    |allocation, entropy| {
                        let envelope = encrypt_packet_with_nonce(
                            &device,
                            &local.manifest,
                            peer_route.manifest(),
                            PacketMetadata {
                                delivery_id: allocation.delivery_id,
                                delivery_revision: allocation.delivery_revision,
                                packet_seq: allocation.packet_seq,
                                created_at_ms: old.created_at_ms,
                                expires_at_ms: old.expires_at_ms,
                                kind: old.kind,
                                content_type: old.content_type.clone(),
                                schema_version: old.schema_version,
                                payload_class: old.payload_class,
                            },
                            allocation.nonce,
                            &resealed_payload,
                            entropy,
                        )?;
                        Ok((envelope, replacement_source, resealed))
                    },
                )?;
            let _ = self
                .app
                .activity()
                .publish_sent(&device, &local.manifest, &refreshed.envelope);
            return Ok(Some(refreshed));
        }
        let refreshed = self.app.deliveries().refresh_at_governance_frontier(
            delivery_id,
            local.manifest.id_body.governance_heads.as_slice(),
            entropy,
            |allocation, entropy| {
                encrypt_packet_with_nonce(
                    &device,
                    &local.manifest,
                    peer_route.manifest(),
                    PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: old.created_at_ms,
                        expires_at_ms: old.expires_at_ms,
                        kind: old.kind,
                        content_type: old.content_type.clone(),
                        schema_version: old.schema_version,
                        payload_class: old.payload_class,
                    },
                    allocation.nonce,
                    &plaintext,
                    entropy,
                )
            },
        )?;
        let _ = self
            .app
            .activity()
            .publish_sent(&device, &local.manifest, &refreshed.envelope);
        Ok(Some(refreshed))
    }
}

pub(crate) fn validate_local_device(
    app: &HubApp,
    manifest: &hub_core::manifest::DeviceManifest,
    device: &DeviceKeyBundle,
) -> Result<(), FriendPacketAuthoringError> {
    let account_id = manifest.id_body.account_id;
    let trusted = app
        .store()
        .manifests()
        .get_trusted(account_id, manifest.manifest_id)?
        .ok_or(FriendPacketAuthoringError::LocalManifestStale)?;
    let frontier = app.store().governance().frontier(account_id)?;
    if trusted != *manifest || frontier != manifest.id_body.governance_heads.as_slice() {
        return Err(FriendPacketAuthoringError::LocalManifestStale);
    }
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == device.device_id() && entry.device_generation == device.generation()
        })
        .ok_or(FriendPacketAuthoringError::LocalDeviceInactive)?;
    if entry.signing_public_key != device.signing_key().public_key()
        || entry.encryption_public_key != device.encryption_key().public_key()
    {
        return Err(FriendPacketAuthoringError::LocalDeviceKeyMismatch);
    }
    Ok(())
}

pub(crate) fn require_accepted_contact(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), FriendPacketAuthoringError> {
    let checkpoint = app
        .store()
        .account_views()
        .load_current_checkpoint(local_account)?
        .ok_or(FriendPacketAuthoringError::AccountViewUnavailable)?;
    let accepted = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .binary_search_by_key(&peer_account, |contact| contact.peer_account)
        .ok()
        .is_some_and(|index| {
            checkpoint.snapshot.id_body.contacts.as_slice()[index].state == ContactState::ACCEPTED
        });
    if accepted {
        Ok(())
    } else {
        Err(FriendPacketAuthoringError::ContactNotAccepted)
    }
}

/// The one metadata shape a friend request or decision is authored with
/// ([`crate::FriendRequestAuthoring`]): its kind's content type, schema 1,
/// inline.
fn validate_friend_control_metadata(
    envelope: &hub_core::packet::PacketEnvelope,
) -> Result<(), FriendPacketAuthoringError> {
    let content_type = if envelope.kind == PacketKind::FRIEND_REQUEST {
        FRIEND_REQUEST_CONTENT_TYPE
    } else {
        FRIEND_DECISION_CONTENT_TYPE
    };
    if envelope.content_type.as_str() != content_type
        || envelope.schema_version != 1
        || envelope.payload_class != PayloadClass::INLINE
    {
        return Err(FriendPacketAuthoringError::InvalidControlPayload);
    }
    Ok(())
}

/// `plaintext`, a pending friend control packet's sealed payload, is the
/// payload of its kind between its accounts, naming its own relationship
/// event and request.
fn validate_friend_control_payload(
    envelope: &hub_core::packet::PacketEnvelope,
    plaintext: &[u8],
) -> Result<(), FriendPacketAuthoringError> {
    let valid = if envelope.kind == PacketKind::FRIEND_REQUEST {
        decode_canonical_body::<FriendRequestPayload>(plaintext).is_ok_and(|payload| {
            payload
                .validate_for_accounts(envelope.from_account, envelope.to_account)
                .is_ok()
        })
    } else {
        decode_canonical_body::<FriendDecisionPayload>(plaintext).is_ok_and(|payload| {
            payload
                .validate_for_accounts(envelope.from_account, envelope.to_account)
                .is_ok()
        })
    };
    if valid {
        Ok(())
    } else {
        Err(FriendPacketAuthoringError::InvalidControlPayload)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPacketAuthoringError {
    #[error("friend packet content is unsupported")]
    UnsupportedFriendPacketContent,
    #[error(transparent)]
    FriendIngress(#[from] crate::FriendIngressError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    Governance(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    Manifest(#[from] hub_store::ManifestStoreError),
    #[error(transparent)]
    AccountView(#[from] hub_store::AccountViewCheckpointStoreError),
    #[error(transparent)]
    Outbox(#[from] hub_store::OutboxStoreError),
    #[error(transparent)]
    OutboxPayload(#[from] hub_crypto::OutboxPayloadError),
    #[error("local device is not active in proved manifest")]
    LocalDeviceInactive,
    #[error("local device keys do not match proved manifest")]
    LocalDeviceKeyMismatch,
    #[error("proved local manifest is not the current durable authority")]
    LocalManifestStale,
    #[error("current account view is unavailable")]
    AccountViewUnavailable,
    #[error("generic packets require an Accepted contact")]
    ContactNotAccepted,
    #[error("current peer route is unavailable")]
    PeerRouteUnavailable,
    #[error("delivery coordination is unavailable")]
    CoordinationUnavailable,
    #[error("pending delivery is unavailable")]
    DeliveryUnavailable,
    #[error("only friend packets, requests and decisions support recipient-manifest refresh")]
    UnsupportedDeliveryKind,
    #[error("pending friend control packet does not carry its own authored payload")]
    InvalidControlPayload,
    #[error("content reference kind does not support recipient-manifest refresh")]
    UnsupportedContentReference,
    #[error("pending delivery does not belong to the supplied local device")]
    DeliverySenderMismatch,
    #[error("durable local payload source is unavailable")]
    PayloadSourceUnavailable,
    #[error("durable sender content source is unavailable")]
    ContentSourceUnavailable,
    #[error("durable sender offer does not match pending delivery")]
    ContentOfferMismatch,
    #[error("content verification requires an incoming finalizing transfer")]
    InvalidContentFinalization,
    #[error("content verification protocol constant is invalid")]
    InvalidProtocolConstant,
    #[error("current local content provider hint is invalid")]
    InvalidProviderHints,
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    ContentOffer(#[from] hub_crypto::ContentOfferError),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    ContentSource(#[from] hub_crypto::SealedContentSourceError),
    #[error(transparent)]
    ContentTransfer(#[from] hub_store::ContentTransferStoreError),
}

impl From<crate::supported_friend_content::UnsupportedFriendPacketContent>
    for FriendPacketAuthoringError
{
    fn from(_: crate::supported_friend_content::UnsupportedFriendPacketContent) -> Self {
        Self::UnsupportedFriendPacketContent
    }
}
