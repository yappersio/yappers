//! Shared friend-packet authoring uses the existing outbox/authority checks.
//! Compact mailbox work and optional own history join the same durable write.

use std::sync::Arc;

use hub_core::{
    codec::decode_canonical_body,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_CONTENT_TYPE,
        DIRECT_MESSAGE_DELETE_CONTENT_TYPE, DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
        DIRECT_MESSAGE_PIN_CONTENT_TYPE, DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        DIRECT_MESSAGE_POLL_END_CONTENT_TYPE, DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
        DIRECT_MESSAGE_REACTION_CONTENT_TYPE, DirectMessagePin, DirectMessagePollVote,
        DirectMessageReaction,
    },
    friend::{FRIEND_DECISION_CONTENT_TYPE, FriendDecisionPayload},
    ids::{AccountId, DeliveryId},
    wire::{ContactState, ContentType, PacketKind, PayloadClass},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, PacketMetadata, SealedOutboxPayload,
    encrypt_packet_for_devices, open_outbox_payload, seal_outbox_payload,
};
use hub_store::{OutboxDelivery, SenderSelector};

use crate::{
    CurrentManifestAuthority, HubApp, LocalManifestAuthority,
    friend_ingress::validate_local_manifest_authority,
};

/// Preserves existing outbox refusal/retry classification through the mailbox adapter.
fn mailbox_authoring_error(error: hub_store::mailbox::MailboxError) -> hub_store::OutboxStoreError {
    match error {
        hub_store::mailbox::MailboxError::Outbox(error) => *error,
        error => hub_store::OutboxStoreError::Mailbox(Box::new(error)),
    }
}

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
        self.enqueue_completing_send(
            device,
            local_manifest_authority,
            peer_account,
            content_type,
            payload_class,
            payload,
            created_at_ms,
            None,
            entropy,
        )
    }

    /// Polls: a poll's fallback message, whose enqueue keeps the definition
    /// it owes, sealed, in the same write until a definition of it is held.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_owing_poll<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        peer_account: AccountId,
        content_type: ContentType,
        payload: &[u8],
        created_at_ms: u64,
        owed_poll: &hub_core::direct_message::DirectMessagePoll,
        entropy: &mut E,
    ) -> Result<OutboxDelivery, FriendPacketAuthoringError> {
        self.enqueue_completing_send_attempt(
            device,
            local_manifest_authority,
            peer_account,
            content_type,
            PayloadClass::INLINE,
            payload,
            created_at_ms,
            None,
            None,
            None,
            Some(owed_poll),
            entropy,
            true,
        )
    }

    /// #182: an inline friend packet that expires at `expires_at_ms`, for a test fixture.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn enqueue_expiring<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        peer_account: AccountId,
        content_type: ContentType,
        payload: &[u8],
        created_at_ms: u64,
        expires_at_ms: u64,
        entropy: &mut E,
    ) -> Result<OutboxDelivery, FriendPacketAuthoringError> {
        self.enqueue_completing_send_attempt(
            device,
            local_manifest_authority,
            peer_account,
            content_type,
            PayloadClass::INLINE,
            payload,
            created_at_ms,
            None,
            Some(expires_at_ms),
            None,
            None,
            entropy,
            true,
        )
    }

    /// #182: an expiring grant packet that commits with the approved share row and its
    /// decision log entry in one write.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn enqueue_expiring_with_approval<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        peer_account: AccountId,
        content_type: ContentType,
        payload: &[u8],
        created_at_ms: u64,
        expires_at_ms: u64,
        approval: hub_store::DmHistoryShareApproval<'_>,
        entropy: &mut E,
    ) -> Result<OutboxDelivery, FriendPacketAuthoringError> {
        self.enqueue_completing_send_attempt(
            device,
            local_manifest_authority,
            peer_account,
            content_type,
            PayloadClass::INLINE,
            payload,
            created_at_ms,
            None,
            Some(expires_at_ms),
            Some(hub_store::DmHistoryShareCommit::Approval(approval)),
            None,
            entropy,
            true,
        )
    }

    /// #182: an expiring request packet that commits with the ask's outgoing row in one write.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn enqueue_expiring_with_request<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        peer_account: AccountId,
        content_type: ContentType,
        payload: &[u8],
        created_at_ms: u64,
        expires_at_ms: u64,
        request: &hub_store::OutgoingShare,
        entropy: &mut E,
    ) -> Result<OutboxDelivery, FriendPacketAuthoringError> {
        self.enqueue_completing_send_attempt(
            device,
            local_manifest_authority,
            peer_account,
            content_type,
            PayloadClass::INLINE,
            payload,
            created_at_ms,
            None,
            Some(expires_at_ms),
            Some(hub_store::DmHistoryShareCommit::Request(request)),
            None,
            entropy,
            true,
        )
    }

    /// [`Self::enqueue_with_payload_class`] for a DM that completes the send
    /// request `completes` names, when given (FE-02): its enqueue drops the
    /// request's unsent row and keeps the delivery as its receipt in the same
    /// write. Only a DM the message archive keeps completes a request.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn enqueue_completing_send<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        peer_account: AccountId,
        content_type: ContentType,
        payload_class: PayloadClass,
        payload: &[u8],
        created_at_ms: u64,
        completes: Option<hub_store::PendingSendRequest>,
        entropy: &mut E,
    ) -> Result<OutboxDelivery, FriendPacketAuthoringError> {
        self.enqueue_completing_send_attempt(
            device,
            local_manifest_authority,
            peer_account,
            content_type,
            payload_class,
            payload,
            created_at_ms,
            completes,
            None,
            None,
            None,
            entropy,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_completing_send_attempt<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        peer_account: AccountId,
        content_type: ContentType,
        payload_class: PayloadClass,
        payload: &[u8],
        created_at_ms: u64,
        completes: Option<hub_store::PendingSendRequest>,
        expires_at_ms: Option<u64>,
        share: Option<hub_store::DmHistoryShareCommit<'_>>,
        owed_poll: Option<&hub_core::direct_message::DirectMessagePoll>,
        entropy: &mut E,
        retry_view_invalidation: bool,
    ) -> Result<OutboxDelivery, FriendPacketAuthoringError> {
        let _dm_content_operation =
            if content_type.as_str() == DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE {
                Some(
                    self.app
                        .begin_content_operation()
                        .map_err(|_| FriendPacketAuthoringError::ContentOperationUnavailable)?,
                )
            } else {
                None
            };
        crate::supported_friend_content::SupportedFriendPacketContent::validate_outgoing(
            content_type.as_str(),
            1,
            payload_class,
        )?;
        let local = validate_local_manifest_authority(local_manifest_authority.into())?;
        let local_account = local.manifest.id_body.account_id;
        validate_local_device(self.app, &local.manifest, device)?;
        require_accepted_contact(self.app, local_account, peer_account)?;
        // Encryption follows validated complete peer-root evidence, not an older route card.
        let peer_manifest = crate::delivery_retry::recipient_devices::current_manifest(
            self.app,
            local_account,
            peer_account,
        )?;
        let recipients = crate::delivery_retry::recipient_devices::served_devices(
            self.app,
            local_account,
            peer_account,
            &peer_manifest,
        );
        let sender = SenderSelector {
            account_id: local_account,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        // A DM is archived, with text or with files (test round 1, T29h). P-MULTI-DEVICE-DM, D4: an edit or delete
        // changes the own DM it names in the same commit, or is refused.
        let archive_text = payload_class == PayloadClass::INLINE
            && matches!(
                content_type.as_str(),
                DIRECT_MESSAGE_CONTENT_TYPE
                    | DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE
                    | DIRECT_MESSAGE_EDIT_CONTENT_TYPE
                    | DIRECT_MESSAGE_DELETE_CONTENT_TYPE
                    | DIRECT_MESSAGE_REACTION_CONTENT_TYPE
                    | DIRECT_MESSAGE_PIN_CONTENT_TYPE
                    | DIRECT_MESSAGE_POLL_CONTENT_TYPE
                    | DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE
                    | DIRECT_MESSAGE_POLL_END_CONTENT_TYPE
            );
        let changes_dm = matches!(
            content_type.as_str(),
            DIRECT_MESSAGE_EDIT_CONTENT_TYPE
                | DIRECT_MESSAGE_DELETE_CONTENT_TYPE
                | DIRECT_MESSAGE_REACTION_CONTENT_TYPE
                | DIRECT_MESSAGE_PIN_CONTENT_TYPE
                | DIRECT_MESSAGE_POLL_CONTENT_TYPE
                | DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE
                | DIRECT_MESSAGE_POLL_END_CONTENT_TYPE
        );
        let deletes_dm = content_type.as_str() == DIRECT_MESSAGE_DELETE_CONTENT_TYPE;
        // #37: a new DM sorts after the newest one this conversation shows here.
        let created_at_ms = if archive_text && !changes_dm {
            crate::message_clock::dm_stamp(self.app, local_account, peer_account, created_at_ms)
        } else if archive_text && content_type.as_str() == DIRECT_MESSAGE_EDIT_CONTENT_TYPE {
            crate::message_clock::dm_edit_stamp(self.app, local_account, payload, created_at_ms)
        } else if archive_text && content_type.as_str() == DIRECT_MESSAGE_PIN_CONTENT_TYPE {
            let pin = decode_canonical_body::<DirectMessagePin>(payload)?;
            let seen = self
                .app
                .store()
                .message_archive()
                .pin(local_account, peer_account, pin.target)
                .map_err(hub_store::OutboxStoreError::from)?
                .map_or(0, |held| held.changed_at_ms);
            let now = self.app.message_clock.now_ms(created_at_ms);
            now.max(seen.saturating_add(1))
        } else if archive_text && content_type.as_str() == DIRECT_MESSAGE_REACTION_CONTENT_TYPE {
            let reaction = decode_canonical_body::<DirectMessageReaction>(payload)?;
            let mut greatest = None;
            for winner in self
                .app
                .store()
                .message_archive()
                .reactions(local_account, peer_account, reaction.target)
                .map_err(hub_store::OutboxStoreError::from)?
            {
                if winner.reactor() == local_account
                    && winner
                        .open(device)
                        .map_err(hub_store::OutboxStoreError::from)?
                        .emoji
                        == reaction.emoji
                {
                    greatest = Some(greatest.unwrap_or(0).max(winner.reacted_at_ms()));
                }
            }
            let now = self.app.message_clock.now_ms(created_at_ms);
            greatest.map_or(now, |seen| now.max(seen.saturating_add(1)))
        } else if archive_text && content_type.as_str() == DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE {
            let vote = decode_canonical_body::<DirectMessagePollVote>(payload)?;
            let seen = self
                .app
                .store()
                .message_archive()
                .poll_vote(local_account, peer_account, vote.target, local_account)
                .map_err(hub_store::OutboxStoreError::from)?
                .map_or(0, |held| held.voted_at_ms());
            let now = self.app.message_clock.now_ms(created_at_ms);
            now.max(seen.saturating_add(1))
        } else {
            created_at_ms
        };
        // P-SIBLING-MAILBOX-CARRIER: an archived change also owes the siblings a mailbox copy.
        let carry_to_siblings = crate::dm_history::has_other_active_device(
            &local.manifest,
            device.device_id(),
            device.generation(),
        );
        let build = |allocation: hub_store::OutboxAllocation, entropy: &mut E| {
            let envelope = encrypt_packet_for_devices(
                device,
                &local.manifest,
                &peer_manifest,
                &recipients,
                PacketMetadata {
                    delivery_id: allocation.delivery_id,
                    delivery_revision: allocation.delivery_revision,
                    packet_seq: allocation.packet_seq,
                    created_at_ms,
                    expires_at_ms,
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
        #[cfg(test)]
        crate::friend_test_hooks::reached(
            crate::friend_test_hooks::Keyed::BeforeGenericEnqueue,
            crate::friend_test_hooks::app(self.app),
            self.app,
        );
        if !archive_text && (completes.is_some() || owed_poll.is_some()) {
            return Err(FriendPacketAuthoringError::UnsupportedFriendPacketContent);
        }
        let mut intent_seed = [0; 32];
        entropy.fill(&mut intent_seed).map_err(|error| {
            FriendPacketAuthoringError::Outbox(mailbox_authoring_error(error.into()))
        })?;
        let receipts_allowed =
            crate::mailbox::receipts::receipt_emission_enabled(self.app.store(), local_account)
                .map_err(|error| {
                    FriendPacketAuthoringError::Outbox(mailbox_authoring_error(error))
                })?;
        let mailbox = hub_store::mailbox::send_intent::PacketSendOptions {
            intent_seed,
            receipts_allowed,
        };
        let queued = if archive_text {
            crate::mailbox::own_carrier::author_and_enqueue(
                self.app,
                hub_store::mailbox::send_intent::AuthoredPacket {
                    sender,
                    peer: peer_account,
                    expected_frontier: local.manifest.id_body.governance_heads.as_slice(),
                    local_device: device,
                    plaintext: payload,
                    admitted_at_ms: created_at_ms,
                    completes,
                    carry_to_siblings,
                    owed_poll,
                    mailbox,
                },
                entropy,
                build,
            )
            .map_err(mailbox_authoring_error)
        } else if content_type.as_str() == hub_core::profile_card::PROFILE_CARD_CONTENT_TYPE {
            let card = decode_canonical_body::<hub_core::profile_card::ProfileCard>(payload)?;
            self.app
                .store()
                .mailbox()
                .author_and_enqueue_profile_card(
                    sender,
                    peer_account,
                    local.manifest.id_body.governance_heads.as_slice(),
                    mailbox,
                    hub_store::ProfileCardPublication {
                        profile_revision: card.unsigned.profile_revision,
                        manifest_id: card.unsigned.manifest_id,
                    },
                    entropy,
                    build,
                )
                .map_err(mailbox_authoring_error)
        } else if let Some(share) = share {
            match share {
                hub_store::DmHistoryShareCommit::Approval(approval) => self
                    .app
                    .store()
                    .mailbox()
                    .author_and_enqueue_dm_history_share_grant(
                        sender,
                        peer_account,
                        local.manifest.id_body.governance_heads.as_slice(),
                        mailbox,
                        approval,
                        entropy,
                        build,
                    )
                    .map_err(mailbox_authoring_error),
                hub_store::DmHistoryShareCommit::Request(request) => self
                    .app
                    .store()
                    .mailbox()
                    .author_and_enqueue_dm_history_share_request(
                        sender,
                        peer_account,
                        local.manifest.id_body.governance_heads.as_slice(),
                        mailbox,
                        request,
                        entropy,
                        build,
                    )
                    .map_err(mailbox_authoring_error),
            }
        } else {
            self.app
                .store()
                .mailbox()
                .author_and_enqueue_packet(
                    sender,
                    peer_account,
                    local.manifest.id_body.governance_heads.as_slice(),
                    mailbox,
                    entropy,
                    build,
                )
                .map_err(mailbox_authoring_error)
        };
        let delivery = match queued {
            Ok(delivery) => delivery,
            Err(hub_store::OutboxStoreError::AccountViewUnavailable)
                if retry_view_invalidation
                    && !crate::account_view_publication::stored_account_view_only() =>
            {
                // SW-21: only an absent current view permits one retry. The
                // rejected transaction committed no outbox/archive/activity
                // or pending-intent receipt. Re-enter all preflight checks
                // with current local and peer authority, then authorize in
                // the final write again. A current block/unfriend refusal
                // is never retried. MEDIUM-1: a send holding a lock tries
                // again with it released instead (`with_stored_account_view`).
                drop(_dm_content_operation);
                let authority = self.app.current_manifest_authority(local_account)?;
                return self.enqueue_completing_send_attempt(
                    device,
                    authority,
                    peer_account,
                    content_type,
                    payload_class,
                    payload,
                    created_at_ms,
                    completes,
                    expires_at_ms,
                    share,
                    None,
                    entropy,
                    false,
                );
            }
            Err(error) => return Err(error.into()),
        };
        if crate::message_history::is_direct_message_packet(&delivery.envelope) {
            tracing::info!(
                delivery = %crate::latency_trace::Short(delivery.envelope.delivery_id.as_bytes()),
                local = %crate::latency_trace::Short(local_account.as_bytes()),
                peer = %crate::latency_trace::Short(peer_account.as_bytes()),
                revision = delivery.envelope.delivery_revision,
                "dm send: queued"
            );
        }
        crate::dm_attachment_audience::note_authored_dm(self.app, device, &delivery);
        if deletes_dm {
            // A deleted DM's files lose their pins unless another DM names them.
            self.app.request_dm_pin_cleanup();
        }
        // The enqueue wrote the packet's activity row (P-ACCOUNT-LOG AL2), and an edit or delete
        // changed the conversation.
        let conversation = changes_dm.then_some(crate::StateInvalidationScope::Conversation {
            peer_account_id: peer_account,
        });
        let _ = self.app.publish_state_invalidation(
            delivery.envelope.from_account,
            conversation
                .into_iter()
                .chain([crate::StateInvalidationScope::Activity]),
        );
        Ok(delivery)
    }

    /// #142: pins or unpins one archived DM of `peer`. Refuses a target this
    /// device does not hold in that conversation; one already in the asked
    /// state sends nothing. The author stamps the action after the row it
    /// replaces.
    #[allow(clippy::too_many_arguments)]
    pub fn pin_direct_message<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        authority: CurrentManifestAuthority,
        peer: AccountId,
        target: DeliveryId,
        pinned: bool,
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<bool, FriendPacketAuthoringError> {
        let local = authority.manifest().id_body.account_id;
        let archive = self.app.store().message_archive();
        if archive
            .message(local, target)?
            .is_none_or(|message| message.peer_account_id() != peer)
        {
            return Err(FriendPacketAuthoringError::PinTargetUnavailable);
        }
        if archive
            .pin(local, peer, target)?
            .is_some_and(|held| held.pinned == pinned)
        {
            return Ok(false);
        }
        let body = DirectMessagePin {
            version: hub_core::wire::WireVersion::new(),
            target,
            pinned,
            ext: Default::default(),
        };
        let payload = hub_core::codec::encode_canonical_body(&body)?;
        self.enqueue_from_ref(
            device,
            authority,
            peer,
            hub_core::wire::ContentType::new(DIRECT_MESSAGE_PIN_CONTENT_TYPE.to_owned())?,
            &payload,
            created_at_ms,
            entropy,
        )?;
        Ok(true)
    }

    /// [`Self::enqueue`] for a caller that holds the device by reference
    /// rather than an owned `Arc`.
    #[allow(clippy::too_many_arguments)]
    fn enqueue_from_ref<E: EntropySource>(
        &self,
        device: &DeviceKeyBundle,
        authority: impl Into<LocalManifestAuthority>,
        peer: AccountId,
        content_type: ContentType,
        payload: &[u8],
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<OutboxDelivery, FriendPacketAuthoringError> {
        self.enqueue_completing_send_attempt(
            device,
            authority,
            peer,
            content_type,
            PayloadClass::INLINE,
            payload,
            created_at_ms,
            None,
            None,
            None,
            None,
            entropy,
            true,
        )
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
        self.reseal_pending_packet(
            device,
            local_manifest_authority.into(),
            delivery_id,
            PendingReseal::StaleManifest,
            entropy,
        )
        .await
    }

    /// Authors a deliberately new carrier for a still-pending generic packet whose
    /// mailbox copy expired without a receipt (MBX-3). The new packet revision has a
    /// fresh transport identity, while the semantic message and payload source stay
    /// the same; its fresh mailbox Inner fixes a new `not_after`. Returns nothing
    /// unless the current revision's copy deadline has passed and its message has
    /// not expired.
    pub async fn renew_expired_carrier<E: EntropySource>(
        &self,
        device: Arc<DeviceKeyBundle>,
        local_manifest_authority: impl Into<LocalManifestAuthority>,
        delivery_id: DeliveryId,
        now_ms: u64,
        entropy: &mut E,
    ) -> Result<Option<OutboxDelivery>, FriendPacketAuthoringError> {
        self.reseal_pending_packet(
            device,
            local_manifest_authority.into(),
            delivery_id,
            PendingReseal::ExpiredCarrier { now_ms },
            entropy,
        )
        .await
    }

    async fn reseal_pending_packet<E: EntropySource>(
        &self,
        device: Arc<DeviceKeyBundle>,
        local_manifest_authority: LocalManifestAuthority,
        delivery_id: DeliveryId,
        reseal: PendingReseal,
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
            PacketKind::FRIEND_DECISION => true,
            _ => return Err(FriendPacketAuthoringError::UnsupportedDeliveryKind),
        };
        if control {
            validate_friend_control_metadata(envelope)?;
        } else {
            crate::supported_friend_content::SupportedFriendPacketContent::validate_outgoing(
                envelope.content_type.as_str(),
                envelope.schema_version,
                envelope.payload_class,
            )?;
        }
        let local = validate_local_manifest_authority(local_manifest_authority)?;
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
        // Pending/removed relationship controls retain their existing known-card boundary.
        let peer_manifest = if control {
            self.app
                .store()
                .hub_cards()
                .current(envelope.to_account)?
                .ok_or(FriendPacketAuthoringError::PeerRouteUnavailable)?
                .manifest()
                .clone()
        } else {
            crate::delivery_retry::recipient_devices::current_manifest(
                self.app,
                local_account,
                envelope.to_account,
            )?
        };
        if reseal == PendingReseal::StaleManifest
            && envelope.recipient_manifest_id == peer_manifest.manifest_id
            && envelope.sender_manifest_id == local.manifest.manifest_id
        {
            return Ok(None);
        }
        if let PendingReseal::ExpiredCarrier { now_ms } = reseal
            && (control || !self.expired_carrier_copy(envelope, now_ms)?)
        {
            return Ok(None);
        }
        let recipients = crate::delivery_retry::recipient_devices::served_devices(
            self.app,
            local_account,
            envelope.to_account,
            &peer_manifest,
        );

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
        }
        let build = |allocation: hub_store::OutboxAllocation, entropy: &mut E| {
            encrypt_packet_for_devices(
                &device,
                &local.manifest,
                &peer_manifest,
                &recipients,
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
        };
        let outbox = self.app.store().outbox();
        let refreshed = match reseal {
            PendingReseal::StaleManifest => outbox.refresh_revision_at_governance_frontier(
                delivery_id,
                local.manifest.id_body.governance_heads.as_slice(),
                entropy,
                build,
            )?,
            PendingReseal::ExpiredCarrier { now_ms } => outbox
                .renew_revision_at_governance_frontier(
                    delivery_id,
                    local.manifest.id_body.governance_heads.as_slice(),
                    now_ms,
                    entropy,
                    build,
                )?,
        };
        let _ = self.app.publish_state_invalidation(
            refreshed.envelope.from_account,
            [crate::StateInvalidationScope::Activity],
        );
        Ok(Some(refreshed))
    }

    /// Whether the current packet revision has a frozen mailbox copy past its deadline
    /// with no remaining message lifetime to carry it.
    fn expired_carrier_copy(
        &self,
        envelope: &hub_core::packet::PacketEnvelope,
        now_ms: u64,
    ) -> Result<bool, FriendPacketAuthoringError> {
        let key = hub_store::mailbox::send_intent::SendKey {
            account: envelope.from_account,
            logical_id: envelope.delivery_id,
            revision: envelope.delivery_revision,
            kind: hub_core::mailbox::copy::InnerKind::PACKET,
        };
        let Some(intent) =
            self.app.store().mailbox().load_send(key).map_err(|error| {
                FriendPacketAuthoringError::Outbox(mailbox_authoring_error(error))
            })?
        else {
            return Ok(false);
        };
        let deadline = hub_store::mailbox::send_intent::send_deadline(&intent.row);
        Ok(intent.row.inner_hash.is_some()
            && now_ms >= deadline
            && intent
                .row
                .intrinsic_expiry_ms
                .is_none_or(|expiry| now_ms < expiry)
            && envelope.expires_at_ms.is_none_or(|expiry| now_ms < expiry))
    }
}

/// Why an already-pending generic packet or friend control is sealed again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingReseal {
    /// The recipient or this account's current manifest is newer than the packet's.
    StaleManifest,
    /// The mailbox copy reached its deadline while the outbox delivery is still pending.
    ExpiredCarrier { now_ms: u64 },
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
    crate::friend_ingress::check_local_device(manifest, device).map_err(|check| match check {
        crate::friend_ingress::LocalDeviceCheck::Inactive => {
            FriendPacketAuthoringError::LocalDeviceInactive
        }
        crate::friend_ingress::LocalDeviceCheck::KeyMismatch => {
            FriendPacketAuthoringError::LocalDeviceKeyMismatch
        }
    })
}

/// SW-19: how long a send waits to join another reader's account-view
/// rebuild before it fails as unavailable (retryable). Its own synchronous
/// rebuild has no end-to-end deadline. The desktop's DM send bounds its whole
/// try by it (MEDIUM-1).
pub const ACCOUNT_VIEW_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

pub(crate) fn require_accepted_contact(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), FriendPacketAuthoringError> {
    // SW-19: evidence (a peer's governance after a thaw or a network
    // restart) drops the stored view until it is rebuilt; a send joins or
    // runs that rebuild, for a while, instead of failing at once or reading
    // the stale view. MEDIUM-1: work holding a lock others wait on reads the
    // stored view only (`with_stored_account_view`). MEDIUM-4: with no
    // current view, a contact the last published view accepted stands while
    // neither the account's own evidence nor the pair's has changed since --
    // a burst of other peers' evidence writes leaves no view to publish, and
    // no rebuild can end it; anything else needs the current view, as before.
    let views = app.store().account_views();
    match views
        .accepted_contact_status(local_account, peer_account)
        .map_err(hub_store::AccountViewCheckpointStoreError::Store)?
    {
        Some(true) => return Ok(()),
        Some(false) => return Err(FriendPacketAuthoringError::ContactNotAccepted),
        None => {}
    }
    let checkpoint = match views.load_current_checkpoint(local_account)? {
        Some(checkpoint) => Some(checkpoint),
        None if views
            .accepted_contact_since_published(local_account, peer_account)
            .map_err(hub_store::AccountViewCheckpointStoreError::Store)? =>
        {
            return Ok(());
        }
        None if crate::account_view_publication::stored_account_view_only() => None,
        None => app.current_account_view_within(local_account, ACCOUNT_VIEW_WAIT)?,
    }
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

/// The one metadata shape an ordinary friend decision is authored with
/// ([`crate::FriendRequestAuthoring`]): its kind's content type, schema 1,
/// inline.
fn validate_friend_control_metadata(
    envelope: &hub_core::packet::PacketEnvelope,
) -> Result<(), FriendPacketAuthoringError> {
    if envelope.kind != PacketKind::FRIEND_DECISION
        || envelope.content_type.as_str() != FRIEND_DECISION_CONTENT_TYPE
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
    let valid = envelope.kind == PacketKind::FRIEND_DECISION
        && decode_canonical_body::<FriendDecisionPayload>(plaintext).is_ok_and(|payload| {
            payload
                .validate_for_accounts(envelope.from_account, envelope.to_account)
                .is_ok()
        });
    if valid {
        Ok(())
    } else {
        Err(FriendPacketAuthoringError::InvalidControlPayload)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPacketAuthoringError {
    #[error(transparent)]
    PeerDestination(Box<hub_store::PeerDestinationStoreError>),
    #[error("friend packet content is unsupported")]
    UnsupportedFriendPacketContent,
    #[error("managed DM content operations are unavailable")]
    ContentOperationUnavailable,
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
    /// #142: a pin names a DM this device does not hold in the conversation.
    #[error("the DM to pin is gone")]
    PinTargetUnavailable,
    #[error("delivery coordination is unavailable")]
    CoordinationUnavailable,
    #[error("pending delivery is unavailable")]
    DeliveryUnavailable,
    #[error("only friend packets, requests and decisions support recipient-manifest refresh")]
    UnsupportedDeliveryKind,
    #[error("pending friend control packet does not carry its own authored payload")]
    InvalidControlPayload,
    #[error("pending delivery does not belong to the supplied local device")]
    DeliverySenderMismatch,
    #[error("durable local payload source is unavailable")]
    PayloadSourceUnavailable,
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    ContentType(#[from] hub_core::wire::ContentTypeError),
    #[error(transparent)]
    Archive(#[from] hub_store::MessageArchiveStoreError),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    ContentSource(#[from] hub_crypto::SealedContentSourceError),
}

impl From<crate::supported_friend_content::UnsupportedFriendPacketContent>
    for FriendPacketAuthoringError
{
    fn from(_: crate::supported_friend_content::UnsupportedFriendPacketContent) -> Self {
        Self::UnsupportedFriendPacketContent
    }
}

impl From<hub_store::PeerDestinationStoreError> for FriendPacketAuthoringError {
    fn from(error: hub_store::PeerDestinationStoreError) -> Self {
        Self::PeerDestination(Box::new(error))
    }
}
