//! The existing foreground account owner resumes attended targets; no root or service seed enters DeviceSync.
use super::*;
use hub_core::ids::AccountId;
use hub_crypto::VaultRecordKind;
use hub_store::{LocalIdentityKind, VaultKey};
use std::sync::Arc;

pub(crate) async fn resume_foreground(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    account: AccountId,
    device: &Arc<DeviceKeyBundle>,
) -> Result<(), InitialSetupError> {
    if !app
        .mailbox_foreground
        .load(std::sync::atomic::Ordering::Acquire)
    {
        return Ok(());
    }
    let identity = app
        .store()
        .local_identity()
        .map_err(hub_store::mailbox::MailboxError::from)?
        .ok_or(InitialSetupError::Binding)?;
    if identity.account_id() != account {
        return Ok(());
    }
    if identity.kind() == LocalIdentityKind::Paired {
        crate::mailbox::pairing::setup::installed_slots(app, account, Arc::clone(device), endpoint)
            .await?;
        return Ok(());
    }
    if identity.kind() != LocalIdentityKind::Root {
        return Ok(());
    }
    let initial = app
        .store()
        .mailbox()
        .current_control_image(account)?
        .is_none();
    if initial {
        if app
            .store()
            .mailbox()
            .initial_setup(account)?
            .is_none_or(|intent| intent.completed)
        {
            return Ok(());
        }
    } else {
        let pending = app.store().mailbox().pending_store_enrollments(account)?;
        if !pending.is_empty() {
            let mut ready = false;
            for row in &pending {
                ready |= app
                    .store()
                    .mailbox()
                    .store_enrollment_readiness(account, row.store)?
                    .missing
                    .is_empty();
            }
            if !ready {
                return Ok(());
            }
        } else if next_target(app, account)?.is_none()
            && !super::super::switching::first_update_check_needed(
                app,
                account,
                device,
                hub_core::time::unix_now_ms_saturating(),
            )?
        {
            return Ok(());
        }
    }
    let root = match app.app_password_open_root(account) {
        Ok(Some(root)) => root,
        Ok(None) => {
            // A password-sealed root that nobody opened waits for a root
            // operation; this foreground mailbox pass never prompts.
            let key = VaultKey::new(account, VaultRecordKind::Root);
            let password_sealed = app.store().vault().load(key).is_ok_and(|sealed| {
                sealed.protector_kind() == hub_crypto::VaultProtectorKind::PasswordArgon2id
            });
            if password_sealed {
                return Ok(());
            }
            match app.store().vault().unlock_root_platform_user(key).await {
                Ok(root) => root,
                Err(_) => return Ok(()),
            }
        }
        Err(_) => return Ok(()),
    };
    if initial {
        return crate::mailbox::initial_setup::initialize_current(
            app,
            &root,
            identity,
            endpoint,
            device,
            hub_core::time::unix_now_ms_saturating(),
        )
        .await;
    }
    reconcile_with_root(
        app,
        &root,
        endpoint,
        device,
        hub_core::time::unix_now_ms_saturating(),
    )
    .await
}

async fn reconcile_with_root(
    app: &HubApp,
    root: &RootVaultSession,
    endpoint: &IrohEndpoint,
    device: &DeviceKeyBundle,
    now_ms: u64,
) -> Result<(), InitialSetupError> {
    let account = root.root().account_id();
    if !app
        .mailbox_foreground
        .load(std::sync::atomic::Ordering::Acquire)
    {
        return Ok(());
    }
    let providers = app.mailbox_providers()?;
    let owner = app
        .store()
        .mailbox()
        .current_control_image(account)?
        .ok_or(InitialSetupError::Binding)?;
    let current = owner
        .row()
        .own_authority
        .decode()?
        .routes
        .as_slice()
        .iter()
        .map(|route| route.decode()?.store.decode().map(|intro| intro.store_id))
        .collect::<Result<Vec<_>, _>>()?;
    let catalog = app.mailbox_catalog()?;
    let finishing_initial = owner.row().authority_epoch == 1
        && current.iter().all(|store| providers.contains(store))
        && owner.row().ext.initial_selection
            == Some(super::super::switching::selection_fingerprint(
                &catalog, &providers,
            ));
    let confirmed = providers.iter().all(|store| {
        app.store()
            .mailbox()
            .mailbox_check(account, *store)
            .ok()
            .flatten()
            .is_some_and(|check| {
                check.confirmed && check.source_generation == owner.row().authority_epoch
            })
    });
    if current != providers && (!finishing_initial || confirmed) {
        return super::super::switching::resume(app, root, endpoint, device, now_ms).await;
    }
    super::super::switching::refresh_before_first_update(app, root, endpoint, device, now_ms)
        .await?;
    app.store()
        .mailbox()
        .cleanup_store_enrollments(account, |store| providers.contains(&store))?;
    let mut pending = app.store().mailbox().pending_store_enrollments(account)?;
    if pending.is_empty()
        && let Some(store) = next_target(app, account)?
    {
        begin_store_enrollment(app, root, endpoint, device, store, now_ms).await?;
        pending = app.store().mailbox().pending_store_enrollments(account)?;
    }
    for row in pending {
        if !app
            .mailbox_foreground
            .load(std::sync::atomic::Ordering::Acquire)
        {
            break;
        }
        if !app
            .store()
            .mailbox()
            .store_enrollment_readiness(account, row.store)?
            .missing
            .is_empty()
        {
            continue;
        }
        if row.descriptor.decode()?.expires_at <= now_ms {
            begin_store_enrollment(app, root, endpoint, device, row.store, now_ms).await?;
        }
        complete_store_enrollment(app, root, row.store, now_ms)?;
    }
    Ok(())
}
fn next_target(app: &HubApp, account: AccountId) -> Result<Option<StoreId>, InitialSetupError> {
    let catalog = app.mailbox_catalog()?;
    let providers = app.mailbox_providers()?;
    if let Some(row) = app
        .store()
        .mailbox()
        .enrollment_proposals(account)?
        .into_iter()
        .find(|row| catalog.pin(row.store).is_some() && providers.contains(&row.store))
    {
        return Ok(Some(row.store));
    }
    let owner = app
        .store()
        .mailbox()
        .current_control_image(account)?
        .ok_or(InitialSetupError::Binding)?;
    let routes = owner.row().own_authority.decode()?.routes;
    let current = routes
        .as_slice()
        .iter()
        .map(|route| route.decode().and_then(|route| route.store.decode()))
        .collect::<Result<Vec<_>, _>>()?;
    let missing = providers
        .iter()
        .copied()
        .find(|store| !current.iter().any(|intro| intro.store_id == *store));
    Ok(missing.or(if current.len() != providers.len() {
        providers.first().copied()
    } else {
        None
    }))
}
