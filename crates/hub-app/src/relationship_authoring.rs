use std::borrow::Borrow;

use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    document::RelationshipDocumentIdBody,
    friend::{
        FRIEND_DECISION_CONTENT_TYPE, FRIEND_REQUEST_CONTENT_TYPE, FriendDecisionBody,
        FriendDecisionPayload, FriendDisplayName, FriendRequestBody, FriendRequestPayload,
        FriendSmallAvatar,
    },
    hub_card::HubCard,
    ids::{AccountId, FriendRequestId},
    relationship::{
        RelationshipCausalParents, RelationshipContactAccepted, RelationshipContactRequested,
        RelationshipEventIdBody, RelationshipEventUnsigned, RelationshipLaneEvents,
        RelationshipLaneProof, SignedRelationshipEvent, derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_publication::RelationshipDocumentRecord,
    wire::{
        ContactState, ContentType, FriendDecisionKind, PacketKind, PayloadClass,
        RelationshipEventKind, WireVersion,
    },
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, PacketMetadata, encrypt_packet_with_nonce, verify_hub_card,
};
use hub_store::{OutboxDelivery, OutboxStoreError, RelationshipDocumentDescriptor, SenderSelector};
use hub_viewbase::{
    RelationshipDocument, RelationshipLaneInput, RelationshipLaneQuarantine,
    RelationshipLaneSelector, reduce_relationship_lane,
};

use crate::{
    HubApp, LocalManifestAuthority, RebuildAccountViewError,
    friend_ingress::{ValidatedManifestAuthority, validate_local_manifest_authority},
};

pub struct FriendRequestAuthoring<'app> {
    app: &'app HubApp,
}

