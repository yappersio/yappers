//! Bounded source staging and fair own-send selection run entirely in the admitted disk lane.
use super::worker::CarrierError;
use super::*;
use crate::mailbox::{
    own_carrier::OwnCarrierComposer,
    send::{Hard, SendOpportunity, SendWork, next_work, work_state},
};
use hub_core::mailbox::{copy::InnerKind, storage_types::client_send::ClientSendRow};
use hub_crypto::DeviceKeyBundle;
use hub_store::{
    LocalIdentity,
    mailbox::{
        MailboxScanCursor,
        send_intent::{MAX_UNFROZEN_AGE_MS, SendKey},
    },
};

/// A fair sweep of both bounded indexes, retaining deferred work until the sweep ends.
#[derive(Clone, Default)]
pub(in crate::dm_history) struct Scan {
    pub(in crate::dm_history) source_after: u64,
    pub(in crate::dm_history) due_after: Option<MailboxScanCursor>,
    pub(in crate::dm_history) source_complete: bool,
    pub(in crate::dm_history) due_complete: bool,
    pub(in crate::dm_history) wake_at_ms: Option<u64>,
}
/// One bounded source/index selection, with an exact continuation.
pub(in crate::dm_history) struct Batch {
    pub(in crate::dm_history) key: Option<SendKey>,
    pub(in crate::dm_history) wake_at_ms: Option<u64>,
    pub(in crate::dm_history) scan: Scan,
}
/// Stages retained source work and selects one due own intent without network I/O.
pub(in crate::dm_history) fn select(
    app: &HubApp,
    device: &DeviceKeyBundle,
    identity: LocalIdentity,
    mut scan: Scan,
    now_ms: u64,
) -> Result<Batch, CarrierError> {
    if app
        .store()
        .local_identity()
        .map_err(hub_store::mailbox::MailboxError::from)?
        != Some(identity)
    {
        return Err(hub_store::mailbox::MailboxError::StateChanged.into());
    }
    let authority = own_authority(app, identity.account_id());
    if !scan.source_complete {
        stage(
            app,
            device,
            identity.account_id(),
            authority.as_deref(),
            &mut scan,
            now_ms,
        )?;
    }
    let key = if scan.due_complete {
        None
    } else {
        select_due(
            app,
            identity.account_id(),
            authority.as_deref(),
            &mut scan,
            now_ms,
        )?
    };
    let more = !scan.source_complete || !scan.due_complete;
    let wake_at_ms = if more { Some(now_ms) } else { scan.wake_at_ms };
    Ok(Batch {
        key,
        wake_at_ms,
        scan: if more { scan } else { Scan::default() },
    })
}

fn select_due(
    app: &HubApp,
    account: AccountId,
    authority: Option<&CurrentManifestAuthority>,
    scan: &mut Scan,
    now_ms: u64,
) -> Result<Option<SendKey>, CarrierError> {
    let page = app
        .store()
        .mailbox()
        .due_sends(account, u64::MAX, scan.due_after.as_ref(), 16)?;
    let mut key = None;
    let mut selected_after = None;
    for row in page.rows {
        if row.kind != InnerKind::OWN_HISTORY {
            continue;
        }
        match due(app, &row, authority, now_ms) {
            Ok(Some(at)) if at <= now_ms => {
                if key.is_none() {
                    key = Some(SendKey::of(&row));
                    selected_after = Some(hub_store::mailbox::send_intent::due_send_cursor(&row));
                } else {
                    scan.wake_at_ms = earlier(scan.wake_at_ms, now_ms);
                }
            }
            Ok(Some(at)) => scan.wake_at_ms = earlier(scan.wake_at_ms, at),
            Ok(None) => {}
            Err(error) => {
                tracing::debug!(?error, "one own-history row remains withheld");
                scan.wake_at_ms = earlier(scan.wake_at_ms, now_ms.saturating_add(30_000));
            }
        }
    }
    scan.due_after = selected_after.or(page.next);
    scan.due_complete = key.is_none() && !page.more;
    Ok(key)
}

