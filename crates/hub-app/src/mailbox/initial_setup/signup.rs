//! Explicit fresh signup signs only the complete Describe on its actual pinned connection.
//! It retains no MRS, changes no local control and shares the original account opportunity.
use super::{InitialSetupError, InitialStore};
use crate::mailbox::fetch::{FetchError, FetchOpportunity};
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
pub async fn signup_on_session(
    root: &RootVaultSession,
    configured: &ConfiguredMailbox,
    session: &MailboxSession,
    opportunity: &mut FetchOpportunity,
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
    let first = submit(
        root,
        &derived,
        configured,
        session,
        opportunity,
        &signup,
        now_ms,
        began,
        entropy,
    )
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
    let reply = opportunity
        .work_challenge(session, id, binding.challenge())
        .await
        .map_err(Box::new)?;
    let offer = reply.offer.decode()?;
    tracing::info!(
        ?store,
        bits = offer.bits,
        "mailbox: signup asked for work; solving it"
    );
    let solving = tokio::time::Instant::now();
    let solution = if offer.bits == 0 {
        [0; 16]
    } else {
        hub_net::solve_request_work(
            hub_crypto::work::mailbox_work_challenge(store, reply.offer.as_bytes()),
            offer.bits,
        )
        .await?
        .ok_or(InitialSetupError::WorkUnsolved)?
        .nonce
    };
    opportunity.allow_solved_work(solving.elapsed());
    signup.work = Some(CanonicalBytes::from_value(&WorkProof {
        offer: reply.offer,
        solution,
        ext: Default::default(),
    })?);
    root.root()
        .bind_mailbox_signup(store, configured.pin().service_key(), &mut signup)?;
    let second = submit(
        root,
        &derived,
        configured,
        session,
        opportunity,
        &signup,
        now_ms,
        began,
        entropy,
    )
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
