//! End decisions through the existing signed relationship owner.
use super::*;
impl FriendRequestAuthoring<'_> {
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
        let standing = standing_friendships(self.app, local_account, peer_account)?;
        self.end_friendship_validated(
            device,
            &local,
            local_hub_card,
            peer_account,
            created_at_ms,
            standing,
            entropy,
        )
    }

    /// [`Self::end_friendship`] over a standing set already read for this pass: the caller
    /// read the view once for every blocked or ignored peer.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn end_friendship_standing<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        local_hub_card: &HubCard,
        peer_account: AccountId,
        created_at_ms: u64,
        standing: Vec<(RelationshipEventId, FriendRequestId)>,
        entropy: &mut E,
    ) -> Result<Vec<EndedFriendship>, AcceptFriendRequestError> {
        let local = validate_local_manifest_authority(local_manifest_authority.into())?;
        validate_local_device(&local, device)?;
        self.end_friendship_validated(
            device,
            &local,
            local_hub_card,
            peer_account,
            created_at_ms,
            standing,
            entropy,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn end_friendship_validated<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local: &ValidatedManifestAuthority,
        local_hub_card: &HubCard,
        peer_account: AccountId,
        created_at_ms: u64,
        standing: Vec<(RelationshipEventId, FriendRequestId)>,
        entropy: &mut E,
    ) -> Result<Vec<EndedFriendship>, AcceptFriendRequestError> {
        let local_account = local.manifest.id_body.account_id;
        let verified_card = verify_hub_card(local_hub_card, local)?;
        if verified_card.card().unsigned.account_id != local_account {
            return Err(AcceptFriendRequestError::LocalHubCardMismatch);
        }
        if standing.is_empty() {
            return Ok(Vec::new());
        }
        let peer_manifest = crate::delivery_retry::recipient_devices::current_manifest(
            self.app,
            local_account,
            peer_account,
        )
        .map_err(|_| AcceptFriendRequestError::PeerRouteUnavailable)?;
        // The requests the friendship leaves open beside it.
        let open_requests = open_own_requests(self.app, local_account, peer_account)?;
        // The friendship's end withdraws them, so neither a removal's skew window nor a crossed
        // request of the peer's revives them as this account's consent. Each travels as an
        // ordinary withdrawal through the outbox, like a renewed request's; they go first, so a
        // retry after a failed removal still finds the friendship standing and ends it.
        for (request_id, requested_event_id) in open_requests {
            self.enqueue_decision(
                device,
                local,
                local_hub_card,
                &peer_manifest,
                DecisionDraft {
                    peer_account,
                    request_id,
                    decision_kind: FriendDecisionKind::WITHDRAWN,
                    event_kind: RelationshipEventKind::REQUEST_WITHDRAWN,
                    event_body: encode_canonical_body(&RelationshipRequestWithdrawn {
                        version: WireVersion::new(),
                        request_id,
                        peer_account,
                        requested_event_id,
                        ext: Default::default(),
                    })?,
                    causal_parent: requested_event_id,
                    history: None,
                    resync: false,
                    acceptance: None,
                },
                created_at_ms,
                entropy,
            )?;
            if self
                .app
                .store()
                .mailbox()
                .request_intent(local_account, request_id.into_bytes())
                .map_err(crate::mailbox::requests::RequestAuthorError::from)?
                .is_some()
            {
                self.app
                    .store()
                    .mailbox()
                    .cancel_request_intent(local_account, request_id.into_bytes())
                    .map_err(crate::mailbox::requests::RequestAuthorError::from)?;
            }
        }
        let mut ended = Vec::with_capacity(standing.len());
        for (accepted_event_id, request_id) in standing {
            let (event, delivery) = self.enqueue_decision(
                device,
                local,
                local_hub_card,
                &peer_manifest,
                DecisionDraft {
                    peer_account,
                    request_id,
                    decision_kind: FriendDecisionKind::REMOVED,
                    event_kind: RelationshipEventKind::CONTACT_REMOVED,
                    event_body: encode_canonical_body(&RelationshipContactRemoved {
                        ext: Default::default(),
                        version: WireVersion::new(),
                        request_id,
                        peer_account,
                        accepted_event_id,
                    })?,
                    causal_parent: accepted_event_id,
                    history: None,
                    resync: false,
                    acceptance: None,
                },
                created_at_ms,
                entropy,
            )?;
            let authority = self
                .app
                .prepare_packet_authority(&delivery.envelope, device)?;
            ended.push(EndedFriendship {
                decision: FriendDecisionBody {
                    ext: Default::default(),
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
}
