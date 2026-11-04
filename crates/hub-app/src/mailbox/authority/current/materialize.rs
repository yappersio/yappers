//! Capture current local publication inputs; CAS bases always come from the owner session.
use super::*;
use crate::mailbox::authority::{
    AuthorityPublication, frozen, prepare_retained_authority_publication,
};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body},
    mailbox::{
        ids::StoreId,
        records::{RecordHead, RecordKind},
    },
};
use hub_crypto::mailbox::{MailboxSigningKey, slot_id};

pub(super) mod pages;
#[cfg(test)]
mod tests;

pub(super) struct Target {
    pub service: StoreId,
    pub allocation: hub_core::mailbox::ids::AllocationId,
    pub slot: MailboxSigningKey,
    pub ownership: hub_store::mailbox::restore::PublicationAuthority,
    pub job: [u8; 16],
    pub existing: Option<DurablePublication>,
    pub seal_key: [u8; 32],
    pub read_keys: Vec<[u8; 32]>,
    pub retire_previous_day: u32,
}

pub(super) fn targets(
    store: &Store,
    device: &DeviceKeyBundle,
    card: &HubCard,
    now: u64,
) -> Result<Vec<Target>, AuthorityPublishError> {
    let account = card.unsigned.account_id;
    store.mailbox().check_current_device(account, device)?;
    let owner = store
        .mailbox()
        .current_control_image(account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let locator = owner.row().own_authority.decode()?;
    let mut targets = Vec::new();
    for exact in locator.routes.as_slice() {
        let service = exact.decode()?.store.decode()?.store_id;
        let roster = store
            .mailbox()
            .store_control(account, service)?
            .ok_or(MailboxError::PendingAuthority)?
            .roster
            .decode()?;
        let slot = device.derive_mailbox_slot(service, roster.allocation)?;
        let slot_id = slot_id(slot.public_key(), service)?;
        let mut included = false;
        for entry in roster.slots.as_slice() {
            included |= entry.decode()?.slot == slot_id;
        }
        if !included {
            continue;
        }
        let ownership = store.mailbox().publication_authority(
            account,
            service,
            device,
            slot_id,
            RecordKind::ACCOUNT_AUTHORITY,
        )?;
        if ownership.manifest_id() != card.unsigned.manifest_id.into_bytes() {
            return Err(MailboxError::StateChanged.into());
        }
        let job = hub_store::mailbox::restore::publication_job(
            account,
            device.device_id(),
            device.generation(),
            service,
            hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
        );
        let upper = now
            .checked_add(hub_core::mailbox::provisioning::MAX_RETENTION_MS)
            .ok_or(hub_core::mailbox::storage_types::retirement::RetirementError::TimeOverflow)?;
        let retire_previous_day = hub_core::mailbox::storage_types::retirement::retirement_day(
            now,
            roster.plan.decode()?.retention_days,
            upper,
        )?;
        let existing = store.mailbox().current_publication(account, job)?;
        let mut read_keys = vec![locator.seal_key];
        if let Some(key) = existing.as_ref().and_then(DurablePublication::seal_key)
            && !read_keys.contains(&key)
        {
            read_keys.push(key);
        }
        if let Some(previous) = owner
            .row()
            .ext
            .key_epoch(owner.row().authority_epoch)
            .checked_sub(1)
            .filter(|epoch| *epoch > 0)
        {
            let current =
                hub_crypto::mailbox::MailboxSecret::from_bytes(owner.row().authority_mrs.into());
            let key = *current.authority_seal_key(previous)?;
            if !read_keys.contains(&key) {
                read_keys.push(key);
            }
            if let Some(state) = store.mailbox().current_sync_state(account)? {
                for retained in state.retained.as_slice().iter().rev() {
                    if read_keys.len() == 4 {
                        break;
                    }
                    let retained = retained.decode()?;
                    let secret =
                        hub_crypto::mailbox::MailboxSecret::from_bytes(retained.mrs.into());
                    let key = *secret.authority_seal_key(previous)?;
                    if !read_keys.contains(&key) {
                        read_keys.push(key);
                    }
                }
            }
        }
        targets.push(Target {
            service,
            allocation: roster.allocation,
            slot,
            ownership,
            job,
            existing,
            read_keys,
            seal_key: locator.seal_key,
            retire_previous_day,
        });
    }
    if targets.is_empty() {
        return Err(AuthorityPublishError::Pending);
    }
    Ok(targets)
}

pub(super) fn fresh(
    store: &Store,
    device: &DeviceKeyBundle,
    card: &HubCard,
) -> Result<frozen::FrozenAuthoritySnapshot, AuthorityPublishError> {
    let account = card.unsigned.account_id;
    let authority = store
        .mailbox()
        .load_control_authority(account, account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let manifest = authority
        .manifest()
        .map_err(|_| MailboxError::PendingAuthority)?;
    let card = device.sign_hub_card(hub_core::hub_card::HubCardUnsigned {
        inline_manifest_proof: None,
        ..card.unsigned.clone()
    })?;
    let certificate = store
        .mailbox()
        .preferred_device_certificate(account, device.device_id())?
        .ok_or(MailboxError::PendingAuthority)?;
    Ok(super::super::publish::signed_snapshot(
        account,
        manifest,
        &card,
        certificate,
        &pages::build(authority.operations())?,
        device,
    )?)
}

impl Target {
    pub(super) fn persist(
        &self,
        store: &Store,
        device: &DeviceKeyBundle,
        snapshot: &frozen::FrozenAuthoritySnapshot,
        previous: Option<&RecordHead>,
        now: u64,
    ) -> Result<DurablePublication, AuthorityPublishError> {
        let revision = previous
            .map_or(Some(1), |head| head.revision.checked_add(1))
            .ok_or(AuthorityPublishError::CounterOverflow)?;
        let mut record = [0; 32];
        OsEntropy.fill(&mut record).map_err(FetchError::from)?;
        let card = decode_canonical_body(snapshot.start().card.as_slice())?;
        let prepared = prepare_retained_authority_publication(
            AuthorityPublication {
                ownership: &self.ownership,
                account: snapshot.start().account,
                manifest: snapshot
                    .authority()
                    .manifest()
                    .map_err(|_| MailboxError::PendingAuthority)?,
                card: &card,
                certificate: snapshot.start().publisher.clone(),
                governance: snapshot.governance(),
                store: self.service,
                allocation: self.allocation,
                record_id: record,
                revision,
                expected_current: previous.map(|head| head.record_id),
                slot: &self.slot,
                seal_key: &self.seal_key,
            },
            snapshot,
            device,
            &mut OsEntropy,
        )?;
        self.persist_pages(
            store,
            snapshot,
            CanonicalBytes::from_value(prepared.head())?,
            prepared.pages(),
            false,
            previous.is_some(),
            now,
        )
    }
    pub(super) fn adopt(
        &self,
        store: &Store,
        snapshot: &frozen::FrozenAuthoritySnapshot,
        head: CanonicalBytes<RecordHead, 296>,
        pages: &[Vec<u8>],
        now: u64,
    ) -> Result<DurablePublication, AuthorityPublishError> {
        self.persist_pages(store, snapshot, head, pages, true, false, now)
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Binds immutable record bytes and their validated plaintext to one local commit."
    )]
    fn persist_pages(
        &self,
        store: &Store,
        snapshot: &frozen::FrozenAuthoritySnapshot,
        head: CanonicalBytes<RecordHead, 296>,
        pages: &[Vec<u8>],
        adopted: bool,
        supersedes: bool,
        now: u64,
    ) -> Result<DurablePublication, AuthorityPublishError> {
        let mut job = [0; 16];
        OsEntropy.fill(&mut job).map_err(FetchError::from)?;
        Ok(store.mailbox().persist_authority_candidate(
            hub_store::mailbox::restore::PublicationInput {
                ownership: &self.ownership,
                account: self.ownership.account(),
                store: self.service,
                job,
                head,
                recovery_seed: None,
                pages,
                retire_previous_day: if supersedes {
                    self.retire_previous_day
                } else {
                    0
                },
                now_ms: now,
            },
            snapshot.authority(),
            snapshot.start().revision,
            adopted,
            self.existing.as_ref(),
            self.seal_key,
        )?)
    }
}

#[cfg(test)]
pub(super) fn prepare(
    store: &Store,
    device: &DeviceKeyBundle,
    card: &HubCard,
    now: u64,
) -> Result<Vec<DurablePublication>, AuthorityPublishError> {
    let targets = targets(store, device, card, now)?;
    let current = fresh(store, device, card)?;
    let mut retained = None;
    for target in &targets {
        if let Some(existing) = &target.existing {
            let snapshot = frozen::read(store, existing)?;
            if super::reconcile::equal(&current, &snapshot) {
                retained = Some(snapshot);
                break;
            }
        }
    }
    let snapshot = retained.unwrap_or(current);
    let hash = snapshot.plaintext_hash()?;
    targets
        .into_iter()
        .map(|target| {
            let previous = if let Some(existing) = &target.existing {
                if store.mailbox().publication_source_current(existing)? && !existing.dead() {
                    return store
                        .mailbox()
                        .durable_publication(existing.account(), existing.job())?
                        .ok_or(MailboxError::StateChanged)
                        .map_err(Into::into);
                }
                if !existing.published() && !existing.dead() {
                    return Err(AuthorityPublishError::Pending);
                }
                let head = existing.head().decode()?;
                if head.plaintext_hash == hash && existing.seal_key() == Some(target.seal_key) {
                    let (_, pages) = store
                        .mailbox()
                        .staged_record_pages(existing.account(), existing.job())?;
                    return target.adopt(store, &snapshot, existing.head().clone(), &pages, now);
                }
                Some(head)
            } else {
                None
            };
            // Scripted fixture services expose their last confirmed head as the current CAS selector.
            target.persist(store, device, &snapshot, previous.as_ref(), now)
        })
        .collect()
}
