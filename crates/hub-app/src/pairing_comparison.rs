//! T49 approver-side human comparison and its gate into root authorization.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use hub_core::{
    domain::ProfileDisplayName,
    ids::{AccountId, PairingSessionId},
    limits::PAIRING_COMPARISON_TTL_MS,
    pairing::{PairingComparisonConfirm, PairingPreAuthorizationTranscript},
};
use hub_crypto::{CryptoError, DeviceKeyBundle, OsEntropy, pairing::PairingComparisonSecret};
use hub_net::{
    IrohEndpoint, IrohEndpointAddr, PairingClient, PairingClientError, PairingComparisonPoll,
};

use crate::{HubApp, ProfileSearchError};

/// One approver X2 attempt's result.
pub type PairingComparisonFuture =
    Pin<Box<dyn Future<Output = PairingComparisonDecision> + Send + 'static>>;

/// What the person on the approving device sees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairingComparisonPrompt {
    pub session_id: PairingSessionId,
    pub words: [&'static str; 4],
    pub account_id: AccountId,
    pub display_name: Option<ProfileDisplayName>,
    pub expires_in: Duration,
}

/// The person's answer on either device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingComparisonDecision {
    Match,
    Mismatch,
}

/// Waits for the person on the approving device.
pub trait PairingComparisonGate: Send + Sync {
    fn decide(&self, prompt: PairingComparisonPrompt) -> PairingComparisonFuture;
}

/// The proof that this approver saw an explicit match and verified the joiner's tag. It is the
/// only key to `request_authorization` and everything behind it.
pub struct ConfirmedPairingComparison {
    _sealed: (),
}

impl ConfirmedPairingComparison {
    /// Verifies the joiner's role tag. The approver reaches this only after its own person
    /// answered Match and exchange X2 returned a confirmation.
    pub fn verify(
        secret: &PairingComparisonSecret,
        transcript: &PairingPreAuthorizationTranscript,
        joiner_confirm: &PairingComparisonConfirm,
    ) -> Result<Self, PairingComparisonError> {
        secret
            .verify_confirmation(
                hub_core::wire::PairingConfirmationRole::INITIATOR,
                transcript,
                &joiner_confirm.tag,
            )
            .map_err(|_| PairingComparisonError::Rejected)?;
        Ok(Self { _sealed: () })
    }
}

#[cfg(test)]
pub(crate) fn confirmed_for_test() -> ConfirmedPairingComparison {
    ConfirmedPairingComparison { _sealed: () }
}

