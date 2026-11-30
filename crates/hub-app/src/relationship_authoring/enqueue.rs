//! Enqueue decisions through the existing signed relationship owner.
use super::*;
impl FriendRequestAuthoring<'_> {
    /// Authors `draft` as the next event of `device`'s lane toward the peer,
    /// naming `draft.causal_parent`, and queues it for the peer, whose current
    /// manifest is `peer_manifest`, as a friend decision carrying the lane's
    /// active proof and `local_hub_card`; returns the event and its delivery.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn enqueue_decision<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local: &ValidatedManifestAuthority,
        local_hub_card: &HubCard,
        peer_manifest: &DeviceManifest,
        draft: DecisionDraft<'_>,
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
            .load_lane_recent(local_account, selector)?
            .map_or_else(Vec::new, |lane| lane.events);
        let head = lane_events
            .iter()
            .max_by_key(|event| hub_core::relationship::event_sort_key(event))
            .cloned();
        // ADR 0065: this device is its lane's only writer, so it alone closes a full epoch (or
        // one begun under an older manifest) and continues in the next.
        let closing = match close_lane_epoch_before(head.as_ref(), local.manifest.manifest_id) {
            Some(place) => {
                let closing = sign_lane_closing(device, peer_account, place, created_at_ms)?;
                lane_events.push(closing.clone());
                Some(closing)
            }
            None => None,
        };
        let place = next_lane_place(closing.as_ref().or(head.as_ref()))?;
        let mut causal_parents = vec![draft.causal_parent];
        causal_parents.extend(place.opened_after);
        causal_parents.sort_unstable();
        causal_parents.dedup();
        let id_body = RelationshipEventIdBody {
            ext: hub_core::relationship::RelationshipEventIdExtensions::at(
                place.epoch,
                place.opened_after,
            ),
            version: WireVersion::new(),
            account_id: local_account,
            peer_account,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: local.manifest.manifest_id,
            lane_seq: place.lane_seq,
            previous_event_id: place.previous,
            causal_parents: RelationshipCausalParents::new(causal_parents)?,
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
        })?;
        if let Some(closing) = &closing {
            require_accepted_event(&reduction, closing)?;
        }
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
        let mut records = Vec::with_capacity(2);
        if let Some(closing) = &closing {
            records.push(RelationshipDocumentRecord::relationship_event(closing)?);
        }
        records.push(RelationshipDocumentRecord::relationship_event(&event)?);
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
        let mut intent_seed = [0; 32];
        entropy.fill(&mut intent_seed)?;
        let receipts_allowed =
            crate::mailbox::receipts::receipt_emission_enabled(self.app.store(), local_account)?;
        let content_type = ContentType::new(FRIEND_DECISION_CONTENT_TYPE.to_owned())
            .map_err(|_| AcceptFriendRequestError::InvalidDecisionContentType)?;
        let follow_up = if draft.decision_kind == FriendDecisionKind::ACCEPTED
            && draft.acceptance.is_some_and(|plan| plan.has_reply_ticket())
            && self
                .app
                .store()
                .mailbox()
                .current_control_image(local_account)?
                .is_some()
        {
            Some(
                crate::mailbox::tickets::stage_exchange_draft(
                    self.app,
                    device,
                    local_account,
                    peer_account,
                    created_at_ms,
                    entropy,
                )
                .map_err(|error| {
                    AcceptFriendRequestError::MailboxRequest(Box::new(error.into()))
                })?,
            )
        } else {
            None
        };
        #[cfg(test)]
        crate::friend_test_hooks::reached(
            crate::friend_test_hooks::Keyed::BeforeDecisionEnqueue,
            crate::friend_test_hooks::app(self.app),
            self.app,
        );
        let delivery = self.app.store().mailbox().author_and_enqueue_relationship(
            hub_store::mailbox::send_intent::AuthoredRelationshipPacket {
                sender,
                peer: peer_account,
                expected_frontier: local.manifest.id_body.governance_heads.as_slice(),
                event: event.unsigned.event_id,
                lane: &reduction,
                records: &records,
                growth: &growth,
                acceptance: draft.acceptance,
                follow_up: follow_up.as_ref(),
                mailbox: hub_store::mailbox::send_intent::PacketSendOptions {
                    intent_seed,
                    receipts_allowed,
                },
            },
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
                        content_type: content_type.clone(),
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
        )?;
        let _ = self
            .app
            .publish_state_invalidation(local_account, [crate::StateInvalidationScope::Activity]);
        Ok((event, delivery))
    }

    pub(super) fn prepare_growth(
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
                Err(hub_store::RelationshipStoreError::RetirementCasConflict) if attempt == 0 => {
                    // A stale view is not a capacity refusal and must not evict a request.
                    continue;
                }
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
