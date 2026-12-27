//! T49 approver-side human comparison and its gate into root authorization.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use hub_core::{
    domain::ProfileDisplayName,
    ids::{AccountId, GovernanceOpId, ManifestId, PairingSessionId},
    limits::PAIRING_COMPARISON_TTL_MS,
    pairing::{PairingComparisonConfirm, PairingPreAuthorizationTranscript},
};
use hub_crypto::{CryptoError, DeviceKeyBundle, OsEntropy, pairing::PairingComparisonSecret};
use hub_net::{
    FrameIoError, IrohEndpoint, IrohEndpointAddr, PairingClient, PairingClientError,
    PairingComparisonPoll,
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

/// The account authority one approval prepared against: its manifest and governance frontier.
/// The approval only commits an authorization that still extends exactly these values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairingApprovalAuthority {
    manifest_id: ManifestId,
    governance_heads: Vec<GovernanceOpId>,
}

impl PairingApprovalAuthority {
    /// Reads the account's current authority. A failed read is an error, never a usable value.
    pub(crate) fn current(
        app: &HubApp,
        account_id: AccountId,
    ) -> Result<Self, PairingComparisonError> {
        let authority = app
            .current_manifest_authority(account_id)
            .map_err(|_| PairingComparisonError::Rejected)?;
        Ok(Self {
            manifest_id: authority.manifest().manifest_id,
            governance_heads: authority.governance().reduction().governance_heads.clone(),
        })
    }

    #[must_use]
    pub const fn manifest_id(&self) -> ManifestId {
        self.manifest_id
    }

    #[must_use]
    pub fn governance_heads(&self) -> &[GovernanceOpId] {
        &self.governance_heads
    }
}

/// The authority a confirmed comparison was checked against. A test fixture that never ran a
/// comparison has nothing to re-check.
pub(crate) enum CapturedPairingAuthority {
    Captured(PairingApprovalAuthority),
    #[cfg(test)]
    Unchecked,
}

impl CapturedPairingAuthority {
    /// The captured values, or `None` in a fixture that never ran a comparison.
    pub(crate) fn captured(&self) -> Option<&PairingApprovalAuthority> {
        match self {
            Self::Captured(authority) => Some(authority),
            #[cfg(test)]
            Self::Unchecked => None,
        }
    }
}

/// A fixture that never ran a comparison has no captured authority to require.
#[cfg(test)]
pub(crate) const fn unchecked_authority() -> CapturedPairingAuthority {
    CapturedPairingAuthority::Unchecked
}

/// The proof that this approver saw an explicit match and verified the joiner's tag. It is the
/// only key to `request_authorization` and everything behind it.
pub struct ConfirmedPairingComparison {
    authority: CapturedPairingAuthority,
}

impl ConfirmedPairingComparison {
    /// Verifies the joiner's role tag. The approver reaches this only after its own person
    /// answered Match and exchange X2 returned a confirmation.
    fn verify(
        secret: &PairingComparisonSecret,
        transcript: &PairingPreAuthorizationTranscript,
        joiner_confirm: &PairingComparisonConfirm,
        authority: PairingApprovalAuthority,
    ) -> Result<Self, PairingComparisonError> {
        secret
            .verify_confirmation(
                hub_core::wire::PairingConfirmationRole::INITIATOR,
                transcript,
                &joiner_confirm.tag,
            )
            .map_err(|_| PairingComparisonError::Rejected)?;
        Ok(Self {
            authority: CapturedPairingAuthority::Captured(authority),
        })
    }

    pub(crate) const fn captured_authority(&self) -> &CapturedPairingAuthority {
        &self.authority
    }
}

