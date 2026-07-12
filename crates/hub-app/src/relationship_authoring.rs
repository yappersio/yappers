use std::sync::Arc;

use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body, encode_canonical_body_v2},
    document_v2::RelationshipDocumentIdBodyV1,
    friend_v2::{
        FRIEND_DECISION_CONTENT_TYPE_V2, FRIEND_REQUEST_CONTENT_TYPE_V2, FriendDecisionBodyV2,
        FriendDecisionPayloadV2, FriendDisplayNameV2, FriendRequestBodyV2, FriendRequestPayloadV2,
        FriendSmallAvatarV2,
    },
    hub_card::HubCardV1,
    ids::{AccountId, FriendRequestId},
    manifest::ManifestProofBytesV1,
    relationship::{
        RelationshipCausalParentsV1, RelationshipContactAcceptedV1, RelationshipContactRequestedV1,
        RelationshipEventIdBodyV1, RelationshipEventUnsignedV1, RelationshipLaneEventsV1,
        RelationshipLaneProofV1, SignedRelationshipEventV1, derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrierV2,
    relationship_publication::RelationshipDocumentRecordV1,
    wire::{
        ContactStateV2, ContentTypeV1, FriendDecisionKindV2, PacketKindV1, PayloadClassV1,
        RelationshipEventKindV1, WireVersionV1, WireVersionV2,
    },
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, PacketMetadataV1, encrypt_packet_with_nonce, verify_hub_card,
};
use hub_store::{OutboxDelivery, OutboxStoreError, RelationshipDocumentDescriptor, SenderSelector};
use hub_viewbase::{
    RelationshipDocument, RelationshipLaneInput, RelationshipLaneQuarantine,
    RelationshipLaneSelector, reduce_relationship_lane,
};

use crate::{
    HubApp, RebuildAccountViewV2Error,
    friend_ingress::{ValidatedManifestProof, validate_manifest_proof},
};

pub struct FriendRequestAuthoring<'app> {
    app: &'app HubApp,
}

