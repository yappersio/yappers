use hub_core::{
    friend_v2::{FriendDecisionBodyV2, FriendPacketBodyV2, FriendRequestBodyV2},
    ids::AccountId,
    manifest::ManifestProofBytesV1,
    wire::{PacketKindV1, WireVersionV2},
};
use hub_net::{
    FriendControlBodyV2, FriendPacketClientV2, FriendRequestClientV2, IrohEndpoint,
    IrohEndpointAddr,
};

use crate::HubApp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    base_delay_ms: u64,
    max_delay_ms: u64,
}

impl RetryPolicy {
    pub fn new(base_delay_ms: u64, max_delay_ms: u64) -> Result<Self, DeliveryRetryError> {
        if base_delay_ms == 0 || max_delay_ms < base_delay_ms {
            return Err(DeliveryRetryError::InvalidPolicy);
        }
        Ok(Self {
            base_delay_ms,
            max_delay_ms,
        })
    }

    #[must_use]
    pub fn next_retry_at(self, attempted_at_ms: u64, prior_attempt_count: u32) -> u64 {
        let delay = self
            .base_delay_ms
            .saturating_mul(1_u64 << prior_attempt_count.min(31))
            .min(self.max_delay_ms);
        attempted_at_ms.saturating_add(delay)
    }
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            base_delay_ms: 5_000,
            max_delay_ms: 300_000,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeliveryRetryReport {
    pub attempted: u32,
    pub delivered: u32,
    pub deferred: u32,
    pub unsupported: u32,
}

pub struct DeliveryRetry<'app> {
    app: &'app HubApp,
    friend_control: FriendRequestClientV2,
    friend_packet: FriendPacketClientV2,
    policy: RetryPolicy,
}

#[derive(Clone, Copy, Debug)]
pub struct DeliveryRetryTarget<'proof> {
    pub destination: &'proof IrohEndpointAddr,
    pub local_account: AccountId,
    pub peer_account: AccountId,
    pub local_manifest_proof: &'proof ManifestProofBytesV1,
}

impl<'app> DeliveryRetry<'app> {
    pub(crate) fn new(app: &'app HubApp) -> Self {
        Self {
            app,
            friend_control: FriendRequestClientV2::new(),
            friend_packet: FriendPacketClientV2::new(),
            policy: RetryPolicy::default(),
        }
    }

    #[must_use]
    pub fn with_policy(mut self, policy: RetryPolicy) -> Self {
        self.policy = policy;
        self
    }

    pub async fn flush_route(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        now_ms: u64,
        limit: usize,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        let DeliveryRetryTarget {
            destination,
            local_account,
            peer_account,
            local_manifest_proof,
        } = target;
        let due = self.app.deliveries().pending_due_for_route(
            now_ms,
            local_account,
            peer_account,
            limit,
        )?;
        let mut report = DeliveryRetryReport::default();
        for delivery in due {
            let envelope = delivery.envelope.clone();
            let receipt = match envelope.kind {
                PacketKindV1::FRIEND_REQUEST => self
                    .friend_control
                    .send(
                        endpoint,
                        destination.clone(),
                        &FriendControlBodyV2::Request(FriendRequestBodyV2 {
                            version: WireVersionV2::new(),
                            sender_manifest_governance_proof: local_manifest_proof.clone(),
                            packet: envelope.clone(),
                        }),
                    )
                    .await
                    .ok(),
                PacketKindV1::FRIEND_DECISION => self
                    .friend_control
                    .send(
                        endpoint,
                        destination.clone(),
                        &FriendControlBodyV2::Decision(FriendDecisionBodyV2 {
                            version: WireVersionV2::new(),
                            sender_manifest_governance_proof: local_manifest_proof.clone(),
                            packet: envelope.clone(),
                        }),
                    )
                    .await
                    .ok(),
                PacketKindV1::GENERIC => self
                    .friend_packet
                    .send(
                        endpoint,
                        destination.clone(),
                        &FriendPacketBodyV2 {
                            version: WireVersionV2::new(),
                            sender_manifest_governance_proof: local_manifest_proof.clone(),
                            packet: envelope.clone(),
                        },
                    )
                    .await
                    .ok(),
                _ => {
                    report.unsupported = report.unsupported.saturating_add(1);
                    continue;
                }
            };
            report.attempted = report.attempted.saturating_add(1);
            let delivered = receipt.is_some_and(|receipt| {
                self.app
                    .deliveries()
                    .apply_receipt_body(&receipt, now_ms)
                    .is_ok()
            });
            if delivered {
                report.delivered = report.delivered.saturating_add(1);
            } else {
                self.app.deliveries().record_retry(
                    envelope.delivery_id,
                    now_ms,
                    self.policy.next_retry_at(now_ms, delivery.attempt_count),
                )?;
                report.deferred = report.deferred.saturating_add(1);
            }
        }
        Ok(report)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DeliveryRetryError {
    #[error(transparent)]
    Outbox(#[from] hub_store::OutboxStoreError),
    #[error("retry policy requires a positive base delay bounded by its maximum")]
    InvalidPolicy,
}

#[cfg(test)]
mod tests {
    use super::RetryPolicy;

    #[test]
    fn retry_policy_is_exponential_and_bounded() {
        let policy = RetryPolicy::new(10, 50).unwrap();
        assert_eq!(policy.next_retry_at(100, 0), 110);
        assert_eq!(policy.next_retry_at(100, 1), 120);
        assert_eq!(policy.next_retry_at(100, 2), 140);
        assert_eq!(policy.next_retry_at(100, 3), 150);
        assert_eq!(policy.next_retry_at(u64::MAX - 5, 0), u64::MAX);
    }
}
