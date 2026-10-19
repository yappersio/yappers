use hub_core::{
    receipt::Receipt,
    sender_authority::{ArtifactAuthorityCarrier, FinalizedArtifactAuthorityEvidence},
    wire::ReceiptStatus,
};
use hub_crypto::{CryptoError, verify_receipt_for_manifest};
use hub_store::{OutboxReceiptApplyOutcome, OutboxStatus, OutboxStoreError, Store};
use hub_viewbase::ValidatedArtifactGovernance;

/// Receipts for this device's own deliveries; everything else about the outbox is
/// `Store::outbox`.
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
        if receipt.unsigned.status == ReceiptStatus::RETRY_LATER {
            // R-FRIEND-6: the recipient kept nothing; the delivery stays pending.
            return Err(ApplyReceiptError::RetryLater);
        }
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
    /// The recipient's verified `RETRY_LATER` receipt: it refused the packet for now and kept
    /// nothing of it, so the delivery stays pending and is sent again later (R-FRIEND-6).
    #[error("the recipient asked for the delivery again later")]
    RetryLater,
}
