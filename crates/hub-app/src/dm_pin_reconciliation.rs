//! Cold/clear/expiry reconciliation from existing sealed archives + Pending payloads. No persistent index/kind.
use crate::HubApp;
use hub_core::{
    codec::decode_canonical_body,
    direct_message::{DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DirectMessageAttachments},
    ids::AccountId,
};
use hub_crypto::{
    DeviceKeyBundle, LocalMessageDirection, SealedOutboxPayload, open_outbox_payload,
};
use hub_store::{ArchivedMessageBody, ContentPinReason};
use std::collections::BTreeSet;

pub(crate) fn reconcile(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    now_ms: u64,
) -> Result<usize, ()> {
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
    let before = app
        .store()
        .content_pins()
        .dm_source_fingerprint(account)
        .map_err(|_| ())?;
    let mut incoming = BTreeSet::new();
    let mut outgoing = BTreeSet::new();
    let mut complete = true;
    let mut cursor = None;
    let mut scanned = 0;
    loop {
        let (page, next) = app
            .store()
            .message_archive()
            .scan_account_page(account, cursor, 100)
            .map_err(|_| ())?;
        scanned += page.len();
        if scanned > hub_store::MAX_MESSAGE_ARCHIVE_RECORDS as usize {
            return Err(());
        }
        for message in page {
            if message.body() != ArchivedMessageBody::Attachments {
                continue;
            }
            let live = message
                .admitted_at_ms()
                .checked_add(hub_store::MESSAGE_ARCHIVE_RETENTION_MS)
                .is_some_and(|expiry| expiry > now_ms);
            if !live {
                continue;
            }
            let Ok(binding) = message.binding(device) else {
                complete = false;
                continue;
            };
            let Ok(body) = hub_crypto::open_local_message_body(device, &binding, message.sealed())
            else {
                complete = false;
                continue;
            };
            let Ok(body) = decode_canonical_body::<DirectMessageAttachments>(&body) else {
                complete = false;
                continue;
            };
            let set = match message.direction() {
                LocalMessageDirection::Incoming => &mut incoming,
                LocalMessageDirection::Outgoing => &mut outgoing,
            };
            set.extend(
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
    let mut cursor = None;
    let mut scanned = 0;
    loop {
        let (page, next) = app
            .store()
            .outbox()
            .pending_account_page(account, cursor, 100)
            .map_err(|_| ())?;
        scanned += page.len();
        if scanned > 10_000 {
            return Err(());
        }
        for delivery in page {
            let packet = &delivery.envelope;
            if packet.content_type.as_str() != DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE {
                continue;
            }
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
    // Unknown key, missing old plaintext, malformed evidence: keep all candidate references, never guess orphanhood.
    if !complete {
        return Ok(0);
    }
    let after = app
        .store()
        .content_pins()
        .dm_source_fingerprint(account)
        .map_err(|_| ())?;
    if before != after {
        return Ok(0);
    }
    let mut candidates = Vec::new();
    for record in app.store().content_pins().list().map_err(|_| ())? {
        for (direction, known, reason) in [
            (
                LocalMessageDirection::Incoming,
                &incoming,
                ContentPinReason::ReceivedCopy,
            ),
            (
                LocalMessageDirection::Outgoing,
                &outgoing,
                ContentPinReason::OutgoingTransfer,
            ),
        ] {
            if known.contains(&record.content_id) {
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
        return Ok(0);
    }
    let count = candidates.len();
    let result = app.content_lifecycle.when_idle(|| {
        app.store()
            .content_pins()
            .remove_dm_references_if_sources_match(account, before, &candidates, now_ms)
    });
    match result {
        Some(Ok(true)) => Ok(count),
        Some(Ok(false)) | None => Ok(0),
        Some(Err(_)) => Err(()),
    }
}
pub(crate) fn maybe_reconcile(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    now_ms: u64,
    force: bool,
) -> Result<usize, ()> {
    use std::sync::atomic::Ordering;
    let requested = app.dm_pin_cleanup_requested.swap(false, Ordering::AcqRel);
    if !force && !requested && now_ms < app.dm_pin_cleanup_after.load(Ordering::Acquire) {
        return Ok(0);
    }
    let result = reconcile(app, device, account, now_ms);
    // Bounded periodic retry covers expiry and resolution of Pending sources; no per-message archive rescan.
    app.dm_pin_cleanup_after
        .store(now_ms.saturating_add(60_000), Ordering::Release);
    if result.is_err() {
        app.dm_pin_cleanup_requested.store(true, Ordering::Release);
    }
    result
}