impl<'app> FriendRequestAuthoring<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn request<E: EntropySource>(
        &self,
        device: Arc<DeviceKeyBundle>,
        local_manifest_proof: ManifestProofBytesV1,
        local_hub_card: &HubCardV1,
        peer_hub_card: &HubCardV1,
        display_name: FriendDisplayNameV2,
        small_avatar: Option<FriendSmallAvatarV2>,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<AuthoredFriendRequest, AcceptFriendRequestError> {
        let local = validate_manifest_proof(&local_manifest_proof)?;
        validate_local_device(&local, &device)?;
        let local_account = local.manifest.id_body.account_id;
        let verified_card = verify_hub_card(local_hub_card, &local.manifest)?;
        if verified_card.card().unsigned.account_id != local_account {
            return Err(AcceptFriendRequestError::LocalHubCardMismatch);
        }
        let peer = self.app.import_hub_card(peer_hub_card)?;
        let peer_account = peer.account_id();
        if peer_account == local_account {
            return Err(AcceptFriendRequestError::SelfRequest);
        }
        let selector = RelationshipLaneSelector {
            event_account: local_account,
            peer_account,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let mut lane_events = self
            .app
            .store()
            .relationships()
            .load_lane(local_account, selector)?
            .map_or_else(Vec::new, |lane| lane.events);
        let previous = lane_events
            .iter()
            .max_by_key(|event| event.unsigned.id_body.lane_seq);
        let lane_seq = next_lane_seq(previous)?;
        let mut request_id_bytes = [0_u8; 16];
        entropy.fill(&mut request_id_bytes)?;
        let request_id = FriendRequestId::from_bytes(request_id_bytes);
        let selected = RelationshipContactRequestedV1 {
            version: WireVersionV1::new(),
            request_id,
            peer_account,
        };
        let id_body = RelationshipEventIdBodyV1 {
            version: WireVersionV1::new(),
            account_id: local_account,
            peer_account,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: local.manifest.manifest_id,
            lane_seq,
            previous_event_id: previous.map(|event| event.unsigned.event_id),
            causal_parents: RelationshipCausalParentsV1::new(Vec::new())?,
            created_at_ms,
            event_kind: RelationshipEventKindV1::CONTACT_REQUESTED,
            event_body: BoundedBytes::new(encode_canonical_body(&selected)?)?,
        };
        let event = device.sign_relationship_event(RelationshipEventUnsignedV1 {
            version: WireVersionV1::new(),
            event_id: derive_relationship_event_id(&id_body)?,
            id_body,
        })?;
        lane_events.push(event.clone());
        let reduction = reduce_relationship_lane(RelationshipLaneInput {
            selector,
            governance: &local.governance,
            events: &lane_events,
            freeze_openings: &[],
            manifests: &local.catalog,
            quarantine: RelationshipLaneQuarantine::default(),
        })?;
        require_accepted_event(&reduction, &event)?;
        let proof = RelationshipLaneProofCarrierV2::active(RelationshipLaneProofV1 {
            version: WireVersionV1::new(),
            target_event_id: event.unsigned.event_id,
            events: RelationshipLaneEventsV1::new(reduction.verified_events().to_vec())?,
        });
        let payload = FriendRequestPayloadV2 {
            version: WireVersionV2::new(),
            request_id,
            proof,
            return_hub_card: local_hub_card.clone(),
            display_name,
            small_avatar,
        };
        let plaintext = encode_canonical_body_v2(&payload)?;
        let record = RelationshipDocumentRecordV1::relationship_event(&event)?;
        let sender = SenderSelector {
            account_id: local_account,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let delivery = self
            .app
            .store()
            .outbox()
            .enqueue_new_with_authored_relationship(
                sender,
                peer_account,
                entropy,
                |allocation, entropy| {
                    encrypt_packet_with_nonce(
                        &device,
                        &local.manifest,
                        peer.manifest(),
                        PacketMetadataV1 {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms,
                            expires_at_ms: None,
                            kind: PacketKindV1::FRIEND_REQUEST,
                            content_type: ContentTypeV1::new(
                                FRIEND_REQUEST_CONTENT_TYPE_V2.to_owned(),
                            )
                            .expect("static friend request content type is valid"),
                            schema_version: 2,
                            payload_class: PayloadClassV1::INLINE,
                        },
                        allocation.nonce,
                        &plaintext,
                        entropy,
                    )
                },
                local_account,
                event.unsigned.event_id,
                &reduction,
                std::slice::from_ref(&record),
            )?;
        let checkpoint = self.app.rebuild_account_view_v2(local_account)?;
        require_contact_state(
            &checkpoint,
            peer_account,
            request_id,
            ContactStateV2::PENDING,
            delivery.envelope.delivery_id,
        )?;
        Ok(AuthoredFriendRequest {
            request: FriendRequestBodyV2 {
                version: WireVersionV2::new(),
                sender_manifest_governance_proof: local_manifest_proof,
                packet: delivery.envelope.clone(),
            },
            request_id,
            event,
            delivery,
            checkpoint,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn accept<E: EntropySource>(
        &self,
        device: Arc<DeviceKeyBundle>,
        local_manifest_proof: ManifestProofBytesV1,
        local_hub_card: &HubCardV1,
        peer_account: AccountId,
        request_id: FriendRequestId,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<AcceptedFriendRequest, AcceptFriendRequestError> {
        let local = validate_manifest_proof(&local_manifest_proof)?;
        validate_local_device(&local, &device)?;
        let local_account = local.manifest.id_body.account_id;
        let verified_card = verify_hub_card(local_hub_card, &local.manifest)?;
        if verified_card.card().unsigned.account_id != local_account {
            return Err(AcceptFriendRequestError::LocalHubCardMismatch);
        }
        let requested_event = self.pending_request(local_account, peer_account, request_id)?;
        let selector = RelationshipLaneSelector {
            event_account: local_account,
            peer_account,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let mut lane_events = self
            .app
            .store()
            .relationships()
            .load_lane(local_account, selector)?
            .map_or_else(Vec::new, |lane| lane.events);
        let previous = lane_events
            .iter()
            .max_by_key(|event| event.unsigned.id_body.lane_seq);
        let lane_seq = next_lane_seq(previous)?;
        let selected = RelationshipContactAcceptedV1 {
            version: WireVersionV1::new(),
            request_id,
            peer_account,
            requested_event_id: requested_event.unsigned.event_id,
        };
        let id_body = RelationshipEventIdBodyV1 {
            version: WireVersionV1::new(),
            account_id: local_account,
            peer_account,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: local.manifest.manifest_id,
            lane_seq,
            previous_event_id: previous.map(|event| event.unsigned.event_id),
            causal_parents: RelationshipCausalParentsV1::new(vec![
                requested_event.unsigned.event_id,
            ])?,
            created_at_ms,
            event_kind: RelationshipEventKindV1::CONTACT_ACCEPTED,
            event_body: BoundedBytes::new(encode_canonical_body(&selected)?)?,
        };
        let event = device.sign_relationship_event(RelationshipEventUnsignedV1 {
            version: WireVersionV1::new(),
            event_id: derive_relationship_event_id(&id_body)?,
            id_body,
        })?;
        lane_events.push(event.clone());
        let reduction = reduce_relationship_lane(RelationshipLaneInput {
            selector,
            governance: &local.governance,
            events: &lane_events,
            freeze_openings: &[],
            manifests: &local.catalog,
            quarantine: RelationshipLaneQuarantine::default(),
        })?;
        require_accepted_event(&reduction, &event)?;
        let proof = RelationshipLaneProofCarrierV2::active(RelationshipLaneProofV1 {
            version: WireVersionV1::new(),
            target_event_id: event.unsigned.event_id,
            events: RelationshipLaneEventsV1::new(reduction.verified_events().to_vec())?,
        });
        let payload = FriendDecisionPayloadV2 {
            version: WireVersionV2::new(),
            request_id,
            decision_kind: FriendDecisionKindV2::ACCEPTED,
            proof,
            return_hub_card: local_hub_card.clone(),
        };
        let plaintext = encode_canonical_body_v2(&payload)?;
        let peer_route = self
            .app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(AcceptFriendRequestError::PeerRouteUnavailable)?;
        let record = RelationshipDocumentRecordV1::relationship_event(&event)?;
        let records = [record];
        let sender = SenderSelector {
            account_id: local_account,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let delivery = self
            .app
            .store()
            .outbox()
            .enqueue_new_with_authored_relationship(
                sender,
                peer_account,
                entropy,
                |allocation, entropy| {
                    encrypt_packet_with_nonce(
                        &device,
                        &local.manifest,
                        peer_route.manifest(),
                        PacketMetadataV1 {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms,
                            expires_at_ms: None,
                            kind: PacketKindV1::FRIEND_DECISION,
                            content_type: ContentTypeV1::new(
                                FRIEND_DECISION_CONTENT_TYPE_V2.to_owned(),
                            )
                            .expect("static friend decision content type is valid"),
                            schema_version: 2,
                            payload_class: PayloadClassV1::INLINE,
                        },
                        allocation.nonce,
                        &plaintext,
                        entropy,
                    )
                },
                local_account,
                event.unsigned.event_id,
                &reduction,
                &records,
            )?;
        let checkpoint = self.app.rebuild_account_view_v2(local_account)?;
        require_contact_state(
            &checkpoint,
            peer_account,
            request_id,
            ContactStateV2::ACCEPTED,
            delivery.envelope.delivery_id,
        )?;
        Ok(AcceptedFriendRequest {
            decision: FriendDecisionBodyV2 {
                version: WireVersionV2::new(),
                sender_manifest_governance_proof: local_manifest_proof,
                packet: delivery.envelope.clone(),
            },
            event,
            delivery,
            checkpoint,
        })
    }

    fn pending_request(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        request_id: FriendRequestId,
    ) -> Result<SignedRelationshipEventV1, AcceptFriendRequestError> {
        let checkpoint = self
            .app
            .store()
            .account_views_v2()
            .load_current_checkpoint(local_account)?
            .ok_or(AcceptFriendRequestError::AccountViewUnavailable)?;
        let contact = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .binary_search_by_key(&peer_account, |contact| contact.peer_account)
            .ok()
            .map(|index| &checkpoint.snapshot.id_body.contacts.as_slice()[index])
            .filter(|contact| {
                contact.state == ContactStateV2::PENDING && contact.request_id == Some(request_id)
            })
            .ok_or(AcceptFriendRequestError::PendingRequestUnavailable)?;
        let requested_event_id = contact
            .requested
            .as_ref()
            .ok_or(AcceptFriendRequestError::PendingRequestUnavailable)?
            .event_id;
        let descriptor_body = RelationshipDocumentIdBodyV1 {
            version: WireVersionV1::new(),
            owner_account: local_account,
            peer_account,
            generation: 1,
        };
        let descriptor = RelationshipDocumentDescriptor::new(descriptor_body.clone())?;
        let snapshot = self
            .app
            .store()
            .documents()
            .get_relationship(&descriptor)?
            .ok_or(AcceptFriendRequestError::PendingRequestUnavailable)?;
        let mut document = RelationshipDocument::load(descriptor_body, &snapshot.bytes)?;
        for record in document.records()? {
            if record.event_id != Some(requested_event_id) {
                continue;
            }
            let event =
                decode_canonical_body::<SignedRelationshipEventV1>(record.value.as_slice())?;
            let body = &event.unsigned.id_body;
            if body.event_kind != RelationshipEventKindV1::CONTACT_REQUESTED
                || body.account_id != peer_account
                || body.peer_account != local_account
            {
                return Err(AcceptFriendRequestError::PendingRequestUnavailable);
            }
            let selected = decode_canonical_body::<RelationshipContactRequestedV1>(
                body.event_body.as_slice(),
            )?;
            if selected.request_id == request_id && selected.peer_account == local_account {
                return Ok(event);
            }
        }
        Err(AcceptFriendRequestError::PendingRequestUnavailable)
    }
}

fn next_lane_seq(
    previous: Option<&SignedRelationshipEventV1>,
) -> Result<u16, AcceptFriendRequestError> {
    previous.map_or(Ok(1), |event| {
        event
            .unsigned
            .id_body
            .lane_seq
            .checked_add(1)
            .ok_or(AcceptFriendRequestError::LaneSequenceExhausted)
    })
}

fn require_accepted_event(
    reduction: &hub_viewbase::RelationshipLaneReduction,
    event: &SignedRelationshipEventV1,
) -> Result<(), AcceptFriendRequestError> {
    if reduction
        .accepted()
        .iter()
        .any(|accepted| accepted == event)
    {
        Ok(())
    } else {
        Err(AcceptFriendRequestError::EventRejected)
    }
}

fn require_contact_state(
    checkpoint: &hub_core::view_v2::AccountViewCheckpointV2,
    peer_account: AccountId,
    request_id: FriendRequestId,
    state: ContactStateV2,
    delivery_id: hub_core::ids::DeliveryId,
) -> Result<(), AcceptFriendRequestError> {
    let contact = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .binary_search_by_key(&peer_account, |contact| contact.peer_account)
        .ok()
        .map(|index| &checkpoint.snapshot.id_body.contacts.as_slice()[index]);
    if contact
        .is_some_and(|contact| contact.state == state && contact.request_id == Some(request_id))
    {
        Ok(())
    } else {
        Err(AcceptFriendRequestError::AuthoredViewMissing { delivery_id })
    }
}

fn validate_local_device(
    local: &ValidatedManifestProof,
    device: &DeviceKeyBundle,
) -> Result<(), AcceptFriendRequestError> {
    let entry = local
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == device.device_id() && entry.device_generation == device.generation()
        })
        .ok_or(AcceptFriendRequestError::LocalDeviceInactive)?;
    if entry.signing_public_key != device.signing_key().public_key()
        || entry.encryption_public_key != device.encryption_key().public_key()
    {
        return Err(AcceptFriendRequestError::LocalDeviceKeyMismatch);
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct AcceptedFriendRequest {
    pub decision: FriendDecisionBodyV2,
    pub event: SignedRelationshipEventV1,
    pub delivery: OutboxDelivery,
    pub checkpoint: hub_core::view_v2::AccountViewCheckpointV2,
}

#[derive(Clone, Debug)]
pub struct AuthoredFriendRequest {
    pub request: FriendRequestBodyV2,
    pub request_id: FriendRequestId,
    pub event: SignedRelationshipEventV1,
    pub delivery: OutboxDelivery,
    pub checkpoint: hub_core::view_v2::AccountViewCheckpointV2,
}

#[derive(Debug, thiserror::Error)]
pub enum AcceptFriendRequestError {
    #[error(transparent)]
    FriendIngress(#[from] crate::FriendIngressError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    CanonicalV2(#[from] hub_core::codec::CanonicalWireErrorV2),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    Relationship(#[from] hub_store::RelationshipStoreError),
    #[error(transparent)]
    DocumentStore(#[from] hub_store::DocumentStoreError),
    #[error(transparent)]
    RelationshipDocument(#[from] hub_viewbase::RelationshipDocumentError),
    #[error(transparent)]
    Lane(#[from] hub_viewbase::RelationshipLaneReduceError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    Outbox(#[from] OutboxStoreError),
    #[error(transparent)]
    AccountView(#[from] hub_store::AccountViewCheckpointStoreError),
    #[error(transparent)]
    Rebuild(#[from] RebuildAccountViewV2Error),
    #[error(transparent)]
    ImportHubCard(#[from] crate::ImportHubCardError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error("local device is not active in the proved manifest")]
    LocalDeviceInactive,
    #[error("local device keys do not match the proved manifest")]
    LocalDeviceKeyMismatch,
    #[error("local HubCard does not belong to the accepting account")]
    LocalHubCardMismatch,
    #[error("an account cannot send itself a friend request")]
    SelfRequest,
    #[error("current pending request evidence is unavailable")]
    PendingRequestUnavailable,
    #[error("current account view is unavailable")]
    AccountViewUnavailable,
    #[error("current peer route is unavailable")]
    PeerRouteUnavailable,
    #[error("authored Accept event was rejected by viewbase")]
    EventRejected,
    #[error("local relationship lane sequence is exhausted")]
    LaneSequenceExhausted,
    #[error(
        "relationship event committed for delivery {delivery_id:?}, but rebuilt view is unavailable"
    )]
    AuthoredViewMissing {
        delivery_id: hub_core::ids::DeliveryId,
    },
}
