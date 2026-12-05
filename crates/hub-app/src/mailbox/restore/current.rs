//! Current devices publish complete recovery state with the roster's seed-public encryption key.
//! Source CAS covers mailbox material and account evidence; retries reopen exact frozen pages.
use super::*;
use crate::mailbox::authority::current::{AuthorityPublishError, governance_pages};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        ids::SlotId,
        records::{RecordHead, RecoveryContactState, RecoveryContactSummary},
        sync_types::MailboxSyncState,
    },
    wire::{ContactState, X25519PublicKey},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy, mailbox::slot_id};
use hub_store::mailbox::{
    MailboxError,
    restore::{DurablePublication, PublicationAuthority},
};

#[expect(
    clippy::too_many_arguments,
    reason = "Binds a fresh recovery snapshot to its resolved predecessor and authenticated current CAS base."
)]
pub(crate) fn prepare(
    store: &hub_store::Store,
    account: AccountId,
    device: &DeviceKeyBundle,
    service: StoreId,
    pin: Ed25519PublicKey,
    previous: Option<RecordHead>,
    predecessor: Option<&DurablePublication>,
    spaces: Option<&hub_core::space_recovery::SpaceRecoveryDirectory>,
    now: u64,
) -> Result<DurablePublication, AuthorityPublishError> {
    let ownership = source(store, account, device, service)?;
    let mut job = [0; 16];
    OsEntropy
        .fill(&mut job)
        .map_err(crate::mailbox::fetch::FetchError::from)?;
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
    let metadata = metadata(store, state, manifest, spaces)?;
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
    .persist(store, account, service, job, now, predecessor)?)
}

fn source(
    store: &hub_store::Store,
    account: AccountId,
    device: &DeviceKeyBundle,
    service: StoreId,
) -> Result<PublicationAuthority, AuthorityPublishError> {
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
    Ok(source)
}

fn metadata(
    store: &hub_store::Store,
    state: MailboxSyncState,
    manifest: &DeviceManifest,
    spaces: Option<&hub_core::space_recovery::SpaceRecoveryDirectory>,
) -> Result<RecoveryMetadata, AuthorityPublishError> {
    let account = state.account;
    let view = store
        .account_views()
        .current_view(account)
        .map_err(|_| MailboxError::PendingAuthority)?
        .ok_or(MailboxError::PendingAuthority)?;
    let mut contacts = Vec::new();
    for contact in view.contacts().filter(|contact| {
        matches!(
            contact.state,
            ContactState::ACCEPTED | ContactState::PENDING
        )
    }) {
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
            bootstrap: discovery
                .and_then(|value| value.ext.mailbox.map(|mailbox| mailbox.bootstrap)),
            state: if contact.state == ContactState::ACCEPTED {
                RecoveryContactState::ACTIVE
            } else {
                RecoveryContactState::PENDING
            },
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
        ext: hub_core::mailbox::records::RecoveryMetadataExtensions {
            spaces: spaces.map(CanonicalBytes::from_value).transpose()?,
            // RT-12: a restore from the words refuses an older copy a holder serves.
            newest_backup: store
                .own_account_backup_versions()
                .state(account)
                .ok()
                .and_then(|state| state.newest_known()),
            ..Default::default()
        },
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// Lifetime caps audit 2026-11-29 (L13): blocks are uncapped and retired peers have their
    /// own store, so the record's former 65,536-entry list of their union refused every later
    /// backup once it filled. The record holds neither; a blocked account builds it as usual.
    #[tokio::test]
    async fn recovery_metadata_never_copies_blocked_or_retired_peers() {
        let service = crate::service_test_support::CurrentService::new(None).await;
        let (_directory, app, node) = service.account().await;
        let account = node.identity().account_id();
        let device = node.shared_signing_device();
        let now = hub_core::time::unix_now_ms_saturating();
        for index in 0..3_u8 {
            app.friend_private_decisions()
                .block(&device, AccountId::from_bytes([0x60 + index; 32]), now)
                .unwrap();
        }
        assert_eq!(app.store().account_blocks(account).unwrap().len(), 3);
        let state = app
            .store()
            .mailbox()
            .current_sync_state(account)
            .unwrap()
            .unwrap();
        let authority = app.current_manifest_authority(account).unwrap();
        let data = metadata(app.store(), state, authority.manifest(), None).unwrap();
        assert!(data.contacts.is_empty());
    }

    /// RT-12: the recovery record names the newest backup version this device knows, so a
    /// restore from the words alone refuses an older copy a holder serves.
    #[tokio::test]
    async fn recovery_metadata_names_the_newest_own_backup() {
        let service = crate::service_test_support::CurrentService::new(None).await;
        let (_directory, app, node) = service.account().await;
        let identity = node.identity();
        let account = identity.account_id();
        let newest = hub_core::account_backup::AccountBackupVersion {
            counter: 29,
            author_device_id: identity.device_id(),
        };
        app.store()
            .own_account_backup_versions()
            .observe_adopted(account, newest)
            .unwrap();
        let state = app
            .store()
            .mailbox()
            .current_sync_state(account)
            .unwrap()
            .unwrap();
        let authority = app.current_manifest_authority(account).unwrap();
        let data = metadata(app.store(), state, authority.manifest(), None).unwrap();
        assert_eq!(data.ext.newest_backup, Some(newest));
    }
}
