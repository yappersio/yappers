//! Test-only auto-confirming comparison for pairing fixtures.
#![allow(clippy::unwrap_used, clippy::expect_used, dead_code)]

use hub_app::{
    DevicePairingError, DevicePairingProgress, DevicePairingReport, PairingComparisonDecision,
    PairingComparisonFuture, PairingComparisonGate, PairingComparisonPrompt, PendingDevicePairing,
};

pub struct MatchGate;

impl PairingComparisonGate for MatchGate {
    fn decide(&self, _prompt: PairingComparisonPrompt) -> PairingComparisonFuture {
        Box::pin(async { PairingComparisonDecision::Match })
    }
}

pub async fn complete_matching(
    pending: PendingDevicePairing,
) -> Result<DevicePairingReport, DevicePairingError> {
    let comparison = pending.comparison();
    pending
        .complete_until(std::future::pending::<()>(), move |progress| {
            if matches!(progress, DevicePairingProgress::ComparingWords(_)) {
                let _ = comparison.answer(PairingComparisonDecision::Match);
            }
        })
        .await
}
