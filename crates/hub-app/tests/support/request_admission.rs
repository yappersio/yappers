//! Integration requests use current R staging and the public bounded foreground admission owner.
//! No request receipt, packet identity, ticket or social acceptance is fabricated here.
#![cfg(test)]
use hub_app::{
    HubApp,
    mailbox::request_admission::{RequestAdmission, RequestAdmissionError, admit_verified_request},
};
use hub_core::{
    codec::CanonicalWireError, friend::FriendRequestBody, governance::GovernanceEnvelope,
};
use hub_crypto::DeviceKeyBundle;
use hub_store::mailbox::{MailboxError, requests::LiveRequestStage};
use std::sync::Arc;

/// Exact request verification/admission failure, preserving the production repository cause.
#[derive(Debug, thiserror::Error)]
pub(crate) enum RequestFixtureError {
    /// Actual store gate rejected the request or current source.
    #[error(transparent)]
    Repository(#[from] MailboxError),
    /// The current canonical body was malformed or unsupported.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// Supplied test governance could not establish complete signed sender authority.
    #[error("fixture sender authority is invalid")]
    Authority,
    /// The public foreground admission owner could not publish the node.
    #[error(transparent)]
    Admission(#[from] RequestAdmissionError),
    /// A new raw stage was not retained under its exact node identity.
    #[error("fixture raw request stage is missing")]
    MissingStage,
}

/// Hands verified transport data to the actual repository and foreground admission pipeline.
/// None denotes a retained semantic duplicate, without claiming a second admission.
pub(crate) async fn admit(
    app: Arc<HubApp>,
    device: &DeviceKeyBundle,
    body: &FriendRequestBody,
    operations: &[GovernanceEnvelope],
    now_ms: u64,
) -> Result<Option<RequestAdmission>, RequestFixtureError> {
    let request = body.request.decode()?;
    let account = request.recipient;
    let repo = app.store().mailbox();
    let stage = repo.prepare_live_request(account, device, &request, now_ms)?;
    let stage = repo.stage_live_request(stage, true)?;
    let node =
        hub_core::relationship_publication::derive_relationship_mailbox_request_id(&request)?;
    let Some(event) = repo.live_request_event(account, node)? else {
        return if stage == LiveRequestStage::Duplicate {
            Ok(None)
        } else {
            Err(RequestFixtureError::MissingStage)
        };
    };
    let latest =
        hub_viewbase::ValidatedMailboxAuthority::validate(request.sender, operations.to_vec())
            .map_err(|_| RequestFixtureError::Authority)?;
    let prepared = repo.prepare_live_control(&event, latest, now_ms, |_| {
        Some(hub_store::mailbox::test_support::owner_service().public_key())
    })?;
    repo.commit_live_control(prepared)?;
    Ok(Some(
        admit_verified_request(
            app,
            event,
            now_ms,
            hub_app::mailbox::fetch::FetchCoordinator::new(account)
                .begin()
                .map_err(|_| RequestFixtureError::MissingStage)?
                .lease(),
        )
        .await?,
    ))
}