#[cfg(test)]
pub(crate) fn confirmed_for_test() -> ConfirmedPairingComparison {
    ConfirmedPairingComparison {
        authority: CapturedPairingAuthority::Unchecked,
    }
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

/// One approver comparison after X1. The words are shown; the person has not answered. It
/// holds its own endpoint and app handles and no lock of any kind.
pub struct BegunPairingComparison {
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    destination: IrohEndpointAddr,
    transcript: PairingPreAuthorizationTranscript,
    authority: PairingApprovalAuthority,
    secret: PairingComparisonSecret,
    prompt: PairingComparisonPrompt,
    deadline: tokio::time::Instant,
}

impl BegunPairingComparison {
    #[must_use]
    pub const fn prompt(&self) -> &PairingComparisonPrompt {
        &self.prompt
    }

    /// The fixed 120 second deadline of this comparison.
    #[must_use]
    pub const fn deadline(&self) -> tokio::time::Instant {
        self.deadline
    }

    /// Ends the comparison on the joiner without an approval, for a host that cannot go on.
    pub async fn end(self) {
        end_comparison(&self.endpoint, self.destination, &self.transcript).await;
    }
}

async fn read_profile<T>(
    mut read: impl FnMut() -> Result<T, ProfileSearchError>,
) -> Result<T, ProfileSearchError> {
    use tokio::time::{Instant, sleep_until};

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match read() {
            Err(ProfileSearchError::AccountView(error)) if error.publication_in_flight() => {
                let next = Instant::now() + Duration::from_millis(50);
                sleep_until(next.min(deadline)).await;
                if next > deadline || Instant::now() > deadline {
                    return Err(error.into());
                }
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod profile_read_tests {
    use super::*;
    use tokio::time::Instant;

    fn busy() -> ProfileSearchError {
        crate::RebuildAccountViewError::from(crate::AccountViewPublicationError::Store(
            hub_store::AccountViewEvidenceStoreError::PublicationInFlight,
        ))
        .into()
    }

    #[tokio::test(start_paused = true)]
    async fn retries_until_ready() {
        let start = Instant::now();
        let mut attempts = 0;
        let result = read_profile(|| {
            attempts += 1;
            if attempts <= 3 { Err(busy()) } else { Ok(7) }
        })
        .await;
        assert_eq!(result.unwrap(), 7);
        assert_eq!(start.elapsed(), Duration::from_millis(150));
    }

    #[tokio::test(start_paused = true)]
    async fn stops_after_ten_seconds() {
        let start = Instant::now();
        let result = read_profile::<()>(|| Err(busy())).await;
        assert!(
            matches!(result, Err(ProfileSearchError::AccountView(e)) if e.publication_in_flight())
        );
        assert_eq!(start.elapsed(), Duration::from_secs(10));
    }

    #[tokio::test(start_paused = true)]
    async fn returns_other_errors_immediately() {
        let start = Instant::now();
        let result = read_profile::<()>(|| Err(ProfileSearchError::ProfileUnavailable)).await;
        assert!(matches!(
            result,
            Err(ProfileSearchError::ProfileUnavailable)
        ));
        assert_eq!(start.elapsed(), Duration::ZERO);
    }
}

/// Runs X1 and shows the words: everything the person's answer waits on.
pub(crate) async fn begin_comparison(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    destination: IrohEndpointAddr,
    transcript: PairingPreAuthorizationTranscript,
    device: Arc<DeviceKeyBundle>,
    now_ms: u64,
) -> Result<BegunPairingComparison, PairingComparisonError> {
    let authored = match read_profile(|| {
        app.profile_search()
            .author_local_profile_card(&device, now_ms)
    })
    .await
    {
        Ok(card) => Some(card.card),
        Err(ProfileSearchError::ProfileUnavailable) => None,
        Err(error) => return Err(error.into()),
    };
    let account_id = transcript.challenge.requested_account_id;
    // D2: the code the person scanned must still be unused and the account authority must not
    // move while they read the words. A failed read refuses the approval.
    let authority = PairingApprovalAuthority::current(&app, account_id)?;
    let mut entropy = OsEntropy;
    let secret = PairingClient::new()
        .compare(
            &endpoint,
            destination.clone(),
            &transcript,
            authored.as_ref(),
            &mut entropy,
        )
        .await
        .map_err(comparison_exchange_error)?;
    let prompt = PairingComparisonPrompt {
        session_id: transcript.offer.session_id,
        words: secret.words(),
        account_id,
        display_name: authored
            .as_ref()
            .map(|card| card.unsigned.display_name.clone()),
        expires_in: Duration::from_millis(PAIRING_COMPARISON_TTL_MS),
    };
    let deadline = tokio::time::Instant::now() + Duration::from_millis(PAIRING_COMPARISON_TTL_MS);
    Ok(BegunPairingComparison {
        app,
        endpoint,
        destination,
        transcript,
        authority,
        secret,
        prompt,
        deadline,
    })
}

/// Takes the person's answer (`None` when they did not answer in time) and polls X2 until the
/// joiner confirms. Every failure ends the comparison on the joiner with close code 3.
pub(crate) async fn finish_comparison(
    begun: BegunPairingComparison,
    decision: Option<PairingComparisonDecision>,
) -> Result<ConfirmedPairingComparison, PairingComparisonError> {
    let BegunPairingComparison {
        app,
        endpoint,
        destination,
        transcript,
        authority,
        secret,
        deadline,
        ..
    } = begun;
    match decision {
        Some(PairingComparisonDecision::Match) => {}
        Some(PairingComparisonDecision::Mismatch) => {
            end_comparison(&endpoint, destination, &transcript).await;
            return Err(PairingComparisonError::Mismatch);
        }
        None => {
            end_comparison(&endpoint, destination, &transcript).await;
            return Err(PairingComparisonError::TimedOut);
        }
    }
    if !approval_is_unchanged(&app, &transcript, &authority, false) {
        end_comparison(&endpoint, destination, &transcript).await;
        return Err(PairingComparisonError::Rejected);
    }
    loop {
        let poll = match tokio::time::timeout_at(
            deadline,
            PairingClient::new().confirm_comparison(
                &endpoint,
                destination.clone(),
                &transcript,
                &secret,
            ),
        )
        .await
        {
            Err(_) => {
                end_comparison(&endpoint, destination, &transcript).await;
                return Err(PairingComparisonError::TimedOut);
            }
            Ok(Err(error)) => {
                // A bad tag from the joiner is its answer: end the session there instead of
                // leaving it waiting for an authorization that will never come. A peer that
                // already closed with code 3 needs no answer.
                if matches!(error, PairingClientError::ComparisonInvalid) {
                    end_comparison(&endpoint, destination.clone(), &transcript).await;
                }
                let error = comparison_exchange_error(error);
                // One X2 attempt timed out; the session's own deadline still owns the wait.
                if matches!(error, PairingComparisonError::TimedOut)
                    && tokio::time::Instant::now() < deadline
                {
                    continue;
                }
                if matches!(error, PairingComparisonError::TimedOut) {
                    end_comparison(&endpoint, destination, &transcript).await;
                }
                return Err(error);
            }
            Ok(Ok(poll)) => poll,
        };
        match poll {
            PairingComparisonPoll::Confirmed(confirm) => {
                // The joiner latched Confirmed. A re-check that fails now must tell it the
                // session is dead, not leave it waiting for an authorization that never comes.
                if !approval_is_unchanged(&app, &transcript, &authority, true) {
                    end_comparison(&endpoint, destination, &transcript).await;
                    return Err(PairingComparisonError::Rejected);
                }
                return ConfirmedPairingComparison::verify(
                    &secret,
                    &transcript,
                    &confirm,
                    authority,
                );
            }
            PairingComparisonPoll::Pending(_) => {
                if tokio::time::Instant::now() >= deadline {
                    end_comparison(&endpoint, destination, &transcript).await;
                    return Err(PairingComparisonError::TimedOut);
                }
            }
        }
    }
}

/// Runs X1, waits for the approver's person, then polls X2 until the joiner confirms.
pub(crate) async fn compare_and_confirm(
    app: Arc<HubApp>,
    endpoint: &IrohEndpoint,
    destination: IrohEndpointAddr,
    transcript: &PairingPreAuthorizationTranscript,
    device: Arc<DeviceKeyBundle>,
    now_ms: u64,
    gate: &dyn PairingComparisonGate,
) -> Result<ConfirmedPairingComparison, PairingComparisonError> {
    let begun = begin_comparison(
        app,
        endpoint.clone(),
        destination,
        transcript.clone(),
        device,
        now_ms,
    )
    .await?;
    let deadline = begun.deadline();
    let decision = tokio::time::timeout_at(deadline, gate.decide(begun.prompt().clone()))
        .await
        .ok();
    finish_comparison(begun, decision).await
}

/// Best effort: the joiner ends at once instead of waiting out its session control window.
async fn end_comparison(
    endpoint: &IrohEndpoint,
    destination: IrohEndpointAddr,
    transcript: &PairingPreAuthorizationTranscript,
) {
    let _ = PairingClient::new()
        .end_comparison(endpoint, destination, transcript)
        .await;
}

/// The D2 re-check: the code is still unused and the account still holds the exact manifest
/// and governance frontier the approval captured. A failed read refuses, never passes.
fn approval_is_unchanged(
    app: &HubApp,
    transcript: &PairingPreAuthorizationTranscript,
    captured: &PairingApprovalAuthority,
    _after_confirmation: bool,
) -> bool {
    #[cfg(test)]
    if take_failed_authority_read_for_test(transcript.offer.session_id)
        || (_after_confirmation
            && take_failed_authority_read_after_confirmation_for_test(transcript.offer.session_id))
    {
        return false;
    }
    let code_unused = match app
        .pairing_approval()
        .offer_was_approved(transcript.challenge.requested_account_id, &transcript.offer)
    {
        Ok(approved) => !approved,
        Err(_) => return false,
    };
    if !code_unused {
        return false;
    }
    let Ok(current) =
        PairingApprovalAuthority::current(app, transcript.challenge.requested_account_id)
    else {
        return false;
    };
    current == *captured
}

/// Test-only: the next re-check of `session_id` sees an authority read that failed.
#[cfg(all(test, windows))]
pub(crate) fn fail_authority_read_for_test(session_id: PairingSessionId) {
    failed_authority_reads()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id);
}

/// Test-only: the next re-check after the joiner latched Confirmed sees a failed read.
#[cfg(all(test, windows))]
pub(crate) fn fail_authority_read_after_confirmation_for_test(session_id: PairingSessionId) {
    failed_authority_reads_after_confirmation()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id);
}

#[cfg(test)]
fn take_failed_authority_read_for_test(session_id: PairingSessionId) -> bool {
    failed_authority_reads()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&session_id)
}

#[cfg(test)]
fn take_failed_authority_read_after_confirmation_for_test(session_id: PairingSessionId) -> bool {
    failed_authority_reads_after_confirmation()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&session_id)
}

