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
            false,
            created_at_ms,
            entropy,
        )
    }

    /// Carries replaceable live work while preserving every immutable signed R byte. A new
    /// request takes the id `work` was solved for (L-05); a pending request sent again as it
    /// is keeps its own id, and work solved for another id is left off here: the sender
    /// solves it again for the kept id (F9, `send_friend_request_on_endpoint`).
    ///
    /// `renew` is the person sending the request again (test 0.0.1 #62): a pending request of
    /// this device is then withdrawn and a new one made, so a friend who ignored the old one
    /// gets the new one as a fresh request. Without a route to the friend's devices for the
    /// withdrawal, the pending request is sent again as it is.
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
        work: Option<crate::FriendRequestWork>,
        renew: bool,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<AuthoredFriendRequest, AcceptFriendRequestError> {
        self.author_request(
            device.borrow(),
            local_manifest_authority.into(),
            RequestPeer {
                local_hub_card,
                peer_hub_card,
                display_name,
            },
            work,
            renew,
            false,
            created_at_ms,
            entropy,
        )
    }

    /// A restored device's re-sync request to a friend its backup brought back accepted
    /// (`friend_resync/backup.rs`): the friend still needs this device's current authority, so
    /// the friendship does not refuse it (a person's request to a friend is refused,
    /// `AlreadyFriends`). It renews the accepted request (rule 2.1, L11: same incarnation), so
    /// the acceptance keeps counting and the friend answers it as a re-sync.
    #[allow(
        clippy::too_many_arguments,
        reason = "existing friend action binds both account authorities"
    )]
    pub fn resync_request<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        local_hub_card: &HubCard,
        peer_hub_card: &HubCard,
        display_name: FriendDisplayName,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<AuthoredFriendRequest, AcceptFriendRequestError> {
        self.author_request(
            device,
            local_manifest_authority.into(),
            RequestPeer {
                local_hub_card,
                peer_hub_card,
                display_name,
            },
            None,
            false,
            true,
            created_at_ms,
            entropy,
        )
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "existing friend action binds both account authorities"
    )]
    fn author_request<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local_manifest_authority: LocalManifestAuthority,
        peer: RequestPeer<'_>,
        work: Option<crate::FriendRequestWork>,
        renew: bool,
        resync: bool,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<AuthoredFriendRequest, AcceptFriendRequestError> {
        let RequestPeer {
            local_hub_card,
            peer_hub_card,
            display_name,
        } = peer;
        let local = validate_local_manifest_authority(local_manifest_authority)?;
        validate_local_device(&local, device)?;
        let account = local.manifest.id_body.account_id;
        let verified = verify_hub_card(local_hub_card, &local)?;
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
        if !resync
            && view
                .checkpoint()
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .any(|contact| {
                    contact.peer_account == peer && contact.state == ContactState::ACCEPTED
                })
        {
            return Err(AcceptFriendRequestError::AlreadyFriends);
        }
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
            let current_manifest = || {
                crate::delivery_retry::recipient_devices::current_manifest(self.app, account, peer)
                    .map_err(|_| AcceptFriendRequestError::PeerRouteUnavailable)
            };
            let withdraw_with = if created_at_ms >= not_after {
                Some(current_manifest()?)
            } else if renew {
                current_manifest().ok()
            } else {
                None
            };
            if let Some(peer_manifest) = withdraw_with {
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
        } else if let Some(work) = work {
            work.request_id
        } else {
            let mut id = [0; 16];
            entropy.fill(&mut id)?;
            id
        };
        let work = work
            .filter(|work| work.request_id == request_id)
            .map(|work| work.work);
        let mut retries = 2;
        let authored = loop {
            let result = (|| -> Result<_, AcceptFriendRequestError> {
                let growth = self.prepare_growth(account, peer)?;
                #[cfg(test)]
                crate::friend_test_hooks::reached(
                    crate::friend_test_hooks::Keyed::BeforeFriendControlCommit,
                    crate::friend_test_hooks::app(self.app),
                    self.app,
                );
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
                author_request(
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
                )
                .map_err(Into::into)
            })();
            // A refused CAS wrote no request. Recheck current admission, keeping the
            // same logical identity and creation time through at most two retries.
            if retries > 0
                && result
                    .as_ref()
                    .is_err_and(|error| error.preparation_changed())
            {
                retries -= 1;
                // A publication may have opened its gate after the cached growth read.
                // Rebuild behind that gate; a cached receipt alone cannot prove it closed.
                self.app.behind_relationship_publications(account, || {
                    self.app.rebuild_account_view(account)
                })?;
                continue;
            }
            break result?;
        };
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
        // L11: the pair lives again in a new incarnation; the incarnations it ended before are
        // retired now, so they never pile up under it.
        self.app
            .friend_private_decisions()
            .retire_ended_best_effort(device, peer, created_at_ms);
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

/// The two cards and the name a request is authored with.
struct RequestPeer<'cards> {
    local_hub_card: &'cards HubCard,
    peer_hub_card: &'cards HubCard,
    display_name: FriendDisplayName,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::friend_test_support::account::Account;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn request_reprepares_growth_after_an_unrelated_relationship_changes() {
        let source = Account::new(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            11,
        );
        let peer = Account::new(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
            22,
        );
        let other = Account::new(
            "letter advice cage absurd amount doctor acoustic avoid letter advice cage above",
            33,
        );
        source.knows(&peer);
        source.knows(&other);
        let now = hub_core::time::unix_now_ms_saturating();
        let changes = Arc::new(AtomicUsize::new(0));
        let changed = Arc::clone(&changes);
        let device = Arc::clone(&source.device);
        let unrelated = other.id;
        crate::friend_test_hooks::arm(
            crate::friend_test_hooks::Keyed::BeforeFriendControlCommit,
            crate::friend_test_hooks::app(&source.app),
            Box::new(move |app| {
                app.friend_private_decisions()
                    .block(&device, unrelated, now)
                    .unwrap();
                changed.fetch_add(1, Ordering::Relaxed);
                crate::friend_test_hooks::arm(
                    crate::friend_test_hooks::Keyed::BeforeFriendControlCommit,
                    crate::friend_test_hooks::app(app),
                    Box::new(|_| {
                        crate::friend_test_hooks::arm_here(
                            crate::friend_test_hooks::Here::RequestPublicationRace,
                            Box::new(|| {}),
                        );
                    }),
                );
            }),
        );
        let authored = source
            .app
            .friend_authoring()
            .request(
                source.device.as_ref(),
                source.app.current_manifest_authority(source.id).unwrap(),
                &source.card,
                &peer.card,
                FriendDisplayName::new("Source".into()).unwrap(),
                now,
                &mut hub_crypto::OsEntropy,
            )
            .unwrap();
        assert_eq!(changes.load(Ordering::Relaxed), 1);
        let intent = source
            .app
            .store()
            .mailbox()
            .request_intent(source.id, *authored.request_id.as_bytes())
            .unwrap()
            .unwrap();
        assert!(intent.request == authored.request.request);
        assert!(
            source
                .app
                .store()
                .relationships()
                .requested_node(source.id, peer.id, authored.node)
                .unwrap()
                .unwrap()
                == intent.request
        );
        assert_eq!(source.state(peer.id), Some(ContactState::PENDING));
        assert!(
            source
                .app
                .account_block(source.id, unrelated)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn decision_reprepares_growth_after_an_unrelated_relationship_changes() {
        let source = Account::new(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            11,
        );
        let peer = Account::new(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
            22,
        );
        let other = Account::new(
            "letter advice cage absurd amount doctor acoustic avoid letter advice cage above",
            33,
        );
        source.knows(&peer);
        source.knows(&other);
        peer.knows(&source);
        let now = hub_core::time::unix_now_ms_saturating();
        let requested = source
            .app
            .friend_authoring()
            .request(
                source.device.as_ref(),
                source.app.current_manifest_authority(source.id).unwrap(),
                &source.card,
                &peer.card,
                FriendDisplayName::new("Source".into()).unwrap(),
                now,
                &mut hub_crypto::OsEntropy,
            )
            .unwrap();
        crate::friend_test_support::admit_request(
            &peer.app,
            &peer.device,
            &requested.request,
            &source.operations,
            now + 1,
        )
        .unwrap();
        let accepted = peer
            .app
            .friend_authoring()
            .accept(
                peer.device.as_ref(),
                peer.app.current_manifest_authority(peer.id).unwrap(),
                &peer.card,
                source.id,
                requested.request_id,
                now + 2,
                &mut hub_crypto::OsEntropy,
            )
            .unwrap();
        let body = hub_net::FriendControlBody::decision(accepted.decision);
        let mut sequence = hub_core::sender_authority::ArtifactAuthorityPageSequence::new(
            body.authority().unwrap(),
        )
        .unwrap();
        accepted
            .authority_plan
            .for_each_page(|page| sequence.accept_page(page).unwrap())
            .unwrap();
        sequence.accept_eof().unwrap();
        let finalized = sequence.finalize().unwrap();
        let changed = Arc::new(AtomicUsize::new(0));
        let changes = Arc::clone(&changed);
        let device = Arc::clone(&source.device);
        let unrelated = other.id;
        crate::friend_test_hooks::arm(
            crate::friend_test_hooks::Keyed::BeforeFriendControlCommit,
            crate::friend_test_hooks::app(&source.app),
            Box::new(move |app| {
                app.friend_private_decisions()
                    .block(&device, unrelated, now + 3)
                    .unwrap();
                changes.fetch_add(1, Ordering::Relaxed);
            }),
        );
        let ingress = crate::FriendRequestIngress::new_with_authority(
            Arc::clone(&source.app),
            Arc::clone(&source.device),
            source.app.current_manifest_authority(source.id).unwrap(),
        )
        .unwrap();
        let first = ingress
            .receive_recorded_receipt(
                crate::friend_ingress::ReceivedControlSource::Stored,
                body.clone(),
                &finalized,
                now + 4,
            )
            .unwrap()
            .0;
        assert_eq!(changed.load(Ordering::Relaxed), 1);
        assert_eq!(source.state(peer.id), Some(ContactState::ACCEPTED));
        assert!(
            source
                .app
                .account_block(source.id, unrelated)
                .unwrap()
                .is_some()
        );
        let duplicate = ingress
            .receive_recorded_receipt(
                crate::friend_ingress::ReceivedControlSource::Stored,
                body,
                &finalized,
                now + 5,
            )
            .unwrap()
            .0;
        assert_eq!(
            first, duplicate,
            "a retried decision keeps one durable receipt"
        );
    }
}