fn stage(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    authority: Option<&CurrentManifestAuthority>,
    scan: &mut Scan,
    now_ms: u64,
) -> Result<(), CarrierError> {
    let intents = app
        .store()
        .message_archive()
        .carrier_intents(account, scan.source_after, 16)?;
    let mut next = None;
    let (log_id, _) = app.store().message_archive().history_log()?;
    for intent in &intents {
        let entry = app
            .store()
            .message_archive()
            .carrier_entry_at(intent, now_ms);
        // A read marker past this carrier clock is served clamped to it (DH-3); the
        // unclamped row decides when the marker can go out whole.
        if now_ms.saturating_sub(intent.created_at_ms) < MAX_UNFROZEN_AGE_MS
            && matches!(
                &entry,
                Ok(Some(hub_store::MessageArchiveHistoryEntry::Read { .. }))
            )
            && let Some(hub_store::MessageArchiveHistoryEntry::Read {
                through_created_at_ms,
                ..
            }) = app
                .store()
                .message_archive()
                .carrier_entry_at(intent, u64::MAX)?
            && through_created_at_ms
                > now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
        {
            next = earlier(
                next,
                through_created_at_ms.saturating_sub(hub_core::limits::ALLOWED_CLOCK_SKEW_MS),
            );
            continue;
        }
        let obsolete = now_ms.saturating_sub(intent.created_at_ms) >= MAX_UNFROZEN_AGE_MS
            || matches!(&entry, Ok(None));
        let siblings_complete = authority.is_some_and(|authority| {
            held_by_siblings(app, device, authority, log_id, intent.history_seq)
        });
        if obsolete || siblings_complete {
            app.store()
                .message_archive()
                .settle_carrier(&intent.subject, intent.revision)?;
            continue;
        }
        let result: hub_store::mailbox::MailboxResult<bool> = (|| {
            entry?;
            let composer = OwnCarrierComposer::new(app, device, &mut hub_crypto::OsEntropy)?;
            app.store()
                .mailbox()
                .stage_pending_own_history(device, intent, now_ms, &composer)
        })();
        match result {
            Ok(true) => {
                scan.due_after = None;
                scan.due_complete = false;
            }
            Ok(false) => next = earlier(next, now_ms.saturating_add(30_000)),
            Err(error) => {
                tracing::debug!(?error, "one deferred own source remains pending");
                next = earlier(next, now_ms.saturating_add(30_000));
            }
        }
    }
    scan.source_complete = intents.len() < 16;
    scan.source_after = if scan.source_complete {
        0
    } else {
        intents.last().map_or(0, |intent| intent.history_seq)
    };
    if let Some(at) = next {
        scan.wake_at_ms = earlier(scan.wake_at_ms, at);
    }
    Ok(())
}

fn held_by_siblings(
    app: &HubApp,
    device: &DeviceKeyBundle,
    authority: &CurrentManifestAuthority,
    log: hub_core::dm_history::DmHistoryLogId,
    sequence: u64,
) -> bool {
    let active = authority.manifest().id_body.active_devices.as_slice();
    active.iter().any(|entry| {
        entry.device_id == device.device_id() && entry.device_generation == device.generation()
    }) && active
        .iter()
        .filter(|entry| {
            entry.device_id != device.device_id() || entry.device_generation != device.generation()
        })
        .all(|entry| {
            app.dm_sibling_confirmations
                .confirmed(log, (entry.device_id, entry.device_generation))
                >= sequence
        })
}

fn due(
    app: &HubApp,
    row: &ClientSendRow,
    authority: Option<&CurrentManifestAuthority>,
    now_ms: u64,
) -> Result<Option<u64>, CarrierError> {
    if work_state(row)?.0 == Hard::Terminal {
        return Ok(None);
    }
    let Some(authority) = authority else {
        return Ok(Some(now_ms.saturating_add(30_000)));
    };
    let mut needed = false;
    for exact in row.targets.as_slice() {
        let target = exact.decode()?;
        needed |= authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|device| {
                device.device_id == target.device && device.device_generation == target.generation
            });
    }
    let (log, _) = app.store().message_archive().history_log()?;
    let all = !row.targets.is_empty()
        && row.targets.as_slice().iter().all(|target| {
            target.decode().is_ok_and(|target| {
                app.dm_sibling_confirmations
                    .confirmed(log, (target.device, target.generation))
                    >= row.source_revision
            })
        });
    if all || !needed {
        let canceled = crate::mailbox::send::cancel(row)?;
        app.store()
            .mailbox()
            .transition_send(SendKey::of(row), row.generation, &canceled)?;
        // Uncertain copies still require exact Status even after live possession is complete.
        if work_state(&canceled)?.0 == Hard::Terminal {
            return Ok(None);
        }
        return Ok(Some(canceled.due_at_ms));
    }
    let deadline = hub_store::mailbox::send_intent::send_deadline(row);
    if now_ms >= deadline {
        return Ok(Some(now_ms));
    }
    let actions = next_work(
        row,
        SendOpportunity {
            now_ms,
            live_link: false,
            live_started_at_ms: None,
            authority_ready: 3,
        },
    )?;
    Ok(actions
        .into_iter()
        .map(|work| match work {
            SendWork::WaitUntil(at) => at,
            SendWork::Put(_) => now_ms.max(row.created_at_ms.saturating_add(CARRIER_GRACE_MS)),
            _ => now_ms,
        })
        .min())
}
pub(super) fn earlier(current: Option<u64>, next: u64) -> Option<u64> {
    Some(current.map_or(next, |at| at.min(next)))
}
