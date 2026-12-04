//! Explicit fresh signup signs only the complete Describe on its actual pinned connection.
//! It retains no MRS, changes no local control and shares the original account opportunity.
use super::{InitialSetupError, InitialStore};
use crate::{
    HubApp,
    mailbox::fetch::{FetchError, FetchOpportunity},
};
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{
        error::WORK_REQUIRED, provisioning::SignupRequest, requests::Describe, work::WorkProof,
    },
    wire::Ed25519Signature,
};
use hub_crypto::{EntropySource, RootVaultSession};
use hub_net::{
    mailbox_catalog::ConfiguredMailbox,
    mailbox_probe::verify_description,
    protocols::mailbox::{ClientError, MailboxSession},
};

/// Submits one explicitly authorized root signup, returning independently verified admission.
/// The caller owns endpoint/privacy selection and account admission before dialing.
/// MS-4: a store asks work of a signup once its daily signups run low (or while it is busy);
/// a refusal for want of work fetches the store's offer, solves it off the async runtime and
/// signs up again once with the proof. Unsupported remains a typed failure.
#[allow(clippy::too_many_arguments)]
pub async fn signup_on_session(
    app: &HubApp,
    root: &RootVaultSession,
    configured: &ConfiguredMailbox,
    session: &MailboxSession,
    opportunity: &mut FetchOpportunity,
    turn: &mut SignupTurn,
    now_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<InitialStore, InitialSetupError> {
    if opportunity.account() != root.root().account_id()
        || !configured
            .endpoints()
            .iter()
            .any(|endpoint| endpoint.as_bytes() == session.binding().remote_endpoint())
    {
        return Err(InitialSetupError::Binding);
    }
    let store = configured.pin().store_id();
    let derived = root.mailbox_root(store)?;
    let mut signup = SignupRequest {
        allocation: derived.allocation(),
        recovery_key: derived.recovery_signing().public_key().into_bytes(),
        recovery_encryption_key: derived.recovery_encryption().public_key().into_bytes(),
        requested_plan: None,
        work: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    root.root()
        .bind_mailbox_signup(store, configured.pin().service_key(), &mut signup)?;
    let began = tokio::time::Instant::now();
    let first = turn
        .within(submit(
            root,
            &derived,
            configured,
            session,
            opportunity,
            &signup,
            now_ms,
            began,
            entropy,
        ))
        .await;
    let refused = match &first {
        Err(InitialSetupError::Fetch(error)) => refusal_code(error),
        _ => None,
    };
    if refused != Some(WORK_REQUIRED) {
        if let Some(code) = refused {
            tracing::info!(?store, ?code, "mailbox: signup refused");
        }
        return first;
    }
    let binding = hub_crypto::mailbox::signup_work_binding(&signup)?;
    let mut id = [0; 16];
    entropy.fill(&mut id)?;
    let reply = turn
        .within(async {
            opportunity
                .work_challenge(session, id, binding.challenge())
                .await
                .map_err(Box::new)
        })
        .await?;
    let offer = reply.offer.decode()?;
    tracing::info!(
        ?store,
        bits = offer.bits,
        "mailbox: signup asked for work; solving it"
    );
    let solving =
        (offer.bits > 0).then(|| app.begin_mailbox_signup(root.root().account_id(), offer.bits));
    let (solution, spent) = turn
        .solving(async {
            if offer.bits == 0 {
                return Ok([0; 16]);
            }
            Ok::<_, InitialSetupError>(
                hub_net::solve_request_work(
                    hub_crypto::work::mailbox_work_challenge(store, reply.offer.as_bytes()),
                    offer.bits,
                )
                .await?
                .ok_or(InitialSetupError::WorkUnsolved)?
                .nonce,
            )
        })
        .await;
    if let Some(solving) = solving {
        app.finish_mailbox_signup(solving);
    }
    opportunity.allow_solved_work(spent);
    let solution = solution.ok_or(InitialSetupError::WorkUnsolved)??;
    signup.work = Some(CanonicalBytes::from_value(&WorkProof {
        offer: reply.offer,
        solution,
        ext: Default::default(),
    })?);
    root.root()
        .bind_mailbox_signup(store, configured.pin().service_key(), &mut signup)?;
    let second = turn
        .within(submit(
            root,
            &derived,
            configured,
            session,
            opportunity,
            &signup,
            now_ms,
            began,
            entropy,
        ))
        .await;
    if let Err(InitialSetupError::Fetch(error)) = &second
        && let Some(code) = refusal_code(error)
    {
        tracing::info!(?store, ?code, "mailbox: signup with work refused");
    }
    second
}

/// Signs `signup` into a fresh Describe and returns the verified admission it earned.
#[expect(
    clippy::too_many_arguments,
    reason = "One signup attempt on the caller's pinned session, opportunity and clock."
)]
async fn submit(
    root: &RootVaultSession,
    derived: &hub_crypto::mailbox::MailboxRootSecrets,
    configured: &ConfiguredMailbox,
    session: &MailboxSession,
    opportunity: &mut FetchOpportunity,
    signup: &SignupRequest,
    now_ms: u64,
    began: tokio::time::Instant,
    entropy: &mut impl EntropySource,
) -> Result<InitialStore, InitialSetupError> {
    let mut id = [0; 16];
    entropy.fill(&mut id)?;
    let request = derived.recovery_signing().sign_signup_describe(
        Describe {
            signup: Some(CanonicalBytes::from_value(signup)?),
            ext: Default::default(),
        },
        session.binding().exporter(),
        &id,
    )?;
    let reply = opportunity.describe_request(session, id, &request).await?;
    let current =
        now_ms.saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
    let route = verify_description(configured.pin(), &reply, current)?;
    if route.endpoint() != *session.binding().remote_endpoint() {
        return Err(InitialSetupError::Binding);
    }
    let certificate = reply.certificate.ok_or(InitialSetupError::Binding)?;
    InitialStore::verified(root, &route, certificate, current)
}

