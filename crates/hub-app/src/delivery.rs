use hub_core::{
    ids::DeliveryId,
    packet::PacketEnvelope,
    receipt::Receipt,
    sender_authority::{ArtifactAuthorityCarrier, FinalizedArtifactAuthorityEvidence},
};
use hub_crypto::{CryptoError, EntropySource, verify_receipt_for_manifest};
use hub_store::{
    OutboxAllocation, OutboxDelivery, OutboxMailboxCopyState, OutboxReceiptApplyOutcome,
    OutboxStatus, OutboxStoreError, SenderSelector, Store,
};
use hub_viewbase::ValidatedArtifactGovernance;

pub struct DeliveryUseCases<'store> {
    store: &'store Store,
    app: &'store crate::HubApp,
}

impl<'store> DeliveryUseCases<'store> {
    pub(crate) fn new(app: &'store crate::HubApp) -> Self {
        Self {
            store: app.store(),
            app,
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

    pub fn apply_direct_receipt_with_finalized_authority(
        &self,
        receipt: &Receipt,
        carrier: &ArtifactAuthorityCarrier,
        evidence: &FinalizedArtifactAuthorityEvidence,
        observed_at_ms: u64,
    ) -> Result<OutboxStatus, ApplyReceiptError> {
        let outcome = self.apply_direct_receipt_with_finalized_authority_with_outcome(
            receipt,
            carrier,
            evidence,
            observed_at_ms,
        )?;
        Ok(receipt_apply_status(outcome))
    }

    pub fn apply_direct_receipt_with_finalized_authority_with_outcome(
        &self,
        receipt: &Receipt,
        carrier: &ArtifactAuthorityCarrier,
        evidence: &FinalizedArtifactAuthorityEvidence,
        observed_at_ms: u64,
    ) -> Result<OutboxReceiptApplyOutcome, ApplyReceiptError> {
        let artifact_governance = ValidatedArtifactGovernance::validate(carrier, evidence)?;
        self.apply_historical_receipt_authority_with_outcome(
            receipt,
            &artifact_governance,
            observed_at_ms,
            true,
        )
    }

    pub fn apply_mailbox_receipt_with_finalized_authority(
        &self,
        receipt: &Receipt,
        carrier: &ArtifactAuthorityCarrier,
        evidence: &FinalizedArtifactAuthorityEvidence,
        observed_at_ms: u64,
    ) -> Result<OutboxStatus, ApplyReceiptError> {
        let outcome = self.apply_mailbox_receipt_with_finalized_authority_with_outcome(
            receipt,
            carrier,
            evidence,
            observed_at_ms,
        )?;
        Ok(receipt_apply_status(outcome))
    }

    pub fn apply_mailbox_receipt_with_finalized_authority_with_outcome(
        &self,
        receipt: &Receipt,
        carrier: &ArtifactAuthorityCarrier,
        evidence: &FinalizedArtifactAuthorityEvidence,
        observed_at_ms: u64,
    ) -> Result<OutboxReceiptApplyOutcome, ApplyReceiptError> {
        let artifact_governance = ValidatedArtifactGovernance::validate(carrier, evidence)?;
        self.apply_historical_receipt_authority_with_outcome(
            receipt,
            &artifact_governance,
            observed_at_ms,
            false,
        )
    }

    pub fn apply_receipt_exchange(
        &self,
        receipt: &hub_net::FriendReceipt,
        observed_at_ms: u64,
    ) -> Result<OutboxStatus, ApplyReceiptError> {
        let outcome = self.apply_receipt_exchange_with_outcome(receipt, observed_at_ms)?;
        Ok(receipt_apply_status(outcome))
    }

    pub fn apply_receipt_exchange_with_outcome(
        &self,
        receipt: &hub_net::FriendReceipt,
        observed_at_ms: u64,
    ) -> Result<OutboxReceiptApplyOutcome, ApplyReceiptError> {
        receipt.body.validate_shape()?;
        self.apply_direct_receipt_with_finalized_authority_with_outcome(
            &receipt.body.receipt,
            &receipt.body.authority,
            &receipt.authority,
            observed_at_ms,
        )
    }

    fn apply_historical_receipt_authority_with_outcome(
        &self,
        receipt: &Receipt,
        artifact_governance: &ValidatedArtifactGovernance,
        observed_at_ms: u64,
        record_direct_attempt: bool,
    ) -> Result<OutboxReceiptApplyOutcome, ApplyReceiptError> {
        let historical = self
            .store
            .peer_governance()
            .prepare_standalone_historical_receipt_authorship(
                receipt.unsigned.sender_account,
                receipt,
                artifact_governance,
            )?;
        let verified = verify_receipt_for_manifest(receipt, historical.manifest())?;
        let outbox = self.store.outbox();
        let outcome = if record_direct_attempt {
            outbox.apply_direct_receipt_attempt_with_historical_authority_with_outcome(
                verified,
                historical.manifest(),
                observed_at_ms,
            )?
        } else {
            outbox.apply_receipt_with_historical_authority_with_outcome(
                verified,
                historical.manifest(),
                observed_at_ms,
            )?
        };
        self.app.consume_outbox_receipt_apply_outcome(&outcome);
        Ok(outcome)
    }
}

fn receipt_apply_status(outcome: OutboxReceiptApplyOutcome) -> OutboxStatus {
    outcome.status()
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
    #[error(transparent)]
    Authority(#[from] hub_store::ArtifactAuthorityIngressPrepareError),
    #[error(transparent)]
    ArtifactGovernance(#[from] hub_viewbase::ValidatedArtifactGovernanceError),
}
