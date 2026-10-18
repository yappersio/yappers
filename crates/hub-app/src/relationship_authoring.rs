use std::{
    borrow::Borrow,
    collections::{BTreeMap, BTreeSet},
};

use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    document::RelationshipDocumentIdBody,
    friend::{
        FRIEND_DECISION_CONTENT_TYPE, FRIEND_REQUEST_CONTENT_TYPE, FriendDecisionBody,
        FriendDecisionPayload, FriendDisplayName, FriendRequestBody, FriendRequestPayload,
        FriendRequestPayloadExt, FriendSmallAvatar,
    },
    hub_card::HubCard,
    ids::{AccountId, FriendRequestId, RelationshipEventId},
    manifest::DeviceManifest,
    relationship::{
        RelationshipCausalParents, RelationshipContactAccepted, RelationshipContactRemoved,
        RelationshipContactRequested, RelationshipEventIdBody, RelationshipEventUnsigned,
        RelationshipLaneEvents, RelationshipLaneProof, SignedRelationshipEvent,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_publication::RelationshipDocumentRecord,
    request_work::RequestWork,
    wire::{
        ContactState, ContentType, FriendDecisionKind, PacketKind, PayloadClass,
        RelationshipEventKind, WireVersion,
    },
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, PacketMetadata, encrypt_packet_for_devices,
    seal_outbox_payload, verify_hub_card,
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
        self.request_with_work(
            device,
            local_manifest_authority,
            local_hub_card,
            peer_hub_card,
            display_name,
            small_avatar,
            None,
            created_at_ms,
            entropy,
        )
    }

    /// [`Self::request`] carrying `work`, the proof of work the peer's published difficulty
    /// asked of a stranger (backlog item 7h). A pending request this device already sent is
    /// reused as it was.
    #[allow(clippy::too_many_arguments)]
    pub fn request_with_work<E: EntropySource, D: Borrow<DeviceKeyBundle>>(
        &self,
        device: D,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        local_hub_card: &HubCard,
        peer_hub_card: &HubCard,
        display_name: FriendDisplayName,
        small_avatar: Option<FriendSmallAvatar>,
        work: Option<RequestWork>,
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
        let request_lock = self
            .app
            .friend_request_lock(
                local_account,
                peer_hub_card.unsigned.account_id,
                device.device_id(),
                device.generation(),
            )
            .ok_or(AcceptFriendRequestError::RequestCoordinationUnavailable)?;
        let _request_guard = request_lock
            .lock()
            .map_err(|_| AcceptFriendRequestError::RequestCoordinationUnavailable)?;
        let peer = self
            .app
            .import_contact_hub_card(local_account, peer_hub_card)?;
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
        let lane_events = self
            .app
            .store()
            .relationships()
            .load_lane(local_account, selector)?
            .map_or_else(Vec::new, |lane| lane.events);
        if let Some(existing) =
            self.reuse_owned_pending_request(device, local_account, peer_account, &lane_events)?
        {
            return Ok(existing);
        }
        let _slot = self
            .app
            .reserve_friend_action(local_account, peer_account)?;
        let growth = self.prepare_growth(device, local_account, peer_account, created_at_ms)?;
        // The slot may have waited for a publication in flight, and an acceptance or removal
        // (which takes no request lock) may have grown the lane meanwhile: sign on the lane as
        // it is now.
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
            ext: FriendRequestPayloadExt {
                work,
                ..FriendRequestPayloadExt::default()
            },
        };
        let plaintext = encode_canonical_body(&payload)?;
        let record = RelationshipDocumentRecord::relationship_event(&event)?;
        let sender = SenderSelector {
            account_id: local_account,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let recipients = crate::delivery_retry::recipient_devices::served_devices(
            self.app,
            local_account,
            peer_account,
            peer.manifest(),
        );
        let delivery = self
            .app
            .store()
            .outbox()
            .enqueue_new_with_authored_relationship_admission(
                sender,
                peer_account,
                entropy,
                |allocation, entropy| {
                    let envelope = encrypt_packet_for_devices(
                        device,
                        &local.manifest,
                        peer.manifest(),
                        &recipients,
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
                    )?;
                    let source = seal_outbox_payload(
                        device,
                        local_account,
                        allocation.delivery_id,
                        &plaintext,
                        entropy,
                    )?
                    .encode()?;
                    Ok((envelope, source))
                },
                local_account,
                event.unsigned.event_id,
                &reduction,
                std::slice::from_ref(&record),
                &growth,
            )?;
        let _ = self
            .app
            .publish_state_invalidation(local_account, [crate::StateInvalidationScope::Activity]);
        let checkpoint = self
            .app
            .account_view_after_write(local_account)?
            .checkpoint()
            .clone();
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
        // A restored device asking a friend: a friend holding its backup may look soon.
        self.app.poke_restore_backup_search();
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
        self.accept_requested(
            device.borrow(),
            local_manifest_authority.into(),
            local_hub_card,
            peer_account,
            request_id,
            None,
            created_at_ms,
            entropy,
        )
    }

    /// Test round #32: accepts `requested`, a new request of a contact this account already
    /// holds as accepted (a device of it restored or behind its siblings), so the requester
    /// takes the friendship back; the contact stays accepted, and no request shows.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn accept_resync<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        local_hub_card: &HubCard,
        peer_account: AccountId,
        request_id: FriendRequestId,
        requested: SignedRelationshipEvent,
        history: Option<hub_core::relationship::RelationshipLaneEvents>,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<AcceptedFriendRequest, AcceptFriendRequestError> {
        self.accept_requested(
            device,
            local_manifest_authority.into(),
            local_hub_card,
            peer_account,
            request_id,
            Some((requested, history)),
            created_at_ms,
            entropy,
        )
    }

    /// `resync` names the request when the contact is already accepted; else the pending
    /// request `request_id` is read from the view.
    #[allow(clippy::too_many_arguments)]
    fn accept_requested<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local_manifest_authority: LocalManifestAuthority,
        local_hub_card: &HubCard,
        peer_account: AccountId,
        request_id: FriendRequestId,
        resync: Option<(
            SignedRelationshipEvent,
            Option<hub_core::relationship::RelationshipLaneEvents>,
        )>,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<AcceptedFriendRequest, AcceptFriendRequestError> {
        let local = validate_local_manifest_authority(local_manifest_authority.into())?;
        validate_local_device(&local, device)?;
        let local_account = local.manifest.id_body.account_id;
        let verified_card = verify_hub_card(local_hub_card, &local.manifest)?;
        if verified_card.card().unsigned.account_id != local_account {
            return Err(AcceptFriendRequestError::LocalHubCardMismatch);
        }
        let _slot = self
            .app
            .reserve_friend_action(local_account, peer_account)?;
        #[cfg(test)]
        crate::relationship_publication_settlement::run_between_reads_hook();
        let resyncing = resync.is_some();
        let (requested_event, history) = match resync {
            Some((event, history)) => (event, history),
            None => (
                self.pending_request(local_account, peer_account, request_id)?,
                None,
            ),
        };
        let peer_route = self
            .app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(AcceptFriendRequestError::PeerRouteUnavailable)?;
        let requested_event_id = requested_event.unsigned.event_id;
        let (event, delivery) = self.enqueue_decision(
            device,
            &local,
            local_hub_card,
            peer_route.manifest(),
            DecisionDraft {
                peer_account,
                request_id,
                decision_kind: FriendDecisionKind::ACCEPTED,
                event_kind: RelationshipEventKind::CONTACT_ACCEPTED,
                event_body: encode_canonical_body(&RelationshipContactAccepted {
                    version: WireVersion::new(),
                    request_id,
                    peer_account,
                    requested_event_id,
                })?,
                causal_parent: requested_event_id,
                history,
            },
            created_at_ms,
            entropy,
        )?;
        let checkpoint = self
            .app
            .account_view_after_write(local_account)?
            .checkpoint()
            .clone();
        if resyncing {
            // The contact may keep showing the first accepted request; it must stay accepted.
            require_accepted_contact(&checkpoint, peer_account, delivery.envelope.delivery_id)?;
        } else {
            require_contact_state(
                &checkpoint,
                peer_account,
                request_id,
                ContactState::ACCEPTED,
                delivery.envelope.delivery_id,
            )?;
        }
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

    /// Plan slice S40c: ends every friendship the local account still holds
    /// with `peer_account` in public ([`standing_friendships`]), each with an
    /// ordinary removal -- a `CONTACT_REMOVED` event on the local lane, queued
    /// for the peer as a `REMOVED` friend decision -- which the peer's device
    /// already understands: its contact closes, so neither side shows the
    /// other as a friend, and nothing in it says why. Blocking a friend sends
    /// it ([`crate::FriendPrivateDecisionAuthoring::block_ending_friendship`]),
    /// so the peer learns of no block. Returns nothing when no friendship
    /// stands.
    #[allow(clippy::too_many_arguments)]
    pub fn end_friendship<E: EntropySource, D: Borrow<DeviceKeyBundle>>(
        &self,
        device: D,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        local_hub_card: &HubCard,
        peer_account: AccountId,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<Vec<EndedFriendship>, AcceptFriendRequestError> {
        let device = device.borrow();
        let local = validate_local_manifest_authority(local_manifest_authority.into())?;
        validate_local_device(&local, device)?;
        let local_account = local.manifest.id_body.account_id;
        let verified_card = verify_hub_card(local_hub_card, &local.manifest)?;
        if verified_card.card().unsigned.account_id != local_account {
            return Err(AcceptFriendRequestError::LocalHubCardMismatch);
        }
        let standing = standing_friendships(self.app, local_account, peer_account)?;
        if standing.is_empty() {
            return Ok(Vec::new());
        }
        let peer_route = self
            .app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(AcceptFriendRequestError::PeerRouteUnavailable)?;
        let mut ended = Vec::with_capacity(standing.len());
        for (accepted_event_id, request_id) in standing {
            let (event, delivery) = self.enqueue_decision(
                device,
                &local,
                local_hub_card,
                peer_route.manifest(),
                DecisionDraft {
                    peer_account,
                    request_id,
                    decision_kind: FriendDecisionKind::REMOVED,
                    event_kind: RelationshipEventKind::CONTACT_REMOVED,
                    event_body: encode_canonical_body(&RelationshipContactRemoved {
                        version: WireVersion::new(),
                        request_id,
                        peer_account,
                        accepted_event_id,
                    })?,
                    causal_parent: accepted_event_id,
                    history: None,
                },
                created_at_ms,
                entropy,
            )?;
            let authority = self
                .app
                .prepare_packet_authority(&delivery.envelope, device)?;
            ended.push(EndedFriendship {
                decision: FriendDecisionBody {
                    version: WireVersion::new(),
                    authority: authority.carrier,
                    packet: delivery.envelope.clone(),
                },
                authority_plan: authority.page_plan,
                event,
                delivery,
            });
        }
        self.app.account_view_after_write(local_account)?;
        self.app
            .notify_peer_account_state_changed(local_account, peer_account);
        Ok(ended)
    }

    /// Authors `draft` as the next event of `device`'s lane toward the peer,
    /// naming `draft.causal_parent`, and queues it for the peer, whose current
    /// manifest is `peer_manifest`, as a friend decision carrying the lane's
    /// active proof and `local_hub_card`; returns the event and its delivery.
    #[allow(clippy::too_many_arguments)]
    fn enqueue_decision<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local: &ValidatedManifestAuthority,
        local_hub_card: &HubCard,
        peer_manifest: &DeviceManifest,
        draft: DecisionDraft,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<(SignedRelationshipEvent, OutboxDelivery), AcceptFriendRequestError> {
        let local_account = local.manifest.id_body.account_id;
        let peer_account = draft.peer_account;
        let growth = self.prepare_growth(device, local_account, peer_account, created_at_ms)?;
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
        let id_body = RelationshipEventIdBody {
            version: WireVersion::new(),
            account_id: local_account,
            peer_account,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: local.manifest.manifest_id,
            lane_seq,
            previous_event_id: previous.map(|event| event.unsigned.event_id),
            causal_parents: RelationshipCausalParents::new(vec![draft.causal_parent])?,
            created_at_ms,
            event_kind: draft.event_kind,
            event_body: BoundedBytes::new(draft.event_body)?,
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
            request_id: draft.request_id,
            decision_kind: draft.decision_kind,
            proof,
            return_hub_card: local_hub_card.clone(),
            ext: hub_core::friend::FriendDecisionPayloadExt {
                history: draft.history,
                ..Default::default()
            },
        };
        let plaintext = encode_canonical_body(&payload)?;
        let record = RelationshipDocumentRecord::relationship_event(&event)?;
        let records = [record];
        let sender = SenderSelector {
            account_id: local_account,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let recipients = crate::delivery_retry::recipient_devices::served_devices(
            self.app,
            local_account,
            peer_account,
            peer_manifest,
        );
        let delivery = self
            .app
            .store()
            .outbox()
            .enqueue_new_with_authored_relationship_admission(
                sender,
                peer_account,
                entropy,
                |allocation, entropy| {
                    let envelope = encrypt_packet_for_devices(
                        device,
                        &local.manifest,
                        peer_manifest,
                        &recipients,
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
                    )?;
                    let source = seal_outbox_payload(
                        device,
                        local_account,
                        allocation.delivery_id,
                        &plaintext,
                        entropy,
                    )?
                    .encode()?;
                    Ok((envelope, source))
                },
                local_account,
                event.unsigned.event_id,
                &reduction,
                &records,
                &growth,
            )?;
        let _ = self
            .app
            .publish_state_invalidation(local_account, [crate::StateInvalidationScope::Activity]);
        Ok((event, delivery))
    }

    fn reuse_owned_pending_request(
        &self,
        device: &DeviceKeyBundle,
        local: AccountId,
        peer: AccountId,
        events: &[SignedRelationshipEvent],
    ) -> Result<Option<AuthoredFriendRequest>, AcceptFriendRequestError> {
        let checkpoint = self
            .app
            .behind_relationship_publications(local, || self.app.rebuild_account_view(local))?;
        let Some(contact) = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == peer && contact.state == ContactState::PENDING)
        else {
            return Ok(None);
        };
        let Some(event) = contact.requested.as_ref().and_then(|requested| {
            events.iter().find(|event| {
                event.unsigned.event_id == requested.event_id
                    && event.unsigned.id_body.account_id == local
                    && event.unsigned.id_body.peer_account == peer
                    && event.unsigned.id_body.author_device_id == device.device_id()
                    && event.unsigned.id_body.author_device_generation == device.generation()
                    && event.unsigned.id_body.event_kind == RelationshipEventKind::CONTACT_REQUESTED
            })
        }) else {
            return Ok(None);
        };
        let mut cursor = None;
        // 10000 Pending max / 100-row pages; never chase concurrent churn indefinitely.
        for _ in 0..100 {
            let (page, next) = self
                .app
                .store()
                .outbox()
                .pending_account_page(local, cursor, 100)?;
            if page.len() > 100 || next.is_some_and(|next| cursor.is_some_and(|old| next <= old)) {
                return Err(AcceptFriendRequestError::PendingRequestUnavailable);
            }
            if page.is_empty() && next.is_none() {
                break;
            }
            cursor = next;
            for delivery in page {
                let envelope = &delivery.envelope;
                if envelope.kind != PacketKind::FRIEND_REQUEST
                    || envelope.to_account != peer
                    || envelope.from_device != device.device_id()
                    || envelope.from_device_generation != device.generation()
                {
                    continue;
                }
                if envelope.content_type.as_str() != FRIEND_REQUEST_CONTENT_TYPE
                    || envelope.schema_version != 1
                    || envelope.payload_class != PayloadClass::INLINE
                {
                    return Err(AcceptFriendRequestError::PendingRequestUnavailable);
                }
                let source = self
                    .app
                    .store()
                    .outbox()
                    .payload_source(envelope.delivery_id)?
                    .ok_or(AcceptFriendRequestError::PendingRequestUnavailable)?;
                let source = hub_crypto::SealedOutboxPayload::decode(&source)?;
                let plaintext =
                    hub_crypto::open_outbox_payload(device, local, envelope.delivery_id, &source)?;
                let payload = decode_canonical_body::<FriendRequestPayload>(&plaintext)?;
                if payload.validate_for_accounts(local, peer).is_err() {
                    return Err(AcceptFriendRequestError::PendingRequestUnavailable);
                }
                if payload.target_event().is_ok_and(|target| target == event)
                    && contact.request_id == Some(payload.request_id)
                {
                    // Prepare a fresh authority carrier without rewriting the owned original
                    // packet. Recipient-manifest resealing remains the existing retry path.
                    let authority = self.app.prepare_packet_authority(envelope, device)?;
                    return Ok(Some(AuthoredFriendRequest {
                        request: FriendRequestBody {
                            version: WireVersion::new(),
                            authority: authority.carrier,
                            packet: envelope.clone(),
                        },
                        authority_plan: authority.page_plan,
                        request_id: payload.request_id,
                        event: event.clone(),
                        delivery,
                        checkpoint,
                    }));
                }
            }
            if cursor.is_none() {
                break;
            }
        }
        // Retired, unreadable or delivered evidence cannot justify a second event
        // for this same still-pending owned request. Keep the existing lane intact.
        Err(AcceptFriendRequestError::PendingRequestUnavailable)
    }

    fn pending_request(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        request_id: FriendRequestId,
    ) -> Result<SignedRelationshipEvent, AcceptFriendRequestError> {
        // A relationship publication that began after the reservation leaves the current view
        // unpublished until it completes, so the request is read once it settles.
        let (view, _) = self
            .app
            .friend_view(local_account, crate::SettleWait::Wait)?;
        let checkpoint = view.checkpoint();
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

    fn prepare_growth(
        &self,
        device: &DeviceKeyBundle,
        local: AccountId,
        peer: AccountId,
        now_ms: u64,
    ) -> Result<hub_store::PreparedRelationshipGrowthAdmission, AcceptFriendRequestError> {
        for attempt in 0..2 {
            let (view, receipt) = self.app.friend_view(local, crate::SettleWait::Wait)?;
            match self
                .app
                .store()
                .relationships()
                .prepare_growth_admission_for_current(&receipt, &view, peer)
            {
                Ok(proof) => return Ok(proof),
                Err(error) => {
                    if attempt == 0
                        && self
                            .app
                            .store()
                            .relationships()
                            .usage(local)?
                            .peer_reservation_count
                            >= hub_core::limits::MAX_RELATIONSHIP_PEERS as u32
                    {
                        match self.app.friend_private_decisions().evict_oldest_pending(
                            device,
                            peer,
                            now_ms,
                            crate::SettleWait::Wait,
                        ) {
                            Ok(true) => continue,
                            Ok(false) => {}
                            Err(reason) => tracing::debug!(
                                ?reason,
                                "hard relationship capacity replacement deferred"
                            ),
                        }
                    }
                    return Err(error.into());
                }
            }
        }
        Err(AcceptFriendRequestError::RequestCoordinationUnavailable)
    }
}

/// One friend decision [`FriendRequestAuthoring::enqueue_decision`] authors:
/// its event's kind and canonical body, the one event it names, and the
/// decision packet's request and kind.
struct DecisionDraft {
    peer_account: AccountId,
    request_id: FriendRequestId,
    decision_kind: FriendDecisionKind,
    event_kind: RelationshipEventKind,
    event_body: Vec<u8>,
    causal_parent: RelationshipEventId,
    /// Test round #32: a re-sync acceptance's copy of the requester's own older events.
    history: Option<hub_core::relationship::RelationshipLaneEvents>,
}

/// Plan slice S40c: every friendship `local_account` and `peer_account` still
/// hold in public, as (its acceptance, its request): an acceptance on a lane
/// of the pair, in either direction, that no removal on any lane of the pair
/// names -- read from every lane this device holds that the account view
/// trusts. A block hides the contact from the local account alone; each of
/// these the peer still shows as a friendship until a removal ends it. A
/// relationship publication in flight leaves the current view unpublished
/// until it completes, so the view is read once it settles.
pub(crate) fn standing_friendships(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Vec<(RelationshipEventId, FriendRequestId)>, AcceptFriendRequestError> {
    let (view, _) = app.friend_view(local_account, crate::SettleWait::Wait)?;
    let checkpoint = view.checkpoint();
    let mut accepted = BTreeMap::new();
    let mut removed = BTreeSet::new();
    for head in checkpoint.snapshot.id_body.relationship_heads.as_slice() {
        let direction = (head.event_account, head.peer_account);
        if direction != (local_account, peer_account) && direction != (peer_account, local_account)
        {
            continue;
        }
        let selector = RelationshipLaneSelector {
            event_account: head.event_account,
            peer_account: head.peer_account,
            device_id: head.device_id,
            device_generation: head.device_generation,
        };
        let Some(lane) = app
            .store()
            .relationships()
            .load_lane(local_account, selector)?
        else {
            continue;
        };
        for event in &lane.events {
            let body = &event.unsigned.id_body;
            let bytes = body.event_body.as_slice();
            if body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED {
                let selected = decode_canonical_body::<RelationshipContactAccepted>(bytes)?;
                accepted.insert(event.unsigned.event_id, selected.request_id);
            } else if body.event_kind == RelationshipEventKind::CONTACT_REMOVED {
                let selected = decode_canonical_body::<RelationshipContactRemoved>(bytes)?;
                removed.insert(selected.accepted_event_id);
            }
        }
    }
    Ok(accepted
        .into_iter()
        .filter(|(event_id, _)| !removed.contains(event_id))
        .collect())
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

fn require_accepted_contact(
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    peer_account: AccountId,
    delivery_id: hub_core::ids::DeliveryId,
) -> Result<(), AcceptFriendRequestError> {
    let contacts = checkpoint.snapshot.id_body.contacts.as_slice();
    contacts
        .binary_search_by_key(&peer_account, |contact| contact.peer_account)
        .ok()
        .filter(|index| contacts[*index].state == ContactState::ACCEPTED)
        .map(|_| ())
        .ok_or(AcceptFriendRequestError::AuthoredViewMissing { delivery_id })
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

/// One friendship [`FriendRequestAuthoring::end_friendship`] ended: the
/// removal, and the decision that carries it to the peer.
#[derive(Debug)]
pub struct EndedFriendship {
    pub decision: FriendDecisionBody,
    pub authority_plan: hub_core::sender_authority::ArtifactAuthorityPagePlan,
    pub event: SignedRelationshipEvent,
    pub delivery: OutboxDelivery,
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
    #[error("Friend limit reached ({limit}); remove a friend to add another")]
    FriendLimitReached { limit: usize },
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
    #[error("friend request authoring coordination is unavailable")]
    RequestCoordinationUnavailable,
    #[error(transparent)]
    OutboxPayload(#[from] hub_crypto::OutboxPayloadError),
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
