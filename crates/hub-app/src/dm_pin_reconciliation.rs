//! Releases DM file pins no DM references any more: archived DMs from the store's file audience
//! index (R-FRIEND-3), pending ones from the outbox's sealed payloads. Archived DMs never expire
//! (R-STORE-1); only removing them releases their files.
use crate::HubApp;
use hub_core::{
    codec::decode_canonical_body,
    direct_message::{DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DirectMessageAttachments},
    ids::AccountId,
};
use hub_crypto::{
    DeviceKeyBundle, LocalMessageDirection, SealedOutboxPayload, open_outbox_payload,
};
use hub_store::ContentPinReason;
use std::collections::BTreeSet;

/// What one reconciliation did: the pins it released, and whether a source it needs was not
/// settled yet (the index backfill, a pending DM it cannot read, a concurrent change), so its
/// runtime tries again later (code review app-sync-dm #11).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reconciled {
    pub(crate) removed: usize,
    pub(crate) pending: bool,
}

const PENDING: Reconciled = Reconciled {
    removed: 0,
    pending: true,
};

/// The most pending outbox rows one pass reads; past it every pin is kept and the pass waits.
const MAX_PENDING_SCAN: usize = 10_000;

pub(crate) fn reconcile(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    now_ms: u64,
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
    // The DMs archived before the file audience index existed are not indexed yet: never
    // guess a file is orphaned until they are.
    if app
        .store()
        .message_archive()
        .attachment_index_backfill()
        .map_err(|_| ())?
        .is_some()
    {
        return Ok(PENDING);
    }
    let before = app
        .store()
        .content_pins()
        .dm_source_fingerprint(account)
        .map_err(|_| ())?;
    let mut outgoing = BTreeSet::new();
    // The pending file DMs: settling one requests the next pass (pass-3 D2-01).
    let mut awaited = BTreeSet::new();
    let mut complete = true;
    let mut cursor = None;
    let mut scanned = 0;
    loop {
        let (page, next) = app
            .store()
            .outbox()
            .pending_account_page(account, cursor, 100)
            .map_err(|_| ())?;
        scanned += page.len();
        if scanned > MAX_PENDING_SCAN {
            return Ok(PENDING);
        }
        for delivery in page {
            let packet = &delivery.envelope;
            if packet.content_type.as_str() != DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE {
                continue;
            }
            awaited.insert(packet.delivery_id);
            if packet.from_device != device.device_id()
                || packet.from_device_generation != device.generation()
            {
                complete = false;
                continue;
            }
            let Some(bytes) = app
                .store()
                .outbox()
                .payload_source(packet.delivery_id)
                .map_err(|_| ())?
            else {
                complete = false;
                continue;
            };
            let Ok(source) = SealedOutboxPayload::decode(&bytes) else {
                complete = false;
                continue;
            };
            let Ok(body) = open_outbox_payload(device, account, packet.delivery_id, &source) else {
                complete = false;
                continue;
            };
            let Ok(body) = decode_canonical_body::<DirectMessageAttachments>(&body) else {
                complete = false;
                continue;
            };
            outgoing.extend(
                body.attachments
                    .as_slice()
                    .iter()
                    .map(|entry| entry.content_id),
            );
        }
        cursor = next;
        if cursor.is_none() {
            break;
        }
    }
    // Before the second fingerprint: a delivery that settles after it finds itself awaited, one
    // that settled before it changed the fingerprint and makes this pass retry.
    app.await_dm_deliveries(awaited);
    // Unknown key, missing old plaintext, malformed evidence: keep all candidate references, never guess orphanhood.
    if !complete {
        return Ok(PENDING);
    }
    let after = app
        .store()
        .content_pins()
        .dm_source_fingerprint(account)
        .map_err(|_| ())?;
    if before != after {
        return Ok(PENDING);
    }
    let mut candidates = Vec::new();
    // A file only a pending DM still names is released once that DM settles: try again then.
    let mut pending = false;
    for record in app.store().content_pins().list().map_err(|_| ())? {
        // The archived DMs that carry this file, from the store's audience index.
        let archived = app
            .store()
            .message_archive()
            .attachment_audience(account, record.hash)
            .map_err(|_| ())?;
        for (direction, reason) in [
            (
                LocalMessageDirection::Incoming,
                ContentPinReason::ReceivedCopy,
            ),
            (
                LocalMessageDirection::Outgoing,
                ContentPinReason::OutgoingTransfer,
            ),
        ] {
            if archived
                .iter()
                .any(|row| row.direction == direction && row.content_id == record.content_id)
            {
                continue;
            }
            if direction == LocalMessageDirection::Outgoing && outgoing.contains(&record.content_id)
            {
                pending = true;
                continue;
            }
            let owner = crate::dm_attachments::pin_owner(direction, record.content_id);
            for reference in &record.references {
                if reference.owner_id == owner && reference.reason == reason {
                    candidates.push((record.content_id, reference.clone()));
                }
            }
        }
    }
    if candidates.is_empty() {
        return Ok(Reconciled {
            removed: 0,
            pending,
        });
    }
    let count = candidates.len();
    let result = app.content_lifecycle.when_idle(|| {
        app.store()
            .content_pins()
            .remove_dm_references_if_sources_match(account, before, &candidates, now_ms)
    });
    match result {
        Some(Ok(true)) => Ok(Reconciled {
            removed: count,
            pending,
        }),
        Some(Ok(false)) | None => Ok(PENDING),
        Some(Err(_)) => Err(()),
    }
}

/// Reconciles when a DM removal asked for it ([`HubApp::request_dm_pin_cleanup`]) or `force`;
/// otherwise does nothing. A failed pass keeps the request.
pub(crate) fn maybe_reconcile(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    now_ms: u64,
    force: bool,
) -> Result<Reconciled, ()> {
    use std::sync::atomic::Ordering;
    let requested = app.dm_pin_cleanup_requested.swap(false, Ordering::AcqRel);
    if !force && !requested {
        return Ok(Reconciled::default());
    }
    let result = reconcile(app, device, account, now_ms);
    if result.is_err() {
        app.dm_pin_cleanup_requested.store(true, Ordering::Release);
    }
    result
}
