//! Accept decisions through the existing signed relationship owner.
use super::*;

/// Attempts one acceptance makes while another local write changes the view it prepared
/// from. Each refused attempt committed nothing; the last refusal stands.
const ACCEPT_PREPARATION_ATTEMPTS: usize = 8;

impl FriendRequestAuthoring<'_> {
    /// Accepts the currently pending exact request with fresh authority and atomic reply capability.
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

    /// Accepts `requested`, a new request of a contact this account already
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
        requested: hub_core::mailbox::request::RequestPlain,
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
            hub_core::mailbox::request::RequestPlain,
            Option<hub_core::relationship::RelationshipLaneEvents>,
        )>,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<AcceptedFriendRequest, AcceptFriendRequestError> {
        let account = local_hub_card.unsigned.account_id;
        let mut attempt = 0;
        loop {
            let result = self.accept_requested_once(
                device,
                local_manifest_authority.clone(),
                local_hub_card,
                peer_account,
                request_id,
                resync.clone(),
                created_at_ms,
                entropy,
            );
            let changed = result
                .as_ref()
                .is_err_and(|error| error.acceptance_preparation_changed());
            if !changed || attempt == ACCEPT_PREPARATION_ATTEMPTS - 1 {
                return result;
            }
            attempt += 1;
            // A refused writer committed nothing. Reload consent and authority, and let the
            // writer that won this attempt finish before retrying: many accepts of one account
            // meet here while each publishes its own view. A rebuild that loses the same race
            // is no refusal: the next attempt reads the view again.
            if let Err(error) = self.app.behind_relationship_publications(account, || {
                self.app.rebuild_account_view(account)
            }) && !crate::account_view_publication::lost_view_publication(&error)
            {
                return Err(error.into());
            }
            std::thread::yield_now();
        }
    }

    /// `resync` names the request when the contact is already accepted; else the pending
    /// request `request_id` is read from the view.
    #[allow(clippy::too_many_arguments)]
    fn accept_requested_once<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local_manifest_authority: LocalManifestAuthority,
        local_hub_card: &HubCard,
        peer_account: AccountId,
        request_id: FriendRequestId,
        resync: Option<(
            hub_core::mailbox::request::RequestPlain,
            Option<hub_core::relationship::RelationshipLaneEvents>,
        )>,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<AcceptedFriendRequest, AcceptFriendRequestError> {
        let local = validate_local_manifest_authority(local_manifest_authority)?;
        validate_local_device(&local, device)?;
        let local_account = local.manifest.id_body.account_id;
        let verified_card = verify_hub_card(local_hub_card, &local)?;
        if verified_card.card().unsigned.account_id != local_account {
            return Err(AcceptFriendRequestError::LocalHubCardMismatch);
        }
        let _slot = self
            .app
            .reserve_friend_action(local_account, peer_account)?;
        #[cfg(test)]
        crate::friend_test_hooks::here(crate::friend_test_hooks::Here::BetweenReads);
        let resyncing = resync.is_some();
        let (requested_event, history) = match resync {
            Some((event, history)) => (event, history),
            None => (
                self.pending_request(local_account, peer_account, request_id)?,
                None,
            ),
        };
        let requested_event_id =
            hub_core::relationship_publication::derive_relationship_mailbox_request_id(
                &requested_event,
            )?;
        let retained = self
            .app
            .store()
            .relationships()
            .requested_node(local_account, peer_account, requested_event_id)?
            .ok_or(AcceptFriendRequestError::PendingRequestUnavailable)?;
        if retained.as_bytes() != encode_canonical_body(&requested_event)?
            || requested_event.sender != peer_account
            || requested_event.recipient != local_account
            || requested_event.request_id != *request_id.as_bytes()
        {
            return Err(AcceptFriendRequestError::PendingRequestUnavailable);
        }
        let peer_authority = self
            .app
            .store()
            .mailbox()
            .load_control_authority(local_account, peer_account)?
            .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?;
        let catalog = self.app.mailbox_catalog()?;
        let (view, receipt) = self
            .app
            .friend_view(local_account, crate::SettleWait::Wait)?;
        let acceptance = self.app.store().mailbox().prepare_request_acceptance(
            hub_store::mailbox::tickets::RequestAcceptance {
                request: &requested_event,
                latest: &peer_authority,
                receipt: &receipt,
                checkpoint: &view,
                now_ms: created_at_ms,
            },
            |store| catalog.pin(store).map(|pin| pin.service_key()),
        )?;
        let peer_manifest = crate::delivery_retry::recipient_devices::current_manifest(
            self.app,
            local_account,
            peer_account,
        )
        .map_err(|_| AcceptFriendRequestError::PeerRouteUnavailable)?;
        let (event, delivery) = self.enqueue_decision(
            device,
            &local,
            local_hub_card,
            &peer_manifest,
            DecisionDraft {
                peer_account,
                request_id,
                decision_kind: FriendDecisionKind::ACCEPTED,
                event_kind: RelationshipEventKind::CONTACT_ACCEPTED,
                event_body: encode_canonical_body(&RelationshipContactAccepted {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    request_id,
                    peer_account,
                    requested_event_id,
                })?,
                causal_parent: requested_event_id,
                history,
                acceptance: Some(&acceptance),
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
        // A re-made friendship supersedes the pair's retirement: lift it here, or this device
        // keeps the pair out of its catalog and its siblings never fetch the acceptance.
        crate::relationship_publication::reconcile_peer_retirement_after_write(
            self.app,
            local_account,
            peer_account,
        );
        self.app.notify_account_state_changed(local_account);
        // #200: the request's name is the newest display data until the friend's own card
        // arrives, so keep it on this device and ask for that card now instead of on the
        // next connect. A display-only failure never undoes the acceptance.
        if let Ok(name) = std::str::from_utf8(requested_event.name.as_slice())
            && let Err(error) =
                self.app
                    .store()
                    .remember_contact_last_known_name(local_account, peer_account, name)
        {
            tracing::warn!(%error, "friend acceptance: the request's name could not be kept");
        }
        self.app.ask_profile_card(
            local_account,
            peer_account,
            crate::profile_card_asks::AskReason::Accept,
        );
        let authority = self
            .app
            .prepare_packet_authority(&delivery.envelope, device)?;
        Ok(AcceptedFriendRequest {
            decision: FriendDecisionBody {
                ext: Default::default(),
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
    ) -> Result<hub_core::mailbox::request::RequestPlain, AcceptFriendRequestError> {
        let (view, _) = self
            .app
            .friend_view(local_account, crate::SettleWait::Wait)?;
        let contact = view
            .checkpoint()
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| {
                // Test 0.0.1 #62: an ignored request may still be accepted.
                contact.peer_account == peer_account
                    && matches!(contact.state, ContactState::PENDING | ContactState::IGNORED)
                    && contact.request_id == Some(request_id)
            })
            .ok_or(AcceptFriendRequestError::PendingRequestUnavailable)?;
        let node = contact
            .requested
            .as_ref()
            .filter(|node| node.event_account == peer_account)
            .ok_or(AcceptFriendRequestError::PendingRequestUnavailable)?;
        let request = self
            .app
            .store()
            .relationships()
            .requested_node(local_account, peer_account, node.event_id)?
            .ok_or(AcceptFriendRequestError::PendingRequestUnavailable)?
            .decode()?;
        if request.sender != peer_account
            || request.recipient != local_account
            || request.request_id != *request_id.as_bytes()
        {
            return Err(AcceptFriendRequestError::PendingRequestUnavailable);
        }
        Ok(request)
    }
}
