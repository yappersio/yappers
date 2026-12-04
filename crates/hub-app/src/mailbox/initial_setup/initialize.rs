//! Creation intent alone permits the first MRS; ordinary startup never reconstructs permission.
//! Signup shares one original account opportunity; verified state commits before any Allocate.
use super::*;
use crate::{
    HubApp, LocalDeviceNode,
    mailbox::{fetch::FetchError, resources::store_turn_deadline},
};
use hub_net::{IrohEndpoint, IrohEndpointAddr, mailbox_catalog::ConfiguredMailbox};
use tokio::time::Instant;
#[cfg(test)]
mod tests;

/// Admits a newly created account through its configured services and atomically installs setup.
/// Requires the durable unused creation intent and the account's unlocked root.
/// Existing accounts, restored accounts and repeated initialization are refused without reset.
pub async fn initialize(
    app: &HubApp,
    root: &RootVaultSession,
    node: &LocalDeviceNode,
    now_ms: u64,
) -> Result<(), InitialSetupError> {
    initialize_current(
        app,
        root,
        node.identity(),
        node.endpoint(),
        node.signing_device(),
        now_ms,
    )
    .await
}
pub(in crate::mailbox) async fn initialize_current(
    app: &HubApp,
    root: &RootVaultSession,
    identity: hub_store::LocalIdentity,
    endpoint: &IrohEndpoint,
    device: &DeviceKeyBundle,
    now_ms: u64,
) -> Result<(), InitialSetupError> {
    if app
        .store()
        .local_identity()
        .map_err(hub_store::mailbox::MailboxError::from)?
        != Some(identity)
        || endpoint.id().as_bytes() != identity.iroh_endpoint_id().as_bytes()
    {
        return Err(InitialSetupError::Binding);
    }
    let pending = app
        .store()
        .mailbox()
        .initial_setup(identity.account_id())?
        .filter(|intent| {
            !intent.completed
                && intent.device == identity.device_id()
                && intent.generation == identity.device_generation()
        })
        .ok_or(InitialSetupError::Binding)?;
    let current = app
        .current_manifest_authority(identity.account_id())
        .map_err(|_| InitialSetupError::Binding)?;
    if !current
        .operations()
        .iter()
        .any(|op| op.unsigned.governance_op_id.into_bytes() == pending.authorization)
    {
        return Err(InitialSetupError::Binding);
    }
    initialize_authorized(app, root, identity, endpoint, device, now_ms).await
}

