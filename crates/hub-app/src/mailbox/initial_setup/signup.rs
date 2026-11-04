//! Explicit fresh signup signs only the complete Describe on its actual pinned connection.
//! It retains no MRS, changes no local control and shares the original account opportunity.
use super::{InitialSetupError, InitialStore};
use crate::mailbox::fetch::FetchOpportunity;
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{provisioning::SignupRequest, requests::Describe, work::WorkProof},
    wire::Ed25519Signature,
};
use hub_crypto::{EntropySource, RootVaultSession};
use hub_net::{
    mailbox_catalog::ConfiguredMailbox, mailbox_probe::verify_description,
    protocols::mailbox::MailboxSession,
};

/// Submits one explicitly authorized root signup, returning independently verified admission.
/// The caller owns endpoint/privacy selection and account admission before dialing.
/// WorkRequired/Unsupported remain typed failures; no solver or plan change starts here.
pub async fn signup_on_session(
    root: &RootVaultSession,
    configured: &ConfiguredMailbox,
    session: &MailboxSession,
    opportunity: &mut FetchOpportunity,
    work: Option<&WorkProof>,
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
    let derived = root.mailbox_root(configured.pin().store_id())?;
    let mut id = [0; 16];
    entropy.fill(&mut id)?;
    let mut signup = SignupRequest {
        allocation: derived.allocation(),
        recovery_key: derived.recovery_signing().public_key().into_bytes(),
        recovery_encryption_key: derived.recovery_encryption().public_key().into_bytes(),
        requested_plan: None,
        work: work.map(CanonicalBytes::from_value).transpose()?,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    root.root().bind_mailbox_signup(
        configured.pin().store_id(),
        configured.pin().service_key(),
        &mut signup,
    )?;
    let request = derived.recovery_signing().sign_signup_describe(
        Describe {
            signup: Some(CanonicalBytes::from_value(&signup)?),
            ext: Default::default(),
        },
        session.binding().exporter(),
        &id,
    )?;
    let began = tokio::time::Instant::now();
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
