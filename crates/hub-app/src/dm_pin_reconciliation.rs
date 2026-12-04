//! Event-driven DM file cleanup reads only hashes queued by archive or outbox transitions.
//! Full pin reconciliation is a separate persisted, paged repair pass.
use crate::HubApp;
use hub_core::ids::AccountId;
use hub_crypto::DeviceKeyBundle;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reconciled {
    pub(crate) removed: usize,
    pub(crate) pending: bool,
    pub(crate) more: bool,
}

/// How many incoming DMs whose files went one pass sweeps the received-sticker marks of.
const STICKER_SWEEP_PAGE: usize = 64;

/// One cleanup pass. `startup` is the maintenance's first pass, the only one that reads every
/// received-sticker mark; every other pass reads the marks of the incoming DMs whose archived
/// files went since the last one, by delivery.
pub(crate) fn reconcile(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    now_ms: u64,
    startup: bool,
) -> Result<Reconciled, ()> {
    let current = app.current_manifest_authority(account).map_err(|_| ())?;
    if !current
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == device.device_id()
                && entry.device_generation == device.generation()
                && entry.signing_public_key == device.signing_key().public_key()
                && entry.encryption_public_key == device.encryption_key().public_key()
        })
    {
        return Err(());
    }
    let Some(result) = app.content_lifecycle.when_idle(|| {
        app.store()
            .content_pins()
            .reconcile_dm_cleanup(account, now_ms)
    }) else {
        return Ok(Reconciled {
            pending: true,
            ..Default::default()
        });
    };
    let report = result.map_err(|_| ())?;
    // Received stickers whose messages went (expired, deleted, cleared) leave no plaintext.
    let mut more = report.more;
    match app
        .store()
        .content_pins()
        .take_removed_incoming_dm_deliveries(account, STICKER_SWEEP_PAGE)
    {
        Ok((deliveries, left)) => {
            more |= left;
            let sweep = if startup {
                crate::sticker_store::ReceivedStickerSweep::Every
            } else {
                crate::sticker_store::ReceivedStickerSweep::Deliveries(&deliveries)
            };
            if let Err(error) = crate::sticker_store::sweep_received_stickers(app, account, sweep) {
                tracing::warn!(?error, "received sticker marks could not be swept");
            }
        }
        Err(error) => tracing::warn!(?error, "removed incoming DMs could not be read"),
    }
    // Close the registration race: a source that settled before it was registered wakes this
    // queue now. Only sources of this batch's affected hashes are checked.
    for delivery in report.waiting {
        if app
            .store()
            .outbox()
            .status(delivery)
            .map_err(|_| ())?
            .is_none_or(|status| status.state != hub_store::OutboxState::Pending)
        {
            app.dm_delivery_settled(delivery);
        }
    }
    Ok(Reconciled {
        removed: report.removed,
        pending: report.pending,
        more,
    })
}

/// A repair turn is independent of ordinary deletion notifications.
pub(crate) fn repair_page(app: &HubApp, account: AccountId) -> Result<bool, ()> {
    app.store()
        .content_pins()
        .repair_dm_file_index_page(account)
        .map_err(|_| ())
}

pub(crate) fn maybe_reconcile(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    now_ms: u64,
    force: bool,
    startup: bool,
) -> Result<Reconciled, ()> {
    use std::sync::atomic::Ordering;
    let requested = app.dm_pin_cleanup_requested.swap(false, Ordering::AcqRel);
    if !force && !requested {
        return Ok(Reconciled::default());
    }
    let result = reconcile(app, device, account, now_ms, startup);
    if result.is_err() {
        app.dm_pin_cleanup_requested.store(true, Ordering::Release);
    }
    result
}