async fn initialize_authorized(
    app: &HubApp,
    root: &RootVaultSession,
    identity: hub_store::LocalIdentity,
    endpoint: &IrohEndpoint,
    device: &DeviceKeyBundle,
    now_ms: u64,
) -> Result<(), InitialSetupError> {
    let account = identity.account_id();
    if root.root().account_id() != account
        || app
            .store()
            .mailbox()
            .current_control_image(account)?
            .is_some()
    {
        return Err(InitialSetupError::Binding);
    }
    let authority = ValidatedMailboxAuthority::validate(
        account,
        app.current_manifest_authority(account)
            .map_err(|_| InitialSetupError::Binding)?
            .operations()
            .to_vec(),
    )
    .map_err(|_| InitialSetupError::Binding)?;
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_authority(account, authority.clone())?;
    app.store().mailbox().install_control_authority(prepared)?;
    let catalog = app.mailbox_catalog()?;
    let providers = app.mailbox_providers()?;
    let selected = providers
        .iter()
        .filter_map(|store| catalog.get(*store))
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return Err(InitialSetupError::Binding);
    }
    let resources = app.mailbox_resources.get(account)?;
    let mut opportunity = resources.fetch.begin_wait().await?;
    let began = Instant::now();
    let mut admitted = Vec::new();
    let pending = app.store().mailbox().pending_store_enrollments(account)?;
    let admission_end = store_turn_deadline(opportunity.deadline(), 2)?;
    for (index, configured) in selected.iter().enumerate() {
        if let Some(row) = pending
            .iter()
            .find(|row| row.store == configured.pin().store_id())
            && let Ok(store) = InitialStore::from_pending(root, configured.pin(), row, now_ms)
        {
            admitted.push(store);
            continue;
        }
        let deadline = store_turn_deadline(admission_end, selected.len() - index)?;
        if let Ok(store) = admit(
            app,
            root,
            endpoint,
            configured,
            &resources.client,
            &mut opportunity,
            now_ms,
            began,
            deadline,
        )
        .await
        {
            admitted.push(store);
        }
    }
    if admitted.is_empty() {
        return Err(FetchError::Deadline.into());
    }
    if Instant::now() >= opportunity.deadline() {
        return Err(FetchError::Deadline.into());
    }
    for store in &admitted {
        super::super::enrollment::stage_admission(app, device, store)?;
    }
    app.wake_account_sync_from_sibling(account);
    let proposals = app
        .store()
        .mailbox()
        .enrollment_proposals(account)?
        .into_iter()
        .flat_map(|row| row.proposals.into_inner())
        .map(|value| value.decode())
        .collect::<Result<Vec<_>, _>>()?;
    let mut state = compose_initial_state(
        root,
        device,
        &authority,
        &admitted,
        &proposals,
        &mut hub_crypto::OsEntropy,
    )?;
    state.ext.initial_selection = Some(crate::mailbox::switching::selection_fingerprint(
        &catalog, &providers,
    ));
    let prepared_authority = app
        .store()
        .mailbox()
        .prepare_control_authority(account, authority)?;
    let prepared_image = app
        .store()
        .mailbox()
        .prepare_control_image(account, state, |store| {
            catalog.pin(store).map(|pin| pin.service_key())
        })?;
    app.store()
        .install_pairing_mailbox(prepared_authority, Some(prepared_image))?;
    app.notify_account_state_changed(account);
    app.signal_mailbox_work(account);
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "Signup shares the configured pin, existing endpoint/client and original account deadline."
)]
pub(in crate::mailbox) async fn admit(
    app: &HubApp,
    root: &RootVaultSession,
    endpoint: &IrohEndpoint,
    configured: &ConfiguredMailbox,
    client: &hub_net::protocols::mailbox::MailboxClient,
    opportunity: &mut crate::mailbox::fetch::FetchOpportunity,
    now_ms: u64,
    began: Instant,
    deadline: Instant,
) -> Result<InitialStore, InitialSetupError> {
    let mut last = None;
    for (index, candidate) in configured.endpoints().iter().enumerate() {
        let until = store_turn_deadline(deadline, configured.endpoints().len() - index)?;
        let mut destination = IrohEndpointAddr::new(*candidate);
        for relay in configured.trusted_relays() {
            destination = destination.with_relay_url(relay.clone());
        }
        let _trust = hub_net::trust_relays_for_attempt(
            endpoint.id(),
            *candidate,
            configured.trusted_relays().iter().cloned(),
        );
        // A store's turn bounds its round trips; work its signup must solve moves the turn
        // (`SignupTurn`), so a slow device is not cut off mid-solve and its proof not lost.
        let mut turn = super::SignupTurn::new(until);
        let result = loop {
            let attempt = async {
                let session = turn
                    .within(async {
                        client
                            .connect(endpoint, destination.clone())
                            .await
                            .map_err(|error| Box::new(FetchError::from(error)))
                    })
                    .await?;
                signup_on_session(
                    app,
                    root,
                    configured,
                    &session,
                    opportunity,
                    &mut turn,
                    now_ms.saturating_add(began.elapsed().as_millis() as u64),
                    &mut hub_crypto::OsEntropy,
                )
                .await
            }
            .await;
            // A store that is busy right now (RETRY_LATER: e.g. another stranger signup from
            // this network is in flight) is asked again after the wait it named, within this
            // store's turn, so a fresh install is not left pending for the next setup pass.
            match busy_retry_after(&attempt) {
                Some(wait) if Instant::now() + wait < turn.until() => {
                    tracing::info!(
                        store = ?configured.pin().store_id(),
                        wait_ms = wait.as_millis() as u64,
                        "mailbox: store busy at signup; asking again"
                    );
                    tokio::time::sleep(wait).await;
                }
                _ => break attempt,
            }
        };
        match result {
            Ok(admitted) => {
                tracing::info!(store = ?configured.pin().store_id(), "mailbox: signed up with a store");
                return Ok(admitted);
            }
            Err(error) => {
                tracing::info!(store = ?configured.pin().store_id(), %error, "mailbox: signup failed");
                last = Some(error);
            }
        }
        if Instant::now() >= deadline {
            break;
        }
    }
    Err(last.unwrap_or_else(|| FetchError::Deadline.into()))
}

/// How long to wait before asking a store again after it answered a signup with RETRY_LATER:
/// the wait it named, at least [`SIGNUP_BUSY_MIN_WAIT`] and at most [`SIGNUP_BUSY_MAX_WAIT`].
/// Any other outcome is final for this store's turn.
fn busy_retry_after<T>(result: &Result<T, InitialSetupError>) -> Option<std::time::Duration> {
    let Err(InitialSetupError::Fetch(error)) = result else {
        return None;
    };
    let FetchError::Client(hub_net::protocols::mailbox::ClientError::Refused {
        code,
        retry_after_ms,
        ..
    }) = error.as_ref()
    else {
        return None;
    };
    (*code == hub_core::mailbox::error::ErrorCode::RETRY_LATER).then(|| {
        std::time::Duration::from_millis(u64::from(*retry_after_ms))
            .clamp(SIGNUP_BUSY_MIN_WAIT, SIGNUP_BUSY_MAX_WAIT)
    })
}

/// The shortest wait before asking a busy store again.
const SIGNUP_BUSY_MIN_WAIT: std::time::Duration = std::time::Duration::from_millis(250);
/// The longest wait a busy store's answer can ask of one signup turn.
const SIGNUP_BUSY_MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
