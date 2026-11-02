//! Attended later-store signup persists a target, never a partial ready roster.
use super::{
    initial_setup::{InitialSetupError, admit},
    resources::store_turn_deadline,
};
use crate::HubApp;
use hub_core::{
    bounded::BoundedVec,
    mailbox::{ids::StoreId, storage_types::client_enrollment::ClientPendingEnrollment},
};
use hub_crypto::{DeviceKeyBundle, RootVaultSession};
use hub_net::IrohEndpoint;
use tokio::time::Instant;
pub(in crate::mailbox) mod complete;
mod runtime;
pub use complete::complete_store_enrollment;
pub(crate) use runtime::resume_foreground;

/// Begins/resumes one explicitly configured later-store target with an unlocked account root.
/// Existing MRS, rosters, discovery and delivery stay usable while any current device is missing.
pub async fn begin_store_enrollment(
    app: &HubApp,
    root: &RootVaultSession,
    endpoint: &IrohEndpoint,
    device: &DeviceKeyBundle,
    store: StoreId,
    now_ms: u64,
) -> Result<ClientPendingEnrollment, InitialSetupError> {
    let identity = app
        .store()
        .local_identity()
        .map_err(hub_store::mailbox::MailboxError::from)?
        .ok_or(InitialSetupError::Binding)?;
    let account = identity.account_id();
    if root.root().account_id() != account
        || identity.device_id() != device.device_id()
        || identity.device_generation() != device.generation()
        || identity.iroh_endpoint_id().as_bytes() != endpoint.id().as_bytes()
        || app
            .store()
            .mailbox()
            .current_control_image(account)?
            .is_none()
    {
        return Err(InitialSetupError::Binding);
    }
    app.store()
        .mailbox()
        .check_store_enrollment_limit(account, store)?;
    let catalog = app.mailbox_catalog()?;
    app.store()
        .mailbox()
        .cleanup_store_enrollments(account, |store| catalog.pin(store).is_some())?;
    let configured = catalog
        .stores()
        .find(|source| source.pin().store_id() == store)
        .ok_or(InitialSetupError::Binding)?;
    let resources = app.mailbox_resources.get(account)?;
    let mut opportunity = resources.fetch.begin_wait().await?;
    let deadline = store_turn_deadline(opportunity.deadline(), 1)?;
    let admitted = admit(
        root,
        endpoint,
        configured,
        &resources.client,
        &mut opportunity,
        now_ms,
        Instant::now(),
        deadline,
    )
    .await?;
    let pending = stage_admission(app, device, &admitted)?;
    app.signal_mailbox_work(account);
    app.wake_account_sync_from_sibling(account);
    Ok(pending)
}

pub(in crate::mailbox) fn stage_admission(
    app: &HubApp,
    device: &DeviceKeyBundle,
    admitted: &super::initial_setup::InitialStore,
) -> Result<ClientPendingEnrollment, InitialSetupError> {
    let account = app
        .store()
        .local_identity()
        .map_err(hub_store::mailbox::MailboxError::from)?
        .ok_or(InitialSetupError::Binding)?
        .account_id();
    let store = admitted.pin.store_id();
    let own = device
        .mailbox_enrollment_signer()
        .propose(account, &admitted.certificate.decode()?)?;
    let pending = ClientPendingEnrollment {
        account,
        store,
        certificate: admitted.certificate.clone(),
        descriptor: admitted.descriptor.clone(),
        introduction: admitted.introduction.clone(),
        missing: BoundedVec::new(Vec::new())?,
        ext: Default::default(),
    };
    app.store().mailbox().begin_store_enrollment(pending, own)?;
    Ok(app
        .store()
        .mailbox()
        .store_enrollment_readiness(account, store)?)
}
