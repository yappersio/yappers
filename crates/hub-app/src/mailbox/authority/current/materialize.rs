//! Foreground preparation freezes a common signed snapshot before any RecordPut.
//! Existing candidates supply exact prefix/page bytes after a restart or route renewal.
use super::*;
use crate::mailbox::authority::{
    AuthorityPublication, frozen, prepare_authority_publication,
    prepare_retained_authority_publication,
};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body},
    mailbox::{authority::AuthorityLocator, ids::StoreId, records::RecordKind},
};
use hub_crypto::mailbox::{MailboxSigningKey, slot_id};

pub(super) mod pages;
#[cfg(test)]
mod tests;

struct Target {
    service: StoreId,
    allocation: hub_core::mailbox::ids::AllocationId,
    slot: MailboxSigningKey,
    ownership: hub_store::mailbox::restore::PublicationAuthority,
    job: [u8; 16],
    previous: Option<[u8; 32]>,
    retire_previous_day: u32,
    existing: Option<DurablePublication>,
}

/// Reopens or freezes the exact common current snapshot before selecting its locators.
pub(super) fn prepare(
    store: &Store,
    device: &DeviceKeyBundle,
    card: &HubCard,
    now_ms: u64,
) -> Result<Vec<DurablePublication>, AuthorityPublishError> {
    let account = card.unsigned.account_id;
    let identity = store
        .local_identity()
        .map_err(MailboxError::from)?
        .ok_or(MailboxError::PendingAuthority)?;
    store.mailbox().check_current_device(account, device)?;
    if identity.account_id() != account {
        return Err(MailboxError::StateChanged.into());
    }
    let owner = store
        .mailbox()
        .current_control_image(account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let locator = owner.row().own_authority.decode()?;
    let access = access_hash(&locator)?;
    let mut targets = Vec::new();
    for exact in locator.routes.as_slice() {
        let route = exact.decode()?;
        let service = route.store.decode()?.store_id;
        let roster = store
            .mailbox()
            .store_control(account, service)?
            .ok_or(MailboxError::PendingAuthority)?
            .roster
            .decode()?;
        let retire_previous_day = if locator.is_latest() {
            0
        } else {
            let upper = now_ms
                .checked_add(hub_core::mailbox::provisioning::MAX_RETENTION_MS)
                .ok_or(
                    hub_core::mailbox::storage_types::retirement::RetirementError::TimeOverflow,
                )?;
            // Every already-frozen legal copy fits this conservative protocol
            // horizon, including an older operating plan. The value is frozen
            // once at supersession and cannot be renewed by an ordinary send.
            hub_core::mailbox::storage_types::retirement::retirement_day(
                now_ms,
                roster.plan.decode()?.retention_days,
                upper,
            )?
        };
        let signer = device.derive_mailbox_slot(service, roster.allocation)?;
        let ownership = store.mailbox().publication_authority(
            account,
            service,
            device,
            slot_id(signer.public_key(), service)?,
            RecordKind::ACCOUNT_AUTHORITY,
        )?;
        if ownership.manifest_id() != card.unsigned.manifest_id.into_bytes() {
            return Err(MailboxError::StateChanged.into());
        }
        let job = job_for_access(
            account,
            device,
            card.unsigned.manifest_id.as_bytes(),
            &access,
            service,
        );
        let existing = store.mailbox().durable_publication(account, job)?;
        targets.push(Target {
            service,
            allocation: roster.allocation,
            slot: signer,
            ownership,
            job,
            previous: if locator.is_latest() {
                None
            } else {
                Some(route.record_id)
            },
            retire_previous_day,
            existing,
        });
    }
    if targets.is_empty() {
        return Err(AuthorityPublishError::Pending);
    }
    let mut snapshot = if targets.iter().any(|target| target.existing.is_none()) {
        targets
            .iter()
            .find_map(|target| target.existing.as_ref())
            .map(|publication| frozen::read(store, publication, &locator.seal_key))
            .transpose()?
    } else {
        None
    };
    let mut result = Vec::new();
    let mut fresh = None;
    for target in targets {
        if let Some(publication) = target.existing {
            result.push(publication);
            continue;
        }
        let mut record = [0; 32];
        OsEntropy.fill(&mut record).map_err(FetchError::from)?;
        let prepared = if let Some(snapshot) = &snapshot {
            let card = decode_canonical_body(snapshot.start().card.as_slice())?;
            prepare_retained_authority_publication(
                AuthorityPublication {
                    ownership: &target.ownership,
                    account,
                    manifest: snapshot
                        .authority()
                        .manifest()
                        .map_err(|_| MailboxError::PendingAuthority)?,
                    card: &card,
                    certificate: snapshot.start().publisher.clone(),
                    governance: snapshot.governance(),
                    store: target.service,
                    allocation: target.allocation,
                    record_id: record,
                    revision: snapshot.start().revision,
                    expected_current: target.previous,
                    slot: &target.slot,
                    seal_key: &locator.seal_key,
                },
                snapshot,
                device,
                &mut OsEntropy,
            )?
        } else {
            if fresh.is_none() {
                let authority = store
                    .mailbox()
                    .load_control_authority(account, account)?
                    .ok_or(MailboxError::PendingAuthority)?;
                let manifest = authority
                    .manifest()
                    .map_err(|_| MailboxError::PendingAuthority)?
                    .clone();
                fresh = Some((
                    manifest,
                    device.sign_hub_card(hub_core::hub_card::HubCardUnsigned {
                        inline_manifest_proof: None,
                        ..card.unsigned.clone()
                    })?,
                    store
                        .mailbox()
                        .preferred_device_certificate(account, device.device_id())?
                        .ok_or(MailboxError::PendingAuthority)?,
                    pages::build(authority.operations())?,
                ));
            }
            let (manifest, card, certificate, governance) =
                fresh.as_ref().ok_or(AuthorityPublishError::Pending)?;
            prepare_authority_publication(
                AuthorityPublication {
                    ownership: &target.ownership,
                    account,
                    manifest,
                    card,
                    certificate: certificate.clone(),
                    governance,
                    store: target.service,
                    allocation: target.allocation,
                    record_id: record,
                    revision: u64::from(manifest.id_body.generation),
                    expected_current: target.previous,
                    slot: &target.slot,
                    seal_key: &locator.seal_key,
                },
                device,
                &mut OsEntropy,
            )?
        };
        let publication = prepared.persist_with_retirement(
            store,
            account,
            target.service,
            target.job,
            now_ms,
            target.retire_previous_day,
        )?;
        if snapshot.is_none() {
            snapshot = Some(frozen::read(store, &publication, &locator.seal_key)?);
        }
        result.push(publication);
    }
    let refs = result.iter().collect::<Vec<_>>();
    store
        .mailbox()
        .select_authority_publications(account, &refs)?;
    Ok(result)
}

fn access_hash(locator: &AuthorityLocator) -> Result<[u8; 32], AuthorityPublishError> {
    let mut tuples = Vec::new();
    for exact in locator.routes.as_slice() {
        let route = exact.decode()?;
        let intro = route.store.decode()?;
        let key = MailboxSigningKey::from_seed(route.read_seed.into()).public_key();
        tuples.push(
            [
                intro.store_id.as_bytes().as_slice(),
                &intro.service_key,
                route.read_grant.as_bytes(),
                key.as_bytes(),
            ]
            .concat()
            .try_into()
            .map_err(|_| MailboxError::Integrity("authority access tuple"))?,
        );
    }
    Ok(hub_crypto::mailbox::authority_access_hash(
        &locator.seal_key,
        &tuples,
    )?)
}

/// Point identity for the same immutable current publication used by ordinary
/// sends. No candidate, retention horizon or ciphertext is created here.
pub(crate) fn job_id(
    account: hub_core::ids::AccountId,
    device: &DeviceKeyBundle,
    locator: &AuthorityLocator,
    service: StoreId,
) -> Result<[u8; 16], AuthorityPublishError> {
    Ok(job_for_access(
        account,
        device,
        &locator.manifest_id,
        &access_hash(locator)?,
        service,
    ))
}
fn job_for_access(
    account: hub_core::ids::AccountId,
    device: &DeviceKeyBundle,
    manifest: &[u8; 32],
    access: &[u8; 32],
    service: StoreId,
) -> [u8; 16] {
    let mut hash = blake3::Hasher::new_derive_key("hub.mailbox.local-authority-publication-job.v1");
    hash.update(account.as_bytes());
    hash.update(device.device_id().as_bytes());
    hash.update(&device.generation().to_be_bytes());
    hash.update(manifest);
    hash.update(access);
    hash.update(service.as_bytes());
    let mut job = [0; 16];
    for (out, byte) in job.iter_mut().zip(hash.finalize().as_bytes()) {
        *out = *byte;
    }
    job
}
