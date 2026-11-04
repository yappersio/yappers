//! Explicit friend request actions author signed R outside lane sequencing.
//! The original creating device alone can resume its durable intent (I15/I34).
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use crate::mailbox::{
    requests::{RequestAuthorInput, author_request},
    tickets::RequestDraft,
};

impl FriendRequestAuthoring<'_> {
    /// Creates one signed request, or reuses this creating device's pending R.
    #[allow(
        clippy::too_many_arguments,
        reason = "existing friend action binds both account authorities"
    )]
    pub fn request<E: EntropySource, D: Borrow<DeviceKeyBundle>>(
        &self,
        device: D,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        local_hub_card: &HubCard,
        peer_hub_card: &HubCard,
        display_name: FriendDisplayName,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<AuthoredFriendRequest, AcceptFriendRequestError> {
        self.request_with_work(
            device,
            local_manifest_authority,
            local_hub_card,
            peer_hub_card,
            display_name,
            None,
            created_at_ms,
            entropy,
        )
    }

    /// Carries replaceable live work while preserving every immutable signed R byte.
    #[allow(
        clippy::too_many_arguments,
        reason = "existing friend action binds both account authorities"
    )]
    pub fn request_with_work<E: EntropySource, D: Borrow<DeviceKeyBundle>>(
        &self,
        device: D,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        local_hub_card: &HubCard,
        peer_hub_card: &HubCard,
        display_name: FriendDisplayName,
        work: Option<RequestWork>,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<AuthoredFriendRequest, AcceptFriendRequestError> {
        let device = device.borrow();
        let local = validate_local_manifest_authority(local_manifest_authority.into())?;
        validate_local_device(&local, device)?;
        let account = local.manifest.id_body.account_id;
        let verified = verify_hub_card(local_hub_card, &local.manifest)?;
        if verified.card().unsigned.account_id != account {
            return Err(AcceptFriendRequestError::LocalHubCardMismatch);
        }
        let peer = self
            .app
            .import_contact_hub_card(account, peer_hub_card)?
            .account_id();
        if peer == account {
            return Err(AcceptFriendRequestError::SelfRequest);
        }
        let lock = self
            .app
            .friend_request_lock(account, peer, device.device_id(), device.generation())
            .ok_or(AcceptFriendRequestError::RequestCoordinationUnavailable)?;
        let _guard = lock
            .lock()
            .map_err(|_| AcceptFriendRequestError::RequestCoordinationUnavailable)?;
        let (view, _) = self.app.friend_view(account, crate::SettleWait::Wait)?;
        let _slot = self.app.reserve_friend_action(account, peer)?;
        let existing = view
            .checkpoint()
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == peer && contact.state == ContactState::PENDING)
            .filter(|contact| {
                contact
                    .requested
                    .as_ref()
                    .is_some_and(|node| node.event_account == account)
            });
        let request_id = if let Some(contact) = existing {
            let node = contact
                .requested
                .as_ref()
                .ok_or(AcceptFriendRequestError::PendingRequestUnavailable)?;
            let request = self
                .app
                .store()
                .relationships()
                .requested_node(account, peer, node.event_id)?
                .ok_or(AcceptFriendRequestError::PendingRequestUnavailable)?
                .decode()?;
            let not_after = request
                .created_at
                .checked_add(hub_crypto::mailbox::REQUEST_LIFETIME_MS)
                .ok_or(AcceptFriendRequestError::PendingRequestUnavailable)?;
            if created_at_ms >= not_after {
                let peer_manifest = crate::delivery_retry::recipient_devices::current_manifest(
                    self.app, account, peer,
                )
                .map_err(|_| AcceptFriendRequestError::PeerRouteUnavailable)?;
                self.enqueue_decision(
                    device,
                    &local,
                    local_hub_card,
                    &peer_manifest,
                    DecisionDraft {
                        peer_account: peer,
                        request_id: FriendRequestId::from_bytes(request.request_id),
                        decision_kind: FriendDecisionKind::WITHDRAWN,
                        event_kind: RelationshipEventKind::REQUEST_WITHDRAWN,
                        event_body: encode_canonical_body(&RelationshipRequestWithdrawn {
                            version: WireVersion::new(),
                            request_id: FriendRequestId::from_bytes(request.request_id),
                            peer_account: peer,
                            requested_event_id: node.event_id,
                            ext: Default::default(),
                        })?,
                        causal_parent: node.event_id,
                        history: None,
                        acceptance: None,
                    },
                    created_at_ms,
                    entropy,
                )?;
                if self
                    .app
                    .store()
                    .mailbox()
                    .request_intent(account, request.request_id)
                    .map_err(crate::mailbox::requests::RequestAuthorError::from)?
                    .is_some()
                {
                    self.app
                        .store()
                        .mailbox()
                        .cancel_request_intent(account, request.request_id)
                        .map_err(crate::mailbox::requests::RequestAuthorError::from)?;
                }
                self.app.account_view_after_write(account)?;
                None
            } else {
                let certificate = hub_crypto::mailbox::verify_live_request_signature(
                    &request,
                    request.recipient,
                )?;
                if certificate.device_id != device.device_id()
                    || certificate.device_generation != device.generation()
                {
                    return Err(AcceptFriendRequestError::RequestOwnedBySibling);
                }
                self.app
                    .store()
                    .mailbox()
                    .request_intent(account, request.request_id)
                    .map_err(crate::mailbox::requests::RequestAuthorError::from)?
                    .ok_or(AcceptFriendRequestError::PendingRequestUnavailable)?;
                Some(request.request_id)
            }
        } else {
            None
        };
        let request_id = if let Some(id) = request_id {
            id
        } else {
            let mut id = [0; 16];
            entropy.fill(&mut id)?;
            id
        };
        let growth = self.prepare_growth(device, account, peer, created_at_ms)?;
        let catalog = self
            .app
            .mailbox_catalog()
            .map_err(crate::mailbox::requests::RequestAuthorError::from)?;
        let direct = !self
            .app
            .store()
            .mailbox()
            .discovery_publication_confirmed(account)?
            || self
                .app
                .store()
                .mailbox()
                .request_discovery(account, peer)?
                .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?
                .decode()?
                .ext
                .direct_card
                .is_some();
        let authored = author_request(
            self.app.store(),
            device,
            RequestAuthorInput {
                direct_card: direct.then_some(local_hub_card),
                account,
                draft: RequestDraft {
                    request_id,
                    recipient: peer,
                    name: display_name.as_str(),
                    greeting: "",
                    created_at: created_at_ms,
                },
                work,
                growth: Some(growth),
                now_ms: created_at_ms,
            },
            |store| catalog.pin(store).map(|pin| pin.service_key()),
            entropy,
        )?;
        let checkpoint = self
            .app
            .account_view_after_write(account)?
            .checkpoint()
            .clone();
        if !checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| {
                contact.peer_account == peer
                    && (contact.state == ContactState::ACCEPTED
                        || (contact.state == ContactState::PENDING
                            && contact.request_id == Some(FriendRequestId::from_bytes(request_id))))
            })
        {
            return Err(AcceptFriendRequestError::AuthoredRequestViewMissing {
                node: authored.node,
            });
        }
        self.app.notify_account_state_changed(account);
        self.app.signal_delivery_retry_for_new_work(account, peer);
        let _ = self
            .app
            .publish_state_invalidation(account, [crate::StateInvalidationScope::Activity]);
        self.app.poke_restore_backup_search();
        Ok(AuthoredFriendRequest {
            request: authored.body,
            request_id: FriendRequestId::from_bytes(request_id),
            node: authored.node,
            intent: authored.intent,
            checkpoint,
        })
    }
}