impl<'app> FriendRequestAuthoring<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn request<E: EntropySource, D: Borrow<DeviceKeyBundle>>(
        &self,
        device: D,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        local_hub_card: &HubCard,
        peer_hub_card: &HubCard,
        display_name: FriendDisplayName,
        small_avatar: Option<FriendSmallAvatar>,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<AuthoredFriendRequest, AcceptFriendRequestError> {
        let device = device.borrow();
        let local = validate_local_manifest_authority(local_manifest_authority.into())?;
        validate_local_device(&local, device)?;
        let local_account = local.manifest.id_body.account_id;
        let verified_card = verify_hub_card(local_hub_card, &local.manifest)?;
        if verified_card.card().unsigned.account_id != local_account {
            return Err(AcceptFriendRequestError::LocalHubCardMismatch);
        }
        let peer = self
            .app
            .import_inline_contact_hub_card(local_account, peer_hub_card)?;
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
        let selected = RelationshipContactRequested {
            version: WireVersion::new(),
            request_id,
            peer_account,
            display_name: display_name.clone(),
            avatar_included: small_avatar.is_some(),
        };
        let id_body = RelationshipEventIdBody {
            version: WireVersion::new(),
            account_id: local_account,
            peer_account,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: local.manifest.manifest_id,
            lane_seq,
            previous_event_id: previous.map(|event| event.unsigned.event_id),
            causal_parents: RelationshipCausalParents::new(Vec::new())?,
            created_at_ms,
            event_kind: RelationshipEventKind::CONTACT_REQUESTED,
            event_body: BoundedBytes::new(encode_canonical_body(&selected)?)?,
        };
        let event = device.sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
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
        let proof = active_lane_proof(&reduction, &event)?;
        let payload = FriendRequestPayload {
            version: WireVersion::new(),
            request_id,
            proof,
            return_hub_card: local_hub_card.clone(),
            display_name,
            small_avatar,
        };
        let plaintext = encode_canonical_body(&payload)?;
        let record = RelationshipDocumentRecord::relationship_event(&event)?;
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
                        device,
                        &local.manifest,
                        peer.manifest(),
                        PacketMetadata {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms,
                            expires_at_ms: None,
                            kind: PacketKind::FRIEND_REQUEST,
                            content_type: ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned())
                                .expect("static friend request content type is valid"),
                            schema_version: 1,
                            payload_class: PayloadClass::INLINE,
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
        // Activity is derived from durable outbox evidence and can be recovered after a crash.
        let _ = self
            .app
            .activity()
            .publish_sent(device, &local.manifest, &delivery.envelope);
        let checkpoint = self.app.rebuild_account_view(local_account)?;
        require_contact_state(
            &checkpoint,
            peer_account,
            request_id,
            ContactState::PENDING,
            delivery.envelope.delivery_id,
        )?;
        self.app.notify_account_state_changed(local_account);
        let authority = self
            .app
            .prepare_packet_authority(&delivery.envelope, device)?;
        Ok(AuthoredFriendRequest {
            request: FriendRequestBody {
                version: WireVersion::new(),
                authority: authority.carrier,
                packet: delivery.envelope.clone(),
            },
            authority_plan: authority.page_plan,
            request_id,
            event,
            delivery,
            checkpoint,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn accept<E: EntropySource, D: Borrow<DeviceKeyBundle>>(
        &self,
        device: D,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        local_hub_card: &HubCard,
        peer_account: AccountId,
        request_id: FriendRequestId,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<AcceptedFriendRequest, AcceptFriendRequestError> {
        let device = device.borrow();
        let local = validate_local_manifest_authority(local_manifest_authority.into())?;
        validate_local_device(&local, device)?;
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
        let selected = RelationshipContactAccepted {
            version: WireVersion::new(),
            request_id,
            peer_account,
            requested_event_id: requested_event.unsigned.event_id,
        };
        let id_body = RelationshipEventIdBody {
            version: WireVersion::new(),
            account_id: local_account,
            peer_account,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: local.manifest.manifest_id,
            lane_seq,
            previous_event_id: previous.map(|event| event.unsigned.event_id),
            causal_parents: RelationshipCausalParents::new(vec![
                requested_event.unsigned.event_id,
            ])?,
            created_at_ms,
            event_kind: RelationshipEventKind::CONTACT_ACCEPTED,
            event_body: BoundedBytes::new(encode_canonical_body(&selected)?)?,
        };
        let event = device.sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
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
        let proof = active_lane_proof(&reduction, &event)?;
        let payload = FriendDecisionPayload {
            version: WireVersion::new(),
            request_id,
            decision_kind: FriendDecisionKind::ACCEPTED,
            proof,
            return_hub_card: local_hub_card.clone(),
        };
        let plaintext = encode_canonical_body(&payload)?;
        let peer_route = self
            .app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(AcceptFriendRequestError::PeerRouteUnavailable)?;
        let record = RelationshipDocumentRecord::relationship_event(&event)?;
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
                        device,
                        &local.manifest,
                        peer_route.manifest(),
                        PacketMetadata {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms,
                            expires_at_ms: None,
                            kind: PacketKind::FRIEND_DECISION,
                            content_type: ContentType::new(FRIEND_DECISION_CONTENT_TYPE.to_owned())
                                .expect("static friend decision content type is valid"),
                            schema_version: 1,
                            payload_class: PayloadClass::INLINE,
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
        let _ = self
            .app
            .activity()
            .publish_sent(device, &local.manifest, &delivery.envelope);
        let checkpoint = self.app.rebuild_account_view(local_account)?;
        require_contact_state(
            &checkpoint,
            peer_account,
            request_id,
            ContactState::ACCEPTED,
            delivery.envelope.delivery_id,
        )?;
        self.app.notify_account_state_changed(local_account);
        let authority = self
            .app
            .prepare_packet_authority(&delivery.envelope, device)?;
        Ok(AcceptedFriendRequest {
            decision: FriendDecisionBody {
                version: WireVersion::new(),
                authority: authority.carrier,
                packet: delivery.envelope.clone(),
            },
            authority_plan: authority.page_plan,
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
    ) -> Result<SignedRelationshipEvent, AcceptFriendRequestError> {
        let checkpoint = self
            .app
            .store()
            .account_views()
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
                contact.state == ContactState::PENDING && contact.request_id == Some(request_id)
            })
            .ok_or(AcceptFriendRequestError::PendingRequestUnavailable)?;
        let requested_event_id = contact
            .requested
            .as_ref()
            .ok_or(AcceptFriendRequestError::PendingRequestUnavailable)?
            .event_id;
        let descriptor_body = RelationshipDocumentIdBody {
            version: WireVersion::new(),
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
            let event = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())?;
            let body = &event.unsigned.id_body;
            if body.event_kind != RelationshipEventKind::CONTACT_REQUESTED
                || body.account_id != peer_account
                || body.peer_account != local_account
            {
                return Err(AcceptFriendRequestError::PendingRequestUnavailable);
            }
            let selected =
                decode_canonical_body::<RelationshipContactRequested>(body.event_body.as_slice())?;
            if selected.request_id == request_id && selected.peer_account == local_account {
                return Ok(event);
            }
        }
        Err(AcceptFriendRequestError::PendingRequestUnavailable)
    }
}

fn next_lane_seq(
    previous: Option<&SignedRelationshipEvent>,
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

/// `event`'s active lane proof: `reduction`'s verified events in the
/// (lane position, event id) order the proof's shape requires. The reduction
/// keeps them by event id alone, which differs from that order once the lane
/// holds two events -- a new request after an accepted one, as after an
/// unblock (plan slice S40b).
fn active_lane_proof(
    reduction: &hub_viewbase::RelationshipLaneReduction,
    event: &SignedRelationshipEvent,
) -> Result<RelationshipLaneProofCarrier, AcceptFriendRequestError> {
    let mut events = reduction.verified_events().to_vec();
    events.sort_by_key(|event| (event.unsigned.id_body.lane_seq, event.unsigned.event_id));
    Ok(RelationshipLaneProofCarrier::active(
        RelationshipLaneProof {
            version: WireVersion::new(),
            target_event_id: event.unsigned.event_id,
            events: RelationshipLaneEvents::new(events)?,
        },
    ))
}

fn require_accepted_event(
    reduction: &hub_viewbase::RelationshipLaneReduction,
    event: &SignedRelationshipEvent,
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
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    peer_account: AccountId,
    request_id: FriendRequestId,
    state: ContactState,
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
    local: &ValidatedManifestAuthority,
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

#[derive(Debug)]
pub struct AcceptedFriendRequest {
    pub decision: FriendDecisionBody,
    pub authority_plan: hub_core::sender_authority::ArtifactAuthorityPagePlan,
    pub event: SignedRelationshipEvent,
    pub delivery: OutboxDelivery,
    pub checkpoint: hub_core::account_view::AccountViewCheckpoint,
}

#[derive(Debug)]
pub struct AuthoredFriendRequest {
    pub request: FriendRequestBody,
    pub authority_plan: hub_core::sender_authority::ArtifactAuthorityPagePlan,
    pub request_id: FriendRequestId,
    pub event: SignedRelationshipEvent,
    pub delivery: OutboxDelivery,
    pub checkpoint: hub_core::account_view::AccountViewCheckpoint,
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
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    PacketRetryAuthority(#[from] crate::PacketRetryAuthorityError),
    #[error(transparent)]
    Outbox(#[from] OutboxStoreError),
    #[error(transparent)]
    AccountView(#[from] hub_store::AccountViewCheckpointStoreError),
    #[error(transparent)]
    Rebuild(#[from] RebuildAccountViewError),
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
