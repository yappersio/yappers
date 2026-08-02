use hub_core::{
    friend::ReceiptBody, ids::DeliveryId, manifest::DeviceManifest, packet::PacketEnvelope,
    receipt::Receipt,
};
use hub_crypto::{CryptoError, EntropySource, verify_receipt_for_manifest};
use hub_store::{
    OutboxAllocation, OutboxDelivery, OutboxMailboxCopyState, OutboxReceiptApplyKind,
    OutboxReceiptApplyOutcome, OutboxStatus, OutboxStoreError, SenderSelector, Store,
};

pub struct DeliveryUseCases<'store> {
    app: &'store crate::HubApp,
    store: &'store Store,
}

impl<'store> DeliveryUseCases<'store> {
    pub(crate) fn new(app: &'store crate::HubApp) -> Self {
        Self {
            app,
            store: app.store(),
        }
    }

    pub fn enqueue<E, F>(
        &self,
        sender: SenderSelector,
        to_account: hub_core::ids::AccountId,
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(OutboxAllocation, &mut E) -> Result<PacketEnvelope, CryptoError>,
    {
        self.store
            .outbox()
            .enqueue_new(sender, to_account, entropy, build)
    }

    pub fn refresh<E, F>(
        &self,
        delivery_id: DeliveryId,
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(OutboxAllocation, &mut E) -> Result<PacketEnvelope, CryptoError>,
    {
        self.store
            .outbox()
            .refresh_revision(delivery_id, entropy, build)
    }

    pub fn refresh_at_governance_frontier<E, F>(
        &self,
        delivery_id: DeliveryId,
        expected_frontier: &[hub_core::ids::GovernanceOpId],
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(OutboxAllocation, &mut E) -> Result<PacketEnvelope, CryptoError>,
    {
        self.store.outbox().refresh_revision_at_governance_frontier(
            delivery_id,
            expected_frontier,
            entropy,
            build,
        )
    }

    pub fn refresh_with_payload_source_at_governance_frontier<E, F>(
        &self,
        delivery_id: DeliveryId,
        expected_frontier: &[hub_core::ids::GovernanceOpId],
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.store
            .outbox()
            .refresh_revision_with_payload_source_at_governance_frontier(
                delivery_id,
                expected_frontier,
                entropy,
                build,
            )
    }

    pub fn refresh_content_offer_at_governance_frontier<E, F>(
        &self,
        delivery_id: DeliveryId,
        expected_frontier: &[hub_core::ids::GovernanceOpId],
        now_ms: u64,
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(
            OutboxAllocation,
            &mut E,
        ) -> Result<
            (PacketEnvelope, Vec<u8>, hub_core::content::ContentOffer),
            OutboxStoreError,
        >,
    {
        self.store
            .outbox()
            .refresh_content_offer_revision_at_governance_frontier(
                delivery_id,
                expected_frontier,
                now_ms,
                entropy,
                build,
            )
    }

    pub fn enqueue_with_payload_source<E, F>(
        &self,
        sender: SenderSelector,
        to_account: hub_core::ids::AccountId,
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.store
            .outbox()
            .enqueue_new_with_payload_source(sender, to_account, entropy, build)
    }

    pub fn enqueue_with_payload_source_at_governance_frontier<E, F>(
        &self,
        sender: SenderSelector,
        to_account: hub_core::ids::AccountId,
        expected_frontier: &[hub_core::ids::GovernanceOpId],
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.store
            .outbox()
            .enqueue_new_with_payload_source_at_governance_frontier(
                sender,
                to_account,
                expected_frontier,
                entropy,
                build,
            )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_new_text_message_with_payload_source_at_governance_frontier<E, F>(
        &self,
        sender: SenderSelector,
        to_account: hub_core::ids::AccountId,
        expected_frontier: &[hub_core::ids::GovernanceOpId],
        local_device: &hub_crypto::DeviceKeyBundle,
        plaintext: &[u8],
        admitted_at_ms: u64,
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.store
            .outbox()
            .enqueue_new_text_message_with_payload_source_at_governance_frontier(
                sender,
                to_account,
                expected_frontier,
                local_device,
                plaintext,
                admitted_at_ms,
                entropy,
                build,
            )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_content_provider_claim<E, F>(
        &self,
        sender: SenderSelector,
        to_account: hub_core::ids::AccountId,
        expected_frontier: &[hub_core::ids::GovernanceOpId],
        local_account_id: hub_core::ids::AccountId,
        expected_provider_revision: Option<u64>,
        provider_governance: &hub_viewbase::CompleteGovernance,
        provider_authority_guard: &hub_store::RoomAccountAuthorityGuard,
        claim: hub_core::content_provider::ContentProviderClaim,
        now_ms: u64,
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.store.outbox().enqueue_new_with_content_provider_claim(
            sender,
            to_account,
            expected_frontier,
            local_account_id,
            expected_provider_revision,
            provider_governance,
            provider_authority_guard,
            claim,
            now_ms,
            entropy,
            build,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_content_finalization<E, F>(
        &self,
        sender: SenderSelector,
        to_account: hub_core::ids::AccountId,
        expected_frontier: &[hub_core::ids::GovernanceOpId],
        expected_transfer_revision: u64,
        lease_token: hub_store::ContentTransferLeaseToken,
        published: &hub_store::PublishedContent,
        now_ms: u64,
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(OutboxAllocation, &mut E) -> Result<(PacketEnvelope, Vec<u8>), OutboxStoreError>,
    {
        self.store.outbox().enqueue_new_with_content_finalization(
            sender,
            to_account,
            expected_frontier,
            expected_transfer_revision,
            lease_token,
            published,
            now_ms,
            entropy,
            build,
        )
    }

    pub fn record_retry(
        &self,
        delivery_id: DeliveryId,
        attempted_at_ms: u64,
        next_retry_at_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        self.store
            .outbox()
            .record_attempt(delivery_id, attempted_at_ms, next_retry_at_ms)
    }

    pub fn record_mailbox_acknowledgement(
        &self,
        delivery_id: DeliveryId,
        copy: OutboxMailboxCopyState,
    ) -> Result<OutboxMailboxCopyState, OutboxStoreError> {
        self.store
            .outbox()
            .record_mailbox_acknowledgement(delivery_id, copy)
    }

    pub(crate) fn cancel(
        &self,
        delivery_id: DeliveryId,
        cancelled_at_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        self.store.outbox().cancel(delivery_id, cancelled_at_ms)
    }

    pub fn expire(
        &self,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        self.store.outbox().expire(delivery_id, now_ms)
    }

    pub fn dead_letter(
        &self,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        self.store.outbox().dead_letter(delivery_id, now_ms)
    }

    pub fn pending_due(
        &self,
        now_ms: u64,
        limit: usize,
    ) -> Result<Vec<OutboxDelivery>, OutboxStoreError> {
        self.store.outbox().pending_due(now_ms, limit)
    }

    pub fn pending_due_for_peer(
        &self,
        now_ms: u64,
        peer_account: hub_core::ids::AccountId,
        limit: usize,
    ) -> Result<Vec<OutboxDelivery>, OutboxStoreError> {
        self.store
            .outbox()
            .pending_due_for_peer(now_ms, peer_account, limit)
    }

    pub fn pending_due_for_route(
        &self,
        now_ms: u64,
        local_account: hub_core::ids::AccountId,
        peer_account: hub_core::ids::AccountId,
        limit: usize,
    ) -> Result<Vec<OutboxDelivery>, OutboxStoreError> {
        self.store
            .outbox()
            .pending_due_for_route(now_ms, local_account, peer_account, limit)
    }

    fn apply_receipt(
        &self,
        receipt: &Receipt,
        recipient_manifest: &DeviceManifest,
        authority_guard: &hub_store::PeerGovernanceFrontierGuard,
        observed_at_ms: u64,
    ) -> Result<OutboxReceiptApplyOutcome, ApplyReceiptError> {
        let verified = verify_receipt_for_manifest(receipt, recipient_manifest)?;
        Ok(self.store.outbox().apply_receipt_with_outcome(
            verified,
            authority_guard,
            observed_at_ms,
        )?)
    }

    pub fn apply_receipt_body(
        &self,
        body: &ReceiptBody,
        observed_at_ms: u64,
    ) -> Result<OutboxStatus, ApplyReceiptError> {
        self.apply_receipt_body_with_authority_pages(body, &[], observed_at_ms)
    }

    pub fn apply_receipt_exchange(
        &self,
        receipt: &hub_net::FriendReceipt,
        observed_at_ms: u64,
    ) -> Result<OutboxStatus, ApplyReceiptError> {
        self.apply_receipt_body_with_authority_pages(
            &receipt.body,
            &receipt.authority_pages,
            observed_at_ms,
        )
    }

    pub fn apply_receipt_body_with_authority_pages(
        &self,
        body: &ReceiptBody,
        authority_pages: &[hub_core::manifest_authority::ManifestAuthorityPage],
        observed_at_ms: u64,
    ) -> Result<OutboxStatus, ApplyReceiptError> {
        body.validate_shape()?;
        let recipient = crate::friend_ingress::validate_manifest_authority(
            &body.receiver_manifest_governance_proof,
            authority_pages,
        )
        .map_err(|error| ApplyReceiptError::ManifestProof(Box::new(error)))?;
        let authority_guard = crate::friend_ingress::require_current_peer_manifest_authority(
            self.store,
            body.receipt.unsigned.sender_account,
            body.receipt.unsigned.receiver_account,
            &recipient,
            body.receipt.unsigned.receiving_device,
            body.receipt.unsigned.receiving_device_generation,
            None,
            crate::friend_ingress::UnknownPeerAuthority::Permit,
        )
        .map_err(|error| ApplyReceiptError::ManifestProof(Box::new(error)))?;
        let unsigned = &body.receipt.unsigned;
        let room_invite = self
            .store
            .outbox()
            .outgoing_room_invite_dispatch_by_delivery(
                unsigned.sender_account,
                unsigned.delivery_id,
            )?;
        let room_delivery = if let Some(dispatch) = room_invite {
            Some((dispatch.room_id, dispatch.invite_operation_id))
        } else if let Some(dispatch) = self
            .store
            .outbox()
            .outgoing_room_join_request_dispatch_by_delivery(
                unsigned.sender_account,
                unsigned.delivery_id,
            )?
        {
            Some((dispatch.room_id, dispatch.invite_operation_id))
        } else {
            self.store
                .outbox()
                .outgoing_room_join_grant_dispatch_by_delivery(
                    unsigned.sender_account,
                    unsigned.delivery_id,
                )?
                .map(|dispatch| (dispatch.room_id, dispatch.grant_operation_id))
        };
        let outcome = self.apply_receipt(
            &body.receipt,
            &recipient.manifest,
            &authority_guard,
            observed_at_ms,
        )?;
        if outcome.kind == OutboxReceiptApplyKind::Applied {
            if let Some((room_id, invite_operation_id)) = room_delivery {
                self.app.publish_room_invalidation(
                    unsigned.sender_account,
                    crate::RoomInvalidation::LifecycleDelivery { room_id },
                );
                let _ = self.app.clear_room_delivery_runtime(
                    unsigned.sender_account,
                    room_id,
                    invite_operation_id,
                );
            } else {
                let mut scopes = vec![
                    crate::StateInvalidationScope::Conversation {
                        peer_account_id: unsigned.receiver_account,
                    },
                    crate::StateInvalidationScope::Delivery {
                        peer_account_id: unsigned.receiver_account,
                        delivery_id: unsigned.delivery_id,
                    },
                ];
                if self
                    .app
                    .activity()
                    .current(unsigned.sender_account)
                    .is_ok_and(|items| {
                        items
                            .iter()
                            .any(|item| item.delivery_id == unsigned.delivery_id)
                    })
                {
                    scopes.push(crate::StateInvalidationScope::Activity);
                }
                let _ = self
                    .app
                    .publish_state_invalidation(unsigned.sender_account, scopes);
            }
        }
        Ok(outcome.status)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ApplyReceiptError {
    #[error(transparent)]
    Carrier(#[from] hub_core::friend::FriendCarrierError),
    #[error("receipt manifest proof is invalid: {0}")]
    ManifestProof(Box<crate::FriendIngressError>),
    #[error(transparent)]
    Verification(#[from] CryptoError),
    #[error(transparent)]
    Store(#[from] OutboxStoreError),
}
