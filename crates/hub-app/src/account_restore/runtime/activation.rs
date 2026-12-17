//! Activates the locally selected restore on the existing device endpoint, then
//! transfers Ready through the journal owner. No source creates activation authority.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
#[cfg(test)]
use crate::account_restore_tests::WindowBoundary;

/// Runs one existing owner attempt, including words gathering when identity is absent.
pub(super) async fn attempt(input: Attempt<'_>) -> Result<(), Reason> {
    let Attempt {
        app,
        keys,
        status,
        mode,
        owner,
        cancel,
        sender,
        transport,
        router,
        listened,
    } = input;
    if app
        .store()
        .local_identity()
        .map_err(|_| Reason::ActivationFailed)?
        .is_none()
    {
        words::restore(Attempt {
            app,
            keys,
            status,
            mode,
            owner,
            cancel,
            sender,
            transport,
            router,
            listened,
        })
        .await?;
    }
    if !owned(app, owner, cancel) {
        return Err(Reason::ActivationFailed);
    }
    let identity = app
        .activate_local_account()
        .map_err(|_| Reason::ActivationFailed)?
        .ok_or(Reason::ActivationFailed)?;
    if status.phase != Phase::Activating || !status.retrying {
        set_phase(app, owner, cancel, sender, status, Phase::Activating)?;
    }
    if identity.account_id() != status.account_id
        || identity.device_id() != status.device_id
        || identity.device_generation() != status.device_generation
        || identity.iroh_endpoint_id() != status.endpoint_id
    {
        return Err(Reason::InvalidHistory);
    }
    let vault = keys
        .device
        .duplicate()
        .map_err(|_| Reason::ActivationFailed)?;
    let unlocked = crate::local_device::validate_unlocked(identity, vault)
        .map_err(|_| Reason::ActivationFailed)?;
    let node = unlocked
        .bind(mode)
        .await
        .map_err(|_| Reason::ActivationFailed)?;
    *transport.lock().unwrap_or_else(PoisonError::into_inner) = Some(node.endpoint().clone());
    let result = async {
        if app
            .store()
            .mailbox()
            .current_control_image(identity.account_id())
            .map_err(|_| Reason::InvalidHistory)?
            .is_none()
        {
            crate::account_restore::root_reconcile::refresh_initialized_history(
                app,
                keys,
                identity,
                node.endpoint(),
                owner,
                cancel,
            )
            .await?;
        }
        {
            let _guard = app
                .account_restore
                .cancel
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !owned(app, owner, cancel) {
                return Err(Reason::ActivationFailed);
            }
            crate::account_restore::root_reconcile::slot::admit(
                app,
                &keys.root,
                keys.device.device(),
            )
            .map_err(|_| Reason::ActivationFailed)?;
        }
        let prepared = node
            .prepare_local_hub_card(app, unix_now_ms_saturating())
            .map_err(|_| Reason::ActivationFailed)?;
        if let Err(error) = crate::account_restore::mailbox::publish_ready(
            app,
            node.endpoint(),
            identity,
            &node.shared_signing_device(),
            &prepared,
            unix_now_ms_saturating(),
        )
        .await
        {
            if error.authority_refresh_required() {
                crate::account_restore::root_reconcile::refresh_initialized_history(
                    app,
                    keys,
                    identity,
                    node.endpoint(),
                    owner,
                    cancel,
                )
                .await?;
            }
            return Err(Reason::MailboxUnavailable);
        }
        crate::account_restore::mailbox::fetch_ready(
            app,
            node.endpoint(),
            status.account_id,
            node.shared_signing_device(),
        )
        .await?;
        if !owned(app, owner, cancel) {
            return Err(Reason::ActivationFailed);
        }
        let pending = app
            .store()
            .pending_restore_material()
            .map_err(|_| Reason::ActivationFailed)?
            .ok_or(Reason::ActivationFailed)?;
        let unlocked =
            if pending.device_vault().protector_kind() == VaultProtectorKind::PasswordArgon2id {
                Some(
                    crate::local_device::validate_unlocked(
                        identity,
                        keys.device
                            .duplicate()
                            .map_err(|_| Reason::ActivationFailed)?,
                    )
                    .map_err(|_| Reason::ActivationFailed)?,
                )
            } else {
                None
            };
        // RS-7: the search window must be durable before Ready commits.
        let ready = with_owned(app, owner, cancel, || {
            if app
                .require_restore_backup_search_window(
                    #[cfg(test)]
                    WindowBoundary::TemporaryReady,
                )
                .is_err()
            {
                return Ok(None);
            }
            let ready = app
                .store()
                .complete_account_restore(status.attempt_generation)?;
            if let Some(unlocked) = unlocked {
                app.replace_app_password_open(Some(unlocked));
            }
            Ok(Some(ready))
        })?;
        // Desktop uses this existing incomplete signal to join the temporary owner and
        // revalidate local access. The normal account service will retry the window.
        *status = ready.ok_or_else(|| {
            tracing::info!("restore: backup search window deferred to the account service");
            Reason::MailboxUnavailable
        })?;
        Ok(())
    }
    .await;
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    transport
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if result.is_ok() && owned(app, owner, cancel) {
        publish(app, sender, status.clone(), owner, cancel);
    }
    result
}
