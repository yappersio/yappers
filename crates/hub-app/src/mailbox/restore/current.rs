//! Current devices publish complete recovery state with the roster's seed-public encryption key.
//! Source CAS covers mailbox material and account evidence; retries reopen exact frozen pages.
use super::*;
use crate::mailbox::authority::current::{AuthorityPublishError, governance_pages};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        grants::{Grant, GrantKind},
        ids::{GrantId, SlotId},
        records::{
            RecordHead, RecoveryContactState, RecoveryContactSummary, RetiredContact,
            RetiredContactState,
        },
        sync_types::MailboxSyncState,
    },
    wire::{ContactState, X25519PublicKey},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, OsEntropy,
    mailbox::{MailboxSecret, slot_id},
};
use hub_store::mailbox::{
    MailboxError,
    restore::{DurablePublication, PublicationAuthority},
};
use std::collections::BTreeMap;

pub(crate) fn existing(
    store: &hub_store::Store,
    account: AccountId,
    device: &DeviceKeyBundle,
    service: StoreId,
) -> Result<Option<DurablePublication>, AuthorityPublishError> {
    let (_, job) = source(store, account, device, service)?;
    Ok(store.mailbox().durable_publication(account, job)?)
}

pub(crate) fn prepare(
    store: &hub_store::Store,
    account: AccountId,
    device: &DeviceKeyBundle,
    service: StoreId,
    pin: Ed25519PublicKey,
    previous: Option<RecordHead>,
    now: u64,
) -> Result<DurablePublication, AuthorityPublishError> {
    let (ownership, job) = source(store, account, device, service)?;
    if let Some(existing) = store.mailbox().durable_publication(account, job)? {
        return Ok(existing);
    }
    let state = store
        .mailbox()
        .current_sync_state(account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let authority = store
        .mailbox()
        .load_control_authority(account, account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let certificate = store
        .mailbox()
        .preferred_device_certificate(account, device.device_id())?
        .ok_or(MailboxError::PendingAuthority)?;
    let roster = store
        .mailbox()
        .store_control(account, service)?
        .ok_or(MailboxError::PendingAuthority)?
        .roster
        .decode()?;
    let slot = device.derive_mailbox_slot(service, roster.allocation)?;
    let manifest = authority
        .manifest()
        .map_err(|_| MailboxError::PendingAuthority)?;
    let metadata = metadata(store, state, manifest)?;
    let pages = governance_pages(authority.operations())?;
    let mut record = [0; 32];
    OsEntropy
        .fill(&mut record)
        .map_err(crate::mailbox::fetch::FetchError::from)?;
    let revision = previous
        .as_ref()
        .map_or(Some(1), |head| head.revision.checked_add(1))
        .ok_or(MailboxError::Integrity("recovery revision"))?;
    Ok(prepare_recovery_publication(
        RecoveryPublication {
            ownership: &ownership,
            account,
            metadata: &metadata,
            governance: &pages,
            certificate,
            store: service,
            allocation: roster.allocation,
            service_pin: pin,
            record_id: record,
            revision,
            expected_current: previous.map(|head| head.record_id),
            slot: &slot,
            recipient: X25519PublicKey::from_bytes(roster.recovery_encryption_key),
        },
        device,
        &mut OsEntropy,
    )?
    .persist(store, account, service, job, now)?)
}

fn source(
    store: &hub_store::Store,
    account: AccountId,
    device: &DeviceKeyBundle,
    service: StoreId,
) -> Result<(PublicationAuthority, [u8; 16]), AuthorityPublishError> {
    let roster = store
        .mailbox()
        .store_control(account, service)?
        .ok_or(MailboxError::PendingAuthority)?
        .roster
        .decode()?;
    let slot: SlotId = slot_id(
        device
            .derive_mailbox_slot(service, roster.allocation)?
            .public_key(),
        service,
    )?;
    let source = store.mailbox().publication_authority(
        account,
        service,
        device,
        slot,
        RecordKind::RECOVERY,
    )?;
    let digest = source.source_id()?;
    let mut job = [0; 16];
    job.copy_from_slice(
        digest
            .get(..16)
            .ok_or(MailboxError::Integrity("recovery source identity"))?,
    );
    Ok((source, job))
}

fn metadata(
    store: &hub_store::Store,
    state: MailboxSyncState,
    manifest: &DeviceManifest,
) -> Result<RecoveryMetadata, AuthorityPublishError> {
    let account = state.account;
    let checkpoint = store
        .account_views()
        .load_current_checkpoint(account)
        .map_err(|_| MailboxError::PendingAuthority)?
        .ok_or(MailboxError::PendingAuthority)?;
    let mut contacts = Vec::new();
    for contact in checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| {
            matches!(
                contact.state,
                ContactState::ACCEPTED | ContactState::PENDING
            )
        })
    {
        let discovery = store
            .mailbox()
            .request_discovery(account, contact.peer_account)?
            .map(|exact| exact.decode())
            .transpose()?;
        contacts.push(CanonicalBytes::from_value(&RecoveryContactSummary {
            peer: contact.peer_account,
            name: discovery
                .as_ref()
                .map_or_else(
                    || BoundedBytes::new(Vec::new()),
                    |value| BoundedBytes::new(value.name.as_slice().to_vec()),
                )
                .map_err(|_| AuthorityError::Capacity)?,
            bootstrap: discovery.map(|value| value.bootstrap),
            state: if contact.state == ContactState::ACCEPTED {
                RecoveryContactState::ACTIVE
            } else {
                RecoveryContactState::PENDING
            },
            ext: Default::default(),
        })?);
    }
    let floors = grant_floors(&state)?;
    let blocks = store.account_blocks(account).map_err(MailboxError::from)?;
    let mut peers = store
        .relationships()
        .retired_peers(account)
        .map_err(MailboxError::from)?
        .into_iter()
        .map(|peer| (peer, RetiredContactState::REMOVED))
        .collect::<BTreeMap<_, _>>();
    peers.extend(
        blocks
            .keys()
            .copied()
            .map(|peer| (peer, RetiredContactState::BLOCKED)),
    );
    let secret = MailboxSecret::from_bytes(state.mrs.into());
    let mut retired = Vec::new();
    for (peer, status) in peers {
        let mut revision = 0;
        for roster in state.rosters.as_slice() {
            let roster = roster.decode()?;
            let id = secret.grant_id(roster.store_id, roster.allocation, peer)?;
            revision = revision.max(floors.get(&(roster.store_id, id)).copied().unwrap_or(0));
        }
        retired.push(CanonicalBytes::from_value(&RetiredContact {
            account: peer,
            grant_revision: revision,
            state: status,
            ext: Default::default(),
        })?);
    }
    Ok(RecoveryMetadata {
        mailbox: CanonicalBytes::from_value(&state)?,
        manifest: BoundedBytes::new(encode_canonical_body(manifest)?)
            .map_err(|_| AuthorityError::Capacity)?,
        governance_heads: BoundedVec::new(
            manifest
                .id_body
                .governance_heads
                .as_slice()
                .iter()
                .map(|id| id.into_bytes())
                .collect(),
        )
        .map_err(|_| AuthorityError::Capacity)?,
        contacts: BoundedVec::new(contacts).map_err(|_| AuthorityError::Capacity)?,
        retired: BoundedVec::new(retired).map_err(|_| AuthorityError::Capacity)?,
        ext: Default::default(),
    })
}
fn grant_floors(
    state: &MailboxSyncState,
) -> Result<BTreeMap<(StoreId, GrantId), u32>, AuthorityPublishError> {
    let mut floors = BTreeMap::new();
    for exact in state.grants.as_slice() {
        let ledger = exact.decode()?;
        for exact in ledger.updates.as_slice() {
            let update = exact.decode()?;
            if update.kind == GrantKind::WRITE {
                let grant = decode_canonical_body::<Grant>(update.payload.as_slice())?;
                floors.insert((ledger.store_id, grant.id), grant.revision);
            }
        }
    }
    Ok(floors)
}
