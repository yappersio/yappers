//! Closed current-local publication ownership is captured before sealing and checked at every disk/network boundary.
use super::*;
use crate::mailbox::control;
use hub_core::{
    ids::DeviceId,
    mailbox::{
        ids::SlotId,
        storage_types::{
            client_control::{ClientAuthorityRow, ClientControlRow, ClientStoreControlRow},
            client_restore::ClientPublicationOwner,
        },
    },
};
use hub_crypto::DeviceKeyBundle;

/// Current local device/control snapshot captured before any publication bytes are prepared.
#[derive(Clone)]
pub struct PublicationAuthority {
    pub(super) row: ClientPublicationOwner,
    pub(super) generation: u64,
    pub(super) kind: RecordKind,
}
impl PublicationAuthority {
    /// Stable identity of this exact captured source, without exposing its private control bytes.
    pub fn source_id(&self) -> MailboxResult<[u8; 32]> {
        let mut digest = blake3::Hasher::new_derive_key("hub.mailbox.local-publication-source.v1");
        digest.update(&self.kind.code().to_be_bytes());
        digest.update(&encode_canonical_body(&self.row)?);
        Ok(*digest.finalize().as_bytes())
    }
    /// Record family whose exact source semantics this witness protects.
    pub const fn kind(&self) -> RecordKind {
        self.kind
    }
    /// Exact account selected while checking the current local identity marker.
    pub const fn account(&self) -> AccountId {
        self.row.account
    }
    /// Exact signed current-roster service selected before sealing.
    pub const fn store(&self) -> StoreId {
        self.row.store
    }
    /// Exact current own manifest required in the publication's signed plaintext.
    pub const fn manifest_id(&self) -> [u8; 32] {
        self.row.manifest_id
    }
    /// Confines prepared device signatures and slot commitments to this captured current source.
    pub fn permits(
        &self,
        account: AccountId,
        store: StoreId,
        device: DeviceId,
        generation: u32,
        slot: SlotId,
        manifest: [u8; 32],
    ) -> bool {
        self.row.account == account
            && self.row.store == store
            && self.row.device == device
            && self.row.generation == generation
            && self.row.slot == slot
            && self.row.manifest_id == manifest
    }
}
impl MailboxRepository<'_> {
    /// Captures current identity, active own device, signed roster/slot, owner image and local control revision.
    /// Prepare the publication immediately from this same source; later changes require a fresh candidate.
    pub fn publication_authority(
        &self,
        account: AccountId,
        store: StoreId,
        device: &DeviceKeyBundle,
        slot: SlotId,
        kind: RecordKind,
    ) -> MailboxResult<PublicationAuthority> {
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let database = self.store.database();
        let read = database.begin_read()?;
        let row = snapshot(
            self.store,
            account,
            store,
            slot,
            kind,
            Some(device),
            crate::account_evidence::revision_in_read(&read, account)?,
            |table, key| {
                Ok(read
                    .open_table(table)?
                    .get(key)?
                    .map(|v| v.value().to_vec()))
            },
        )?;
        Ok(PublicationAuthority {
            row,
            generation: database.generation(),
            kind,
        })
    }
}
pub(super) fn check_read(
    store: &crate::Store,
    read: &redb::ReadTransaction,
    expected: &ClientPublicationOwner,
    kind: RecordKind,
    retry: bool,
) -> MailboxResult<()> {
    let current = snapshot(
        store,
        expected.account,
        expected.store,
        expected.slot,
        kind,
        None,
        crate::account_evidence::revision_in_read(read, expected.account)?,
        |table, key| {
            Ok(read
                .open_table(table)?
                .get(key)?
                .map(|v| v.value().to_vec()))
        },
    )?;
    compare(expected, &current, retry)
}
pub(super) fn check_write(
    store: &crate::Store,
    tx: &redb::WriteTransaction,
    expected: &ClientPublicationOwner,
    kind: RecordKind,
    retry: bool,
) -> MailboxResult<()> {
    let current = snapshot(
        store,
        expected.account,
        expected.store,
        expected.slot,
        kind,
        None,
        crate::account_evidence::revision_in_write(tx, expected.account)?,
        |table, key| Ok(tx.open_table(table)?.get(key)?.map(|v| v.value().to_vec())),
    )?;
    compare(expected, &current, retry)
}
fn compare(
    expected: &ClientPublicationOwner,
    current: &ClientPublicationOwner,
    retry: bool,
) -> MailboxResult<()> {
    if retry {
        return if expected.account == current.account
            && expected.store == current.store
            && expected.device == current.device
            && expected.generation == current.generation
            && expected.slot == current.slot
        {
            Ok(())
        } else {
            Err(MailboxError::StateChanged)
        };
    }
    let mut comparable = current.clone();
    comparable.ext = expected.ext.clone();
    if &comparable != expected {
        return Err(MailboxError::StateChanged);
    }
    Ok(())
}
#[expect(
    clippy::too_many_arguments,
    reason = "The snapshot binds identity, record family and evidence revision to one transaction reader."
)]
fn snapshot(
    store: &crate::Store,
    account: AccountId,
    service: StoreId,
    slot: SlotId,
    kind: RecordKind,
    device: Option<&DeviceKeyBundle>,
    evidence_revision: u64,
    mut get: impl FnMut(schema::BytesTable, &[u8]) -> MailboxResult<Option<Vec<u8>>>,
) -> MailboxResult<ClientPublicationOwner> {
    if !matches!(
        kind,
        RecordKind::ACCOUNT_AUTHORITY | RecordKind::RECOVERY | RecordKind::REQUEST_POLICY
    ) {
        return Err(MailboxError::InvalidInput("publication source family"));
    }
    let identity = crate::identity_init::current_identity_marker(store)?
        .ok_or(MailboxError::PendingAuthority)?;
    if identity.account_id() != account {
        return Err(MailboxError::StateChanged);
    }
    let authority = decode_canonical_body::<ClientAuthorityRow>(
        &get(
            schema::MAILBOX_AUTHORITIES,
            &control::meta_key(account, account),
        )?
        .ok_or(MailboxError::PendingAuthority)?,
    )?;
    if authority.account != account || authority.peer != account || authority.read_only {
        return Err(MailboxError::PendingAuthority);
    }
    let manifest = authority
        .manifest
        .as_ref()
        .ok_or(MailboxError::PendingAuthority)?
        .decode()?;
    let active = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == identity.device_id()
                && entry.device_generation == identity.device_generation()
                && entry.iroh_endpoint_id == identity.iroh_endpoint_id()
        })
        .ok_or(MailboxError::StateChanged)?;
    if manifest.id_body.account_id != account
        || device.is_some_and(|device| {
            device.device_id() != active.device_id
                || device.generation() != active.device_generation
                || device.signing_key().public_key() != active.signing_public_key
                || device.encryption_key().public_key() != active.encryption_public_key
        })
    {
        return Err(MailboxError::StateChanged);
    }
    let control_bytes = get(schema::MAILBOX_CONTROL, &control::owner_key(account))?
        .ok_or(MailboxError::PendingAuthority)?;
    let owner = decode_canonical_body::<ClientControlRow>(&control_bytes)?;
    if kind == RecordKind::REQUEST_POLICY && !owner.discovery_ready {
        return Err(MailboxError::PendingAuthority);
    }
    if owner.account != account {
        return Err(MailboxError::Integrity("publication owner account"));
    }
    let roster = decode_canonical_body::<ClientStoreControlRow>(
        &get(
            schema::MAILBOX_STORE_CONTROL,
            &control::store_key(account, service),
        )?
        .ok_or(MailboxError::PendingAuthority)?,
    )?;
    let body = roster.roster.decode()?;
    if roster.account != account || roster.store != service || body.store_id != service {
        return Err(MailboxError::StateChanged);
    }
    let mut included = None;
    for exact in body.slots.as_slice() {
        let entry = exact.decode()?;
        if entry.slot == slot {
            included = Some(entry);
            break;
        }
    }
    let included = included.ok_or(MailboxError::StateChanged)?;
    if included.pending {
        let rule = included
            .activation_rule
            .ok_or(MailboxError::PendingAuthority)?
            .decode()?;
        if rule.account != account
            || rule.device != active.device_id
            || rule.generation != active.device_generation
            || rule.signing_key != active.signing_public_key.into_bytes()
        {
            return Err(MailboxError::StateChanged);
        }
        control::accepted_publication_activation(account, account, &rule, &mut get)?
            .ok_or(MailboxError::PendingAuthority)?;
    }
    let revision = get(schema::MAILBOX_CONTROL, &control::revision::key(account))?;
    let mut authority_control = blake3::Hasher::new();
    authority_control.update(&owner.authority_epoch.to_be_bytes());
    authority_control.update(&owner.authority_mrs);
    authority_control.update(&control::authority_access_hash(
        &owner.own_authority.decode()?,
    )?);
    if kind == RecordKind::ACCOUNT_AUTHORITY {
        use hub_core::mailbox::grants::{AuthorityReadGrant, GrantKind, GrantState, GrantUpdate};
        let locator = owner.own_authority.decode()?;
        let route = locator
            .routes
            .as_slice()
            .iter()
            .map(|v| v.decode())
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .find(|route| {
                route
                    .store
                    .decode()
                    .is_ok_and(|intro| intro.store_id == service)
            })
            .ok_or(MailboxError::PendingAuthority)?;
        let bytes = get(
            schema::MAILBOX_OWN_GRANTS,
            &control::grant_decision_key(
                account,
                service,
                GrantKind::AUTHORITY_READ,
                route.read_grant,
            ),
        )?
        .ok_or(MailboxError::PendingAuthority)?;
        let decision = decode_canonical_body::<GrantUpdate>(&bytes)?;
        let policy = decode_canonical_body::<AuthorityReadGrant>(decision.payload.as_slice())?;
        let key =
            hub_crypto::mailbox::MailboxSigningKey::from_seed(route.read_seed.into()).public_key();
        if decision.kind != GrantKind::AUTHORITY_READ
            || decision.id != route.read_grant
            || policy.id != route.read_grant
            || policy.state != GrantState::ACTIVE
            || policy.read_key != key.into_bytes()
            || decision.ext.allocation_tag != Some(key.into_bytes())
        {
            return Err(MailboxError::PendingAuthority);
        }
        authority_control.update(blake3::hash(&bytes).as_bytes());
    }
    let mut marker = blake3::Hasher::new();
    marker.update(&[identity.kind() as u8]);
    marker.update(identity.account_id().as_bytes());
    marker.update(identity.device_id().as_bytes());
    marker.update(&identity.device_generation().to_be_bytes());
    marker.update(identity.governance_op_id().as_bytes());
    marker.update(identity.manifest_id().as_bytes());
    marker.update(identity.iroh_endpoint_id().as_bytes());
    Ok(ClientPublicationOwner {
        account,
        store: service,
        device: identity.device_id(),
        generation: identity.device_generation(),
        slot,
        identity: *marker.finalize().as_bytes(),
        authority: authority.fingerprint,
        manifest_id: manifest.manifest_id.into_bytes(),
        control: if kind == RecordKind::ACCOUNT_AUTHORITY {
            *authority_control.finalize().as_bytes()
        } else if kind == RecordKind::REQUEST_POLICY {
            let mut policy = blake3::Hasher::new();
            policy.update(owner.root_bootstrap.as_bytes());
            policy.update(&owner.request_mrs);
            policy.update(&owner.request_epoch.to_be_bytes());
            *policy.finalize().as_bytes()
        } else {
            let mut recovery = blake3::Hasher::new();
            recovery.update(&control_bytes);
            recovery.update(&evidence_revision.to_be_bytes());
            // RT-12: the record names the newest own backup version, so a new one republishes it.
            if let Some(versions) = get(
                crate::schema::OWN_ACCOUNT_BACKUP_VERSIONS,
                account.as_bytes(),
            )? {
                recovery.update(&versions);
            }
            *recovery.finalize().as_bytes()
        },
        roster: *blake3::hash(roster.roster.as_bytes()).as_bytes(),
        control_revision: if kind != RecordKind::RECOVERY {
            0
        } else {
            control::revision::decode(account, revision.as_deref())?
        },
        ext: Default::default(),
    })
}