impl std::fmt::Debug for ConfirmedPairingComparison {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ConfirmedPairingComparison([CONFIRMED])")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PairingComparisonError {
    #[error("the comparison words did not match")]
    Mismatch,
    #[error("the comparison words were not confirmed in time")]
    TimedOut,
    #[error("the comparison was rejected or its proof was invalid")]
    Rejected,
    #[error(transparent)]
    Profile(#[from] ProfileSearchError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
}

/// Runs X1, waits for the approver's person, then polls X2 until the joiner confirms.
pub(crate) async fn compare_and_confirm(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    destination: IrohEndpointAddr,
    transcript: &PairingPreAuthorizationTranscript,
    device: Arc<DeviceKeyBundle>,
    now_ms: u64,
    gate: &dyn PairingComparisonGate,
) -> Result<ConfirmedPairingComparison, PairingComparisonError> {
    let authored = match app
        .profile_search()
        .author_local_profile_card(&device, now_ms)
    {
        Ok(card) => Some(card.card),
        Err(ProfileSearchError::ProfileUnavailable) => None,
        Err(error) => return Err(error.into()),
    };
    let account_id = transcript.challenge.requested_account_id;
    let frontier_before = app
        .current_manifest_authority(account_id)
        .ok()
        .map(|authority| authority.manifest().manifest_id);
    let mut entropy = OsEntropy;
    let secret = PairingClient::new()
        .compare(
            endpoint,
            destination.clone(),
            transcript,
            authored.as_ref(),
            &mut entropy,
        )
        .await
        .map_err(comparison_exchange_error)?;
    let prompt = PairingComparisonPrompt {
        session_id: transcript.offer.session_id,
        words: secret.words(),
        account_id: transcript.challenge.requested_account_id,
        display_name: authored
            .as_ref()
            .map(|card| card.unsigned.display_name.clone()),
        expires_in: Duration::from_millis(PAIRING_COMPARISON_TTL_MS),
    };
    let deadline = tokio::time::Instant::now() + Duration::from_millis(PAIRING_COMPARISON_TTL_MS);
    let decision = tokio::time::timeout_at(deadline, gate.decide(prompt))
        .await
        .map_err(|_| PairingComparisonError::TimedOut)?;
    if decision == PairingComparisonDecision::Mismatch {
        let _ = PairingClient::new()
            .end_comparison(endpoint, destination, transcript)
            .await;
        return Err(PairingComparisonError::Mismatch);
    }
    // D2: the network lock is not the only writer; the code the person scanned must still be
    // unused and the account authority must not have moved while they read the words.
    if !approval_is_unchanged(app, transcript, frontier_before.as_ref()) {
        let _ = PairingClient::new()
            .end_comparison(endpoint, destination, transcript)
            .await;
        return Err(PairingComparisonError::Rejected);
    }
    loop {
        let poll = tokio::time::timeout_at(
            deadline,
            PairingClient::new().confirm_comparison(
                endpoint,
                destination.clone(),
                transcript,
                &secret,
            ),
        )
        .await
        .map_err(|_| PairingComparisonError::TimedOut)?
        .map_err(comparison_exchange_error)?;
        match poll {
            PairingComparisonPoll::Confirmed(confirm) => {
                if !approval_is_unchanged(app, transcript, frontier_before.as_ref()) {
                    let _ = PairingClient::new()
                        .end_comparison(endpoint, destination.clone(), transcript)
                        .await;
                    return Err(PairingComparisonError::Rejected);
                }
                return ConfirmedPairingComparison::verify(&secret, transcript, &confirm);
            }
            PairingComparisonPoll::Pending(_) => {
                if tokio::time::Instant::now() >= deadline {
                    let _ = PairingClient::new()
                        .end_comparison(endpoint, destination.clone(), transcript)
                        .await;
                    return Err(PairingComparisonError::TimedOut);
                }
            }
        }
    }
}

fn approval_is_unchanged(
    app: &HubApp,
    transcript: &PairingPreAuthorizationTranscript,
    frontier_before: Option<&hub_core::ids::ManifestId>,
) -> bool {
    if app
        .pairing_approval()
        .offer_was_approved(transcript.challenge.requested_account_id, &transcript.offer)
        .unwrap_or(true)
    {
        return false;
    }
    let after = app
        .current_manifest_authority(transcript.challenge.requested_account_id)
        .ok()
        .map(|authority| authority.manifest().manifest_id);
    after.as_ref() == frontier_before
}

fn comparison_exchange_error(error: PairingClientError) -> PairingComparisonError {
    match error {
        PairingClientError::Timeout => PairingComparisonError::TimedOut,
        PairingClientError::ComparisonEnded | PairingClientError::ComparisonInvalid => {
            PairingComparisonError::Rejected
        }
        _ => PairingComparisonError::Rejected,
    }
}

/// Gates for tests and the swarm; never compiled into a release build.
#[cfg(any(test, feature = "swarm-hooks"))]
#[allow(dead_code)]
pub mod testing {
    use std::sync::{Arc, Mutex};

    use super::{
        PairingComparisonDecision, PairingComparisonFuture, PairingComparisonGate,
        PairingComparisonPrompt,
    };

    /// Answers a fixed sequence, repeating the last answer, and records every prompt.
    #[derive(Clone, Debug, Default)]
    pub struct RecordingGate {
        answers: Arc<Mutex<Vec<PairingComparisonDecision>>>,
        prompts: Arc<Mutex<Vec<PairingComparisonPrompt>>>,
    }

    impl RecordingGate {
        #[must_use]
        pub fn new(answers: Vec<PairingComparisonDecision>) -> Self {
            Self {
                answers: Arc::new(Mutex::new(answers)),
                prompts: Arc::new(Mutex::new(Vec::new())),
            }
        }

        #[must_use]
        pub fn prompts(&self) -> Vec<PairingComparisonPrompt> {
            self.prompts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }
    }

    impl PairingComparisonGate for RecordingGate {
        fn decide(&self, prompt: PairingComparisonPrompt) -> PairingComparisonFuture {
            self.prompts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(prompt);
            let answer = {
                let mut answers = self
                    .answers
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if answers.len() > 1 {
                    answers.remove(0)
                } else {
                    answers
                        .first()
                        .copied()
                        .unwrap_or(PairingComparisonDecision::Match)
                }
            };
            Box::pin(async move { answer })
        }
    }
}