#[cfg(test)]
fn failed_authority_reads_after_confirmation()
-> &'static std::sync::Mutex<std::collections::BTreeSet<PairingSessionId>> {
    static FAILED: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeSet<PairingSessionId>>,
    > = std::sync::OnceLock::new();
    FAILED.get_or_init(|| std::sync::Mutex::new(std::collections::BTreeSet::new()))
}

#[cfg(test)]
fn failed_authority_reads()
-> &'static std::sync::Mutex<std::collections::BTreeSet<PairingSessionId>> {
    static FAILED: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeSet<PairingSessionId>>,
    > = std::sync::OnceLock::new();
    FAILED.get_or_init(|| std::sync::Mutex::new(std::collections::BTreeSet::new()))
}

/// Test-only: records that the approval behind `session_id` unlocked the root.
#[cfg(test)]
pub(crate) fn record_root_unlock_for_test(session_id: PairingSessionId) {
    root_unlocks_for_test()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(session_id);
}

/// Test-only: how many times the approval behind `session_id` unlocked the root.
#[cfg(all(test, windows))]
pub(crate) fn root_unlocks_recorded_for_test(session_id: PairingSessionId) -> usize {
    root_unlocks_for_test()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter(|recorded| **recorded == session_id)
        .count()
}

#[cfg(test)]
fn root_unlocks_for_test() -> &'static std::sync::Mutex<Vec<PairingSessionId>> {
    static UNLOCKS: std::sync::OnceLock<std::sync::Mutex<Vec<PairingSessionId>>> =
        std::sync::OnceLock::new();
    UNLOCKS.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

fn comparison_exchange_error(error: PairingClientError) -> PairingComparisonError {
    match error {
        PairingClientError::Timeout
        | PairingClientError::Frame(FrameIoError::ReadTimeout | FrameIoError::WriteTimeout) => {
            PairingComparisonError::TimedOut
        }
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