/// The service's refusal code, when the store answered with one.
fn refusal_code(error: &FetchError) -> Option<hub_core::mailbox::error::ErrorCode> {
    match error {
        FetchError::Client(ClientError::Refused { code, .. }) => Some(*code),
        _ => None,
    }
}

/// One store's turn in a signup: its network steps end at the turn's deadline, while solving
/// the work the store asked moves that deadline by the time it took, as solving needs no
/// network. A 12-bit offer takes seconds on a desktop and many on a slow phone; a turn sized
/// for round trips alone would cut it off and throw the solved proof away.
pub struct SignupTurn {
    until: tokio::time::Instant,
}

impl SignupTurn {
    /// A turn whose network steps must end by `until`.
    #[must_use]
    pub const fn new(until: tokio::time::Instant) -> Self {
        Self { until }
    }

    /// When this turn's network steps must end (moved later by time spent solving work).
    #[must_use]
    pub const fn until(&self) -> tokio::time::Instant {
        self.until
    }

    /// Runs one network step of this turn, refused once the turn's deadline passed.
    pub async fn within<T, E: Into<InitialSetupError>>(
        &self,
        step: impl std::future::Future<Output = Result<T, E>>,
    ) -> Result<T, InitialSetupError> {
        tokio::time::timeout_at(self.until, step)
            .await
            .map_err(|_| InitialSetupError::from(Box::new(FetchError::Deadline)))?
            .map_err(Into::into)
    }

    /// Solves outside the turn's deadline, bounded only by an offer's lifetime, and moves the
    /// deadline by the time spent; `None` when the solve outlived the offer.
    pub async fn solving<T>(
        &mut self,
        solve: impl std::future::Future<Output = T>,
    ) -> (Option<T>, std::time::Duration) {
        let began = tokio::time::Instant::now();
        let solved = tokio::time::timeout(crate::mailbox::fetch::MAX_WORK_SOLVE_TIME, solve)
            .await
            .ok();
        let spent = began
            .elapsed()
            .min(crate::mailbox::fetch::MAX_WORK_SOLVE_TIME);
        self.until += spent;
        (solved, spent)
    }
}

#[cfg(test)]
mod tests {
    use super::SignupTurn;
    use std::time::Duration;

    /// A slow solve (injected as a sleep past the turn) is not cut off, and the network step
    /// after it still runs; the same step without the solve's time is refused.
    #[tokio::test(start_paused = true)]
    async fn a_slow_solve_moves_the_turn_and_is_not_cut_off() {
        let mut turn = SignupTurn::new(tokio::time::Instant::now() + Duration::from_millis(50));
        let (solved, spent) = turn
            .solving(async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                7_u8
            })
            .await;
        assert_eq!(solved, Some(7), "the slow solve finished");
        assert_eq!(spent, Duration::from_secs(30));
        let step = turn
            .within(async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                Ok::<_, super::InitialSetupError>(())
            })
            .await;
        assert!(
            step.is_ok(),
            "the signup after the solve still has its turn"
        );

        let unmoved = SignupTurn::new(tokio::time::Instant::now() + Duration::from_millis(50));
        let late = unmoved
            .within(async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Ok::<_, super::InitialSetupError>(())
            })
            .await;
        assert!(late.is_err(), "a network step past the turn is refused");
    }

    /// A solve longer than an offer lives is given up, and the turn moves by that bound only.
    #[tokio::test(start_paused = true)]
    async fn a_solve_past_the_offer_lifetime_is_given_up() {
        let mut turn = SignupTurn::new(tokio::time::Instant::now());
        let (solved, spent) = turn.solving(std::future::pending::<()>()).await;
        assert_eq!(solved, None);
        assert_eq!(spent, crate::mailbox::fetch::MAX_WORK_SOLVE_TIME);
    }
}
