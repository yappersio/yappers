//! Point-read current/retained MRS and private grant bindings for receive work.

use super::*;
use crate::mailbox::inbox_state::CopyIdentityKey;
use hub_core::mailbox::{
    grants::{Grant, GrantKind, GrantState},
    ids::{GrantId, StoreId},
    storage_types::client_control::{
        ClientGrantOwnerRow, ClientRetainedSecretRow, ClientStoreControlRow,
    },
};
use hub_crypto::mailbox::{MailboxRecipientKey, MailboxSecret};
use zeroize::Zeroizing;
mod repair;
pub use repair::{ReceiveBindingCursor, ReceiveBindingRepair};

/// Owner-derived keys for one exact store/grant/epoch, never inferred from an outer sender claim.
pub struct ReceiveKeyMaterial {
    peer: AccountId,
    outer: MailboxRecipientKey,
    copies: Vec<CopyIdentityKey>,
    own: bool,
}
impl ReceiveKeyMaterial {
    /// Authenticated local contact binding.
    pub const fn peer(&self) -> AccountId {
        self.peer
    }
    /// Exact epoch's outer decryption key.
    pub const fn outer_key(&self) -> &MailboxRecipientKey {
        &self.outer
    }
    /// Named-store identity keys for authenticated duplicate ACK derivation.
    pub fn copy_keys(&self) -> &[CopyIdentityKey] {
        &self.copies
    }
    /// Whether grant zero confines this copy to sibling history.
    pub const fn own_history(&self) -> bool {
        self.own
    }
}
impl MailboxRepository<'_> {
    /// Resolves an exact current or retained secret without scanning contacts or governance.
    pub fn receive_key_candidates(
        &self,
        account: AccountId,
        store: StoreId,
        grant: GrantId,
        epoch: u32,
    ) -> MailboxResult<Vec<ReceiveKeyMaterial>> {
        let current = self
            .current_control_image(account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let database = self.store.database();
        if database.generation() != current.generation {
            return Err(MailboxError::StateChanged);
        }
        let read = database.begin_read()?;
        let secret = if epoch == current.row.epoch {
            MailboxSecret::from_bytes(Zeroizing::new(current.row.mrs))
        } else {
            let Some(row) = read
                .open_table(schema::MAILBOX_RETAINED_SECRETS)?
                .get(owner::secret_key(account, epoch).as_slice())?
                .map(|v| decode_canonical_body::<ClientRetainedSecretRow>(v.value()))
                .transpose()?
            else {
                return Ok(Vec::new());
            };
            let retained = row.secret.decode()?;
            if row.account != account || retained.epoch != epoch {
                return Err(MailboxError::Integrity("retained secret identity"));
            }
            MailboxSecret::from_bytes(Zeroizing::new(retained.mrs))
        };
        let peer = if grant.is_zero() {
            account
        } else {
            let Some(row) = read
                .open_table(schema::MAILBOX_OWN_GRANTS)?
                .get(binding_key(account, store, grant).as_slice())?
                .map(|v| decode_canonical_body::<ClientGrantOwnerRow>(v.value()))
                .transpose()?
            else {
                return Err(MailboxError::PendingAuthority);
            };
            if row.account != account || row.store != store || row.grant != grant {
                return Err(MailboxError::PendingAuthority);
            }
            let table = read.open_table(schema::MAILBOX_STORE_CONTROL)?;
            let source = table
                .get(owner::store_key(account, store).as_slice())?
                .map(|value| decode_canonical_body::<ClientStoreControlRow>(value.value()))
                .transpose()?
                .ok_or(MailboxError::PendingAuthority)?;
            let allocation = source.roster.decode()?.allocation;
            if secret.grant_id(store, allocation, row.peer)? != grant {
                return Err(MailboxError::PendingAuthority);
            }
            row.peer
        };
        let mut copies = Vec::new();
        let own = grant.is_zero();
        for route in current.row.own_authority.decode()?.routes.as_slice() {
            let target = route.decode()?.store.decode()?.store_id;
            let table = read.open_table(schema::MAILBOX_STORE_CONTROL)?;
            let roster = table
                .get(owner::store_key(account, target).as_slice())?
                .map(|value| decode_canonical_body::<ClientStoreControlRow>(value.value()))
                .transpose()?;
            let Some(roster) = roster else {
                continue;
            };
            let allocation = roster.roster.decode()?.allocation;
            let target_grant = if own {
                GrantId::from_bytes([0; 16])
            } else {
                secret.grant_id(target, allocation, peer)?
            };
            let key = if own {
                secret.own_copy_key(target)?
            } else {
                secret.copy_key(target, peer)?
            };
            copies.push(CopyIdentityKey::new(target, target_grant, key));
        }
        if !current
            .row
            .own_authority
            .decode()?
            .routes
            .as_slice()
            .iter()
            .any(|r| {
                r.decode()
                    .is_ok_and(|r| r.store.decode().is_ok_and(|s| s.store_id == store))
            })
        {
            let key = if own {
                secret.own_copy_key(store)?
            } else {
                secret.copy_key(store, peer)?
            };
            if copies.len() == 2 {
                copies.truncate(1);
            }
            copies.push(CopyIdentityKey::new(store, grant, key));
        }
        Ok(vec![ReceiveKeyMaterial {
            peer,
            outer: secret.outer_key(store, epoch)?,
            copies,
            own,
        }])
    }
    /// Persists the private peer binding for a locally issued, exact MRS-derived write grant.
    pub fn bind_owned_grant(
        &self,
        account: AccountId,
        peer: AccountId,
        store: StoreId,
        decision: CanonicalBytes<hub_core::mailbox::grants::GrantUpdate, 219>,
    ) -> MailboxResult<()> {
        let current = self
            .current_control_image(account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let control = self
            .store_control(account, store)?
            .ok_or(MailboxError::PendingAuthority)?;
        let database = self.store.database();
        if database.generation() != current.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        bind_owned_grant_in_write(&tx, account, peer, store, &current, &control, decision)?;
        tx.commit()?;
        Ok(())
    }
}
pub(super) fn bind_owned_grant_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    store: StoreId,
    current: &CurrentControlImage,
    control: &hub_core::mailbox::storage_types::client_control::ClientStoreControlRow,
    decision: CanonicalBytes<hub_core::mailbox::grants::GrantUpdate, 219>,
) -> MailboxResult<()> {
    if account != current.row.account {
        return Err(MailboxError::StateChanged);
    }
    let secret = MailboxSecret::from_bytes(Zeroizing::new(current.row.mrs));
    bind_epoch_in_write(
        tx,
        peer,
        store,
        current,
        control,
        (current.row.epoch, secret),
        decision,
    )
}

fn bind_epoch_in_write(
    tx: &redb::WriteTransaction,
    peer: AccountId,
    store: StoreId,
    current: &CurrentControlImage,
    control: &ClientStoreControlRow,
    source: (u32, MailboxSecret),
    decision: CanonicalBytes<hub_core::mailbox::grants::GrantUpdate, 219>,
) -> MailboxResult<()> {
    let account = current.row.account;
    let (epoch, secret) = source;
    let roster = tx
        .open_table(schema::MAILBOX_STORE_CONTROL)?
        .get(owner::store_key(account, store).as_slice())?
        .map(|v| v.value().to_vec())
        .ok_or(MailboxError::StateChanged)?;
    if roster != encode_canonical_body(control)? {
        return Err(MailboxError::StateChanged);
    }
    let update = decision.decode()?;
    if update.kind != GrantKind::WRITE {
        return Err(MailboxError::InvalidInput("owned write grant required"));
    }
    let grant = decode_canonical_body::<Grant>(update.payload.as_slice())?;
    if update.id != secret.grant_id(store, control.roster.decode()?.allocation, peer)?
        || update.ext.allocation_tag != Some(*secret.grant_tag(store, peer)?)
        || grant.write_key
            != secret
                .grant_write_key(store, peer, grant.revision)?
                .public_key()
                .into_bytes()
        || !matches!(grant.state, GrantState::ACTIVE | GrantState::REVOKED)
    {
        return Err(MailboxError::InvalidInput("owned grant derivation"));
    }

    let bytes = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(owner::owner_key(account).as_slice())?
        .map(|v| v.value().to_vec())
        .ok_or(MailboxError::StateChanged)?;
    if *blake3::hash(&bytes).as_bytes() != current.fingerprint {
        return Err(MailboxError::StateChanged);
    }
    let key = binding_key(account, store, update.id);
    let old = tx
        .open_table(schema::MAILBOX_OWN_GRANTS)?
        .get(key.as_slice())?
        .map(|v| decode_canonical_body::<ClientGrantOwnerRow>(v.value()))
        .transpose()?;
    if old
        .as_ref()
        .is_some_and(|old| old.account != account || old.store != store || old.grant != update.id)
    {
        return Err(MailboxError::Integrity("owned grant binding identity"));
    }
    if old.as_ref().is_some_and(|old| old.peer != peer) {
        return Err(MailboxError::Conflict);
    }
    let row = ClientGrantOwnerRow {
        account,
        store,
        grant: update.id,
        peer,
        epoch,
        decision,
        ext: old.map_or_else(Default::default, |v| v.ext),
    };
    owner::merge_grant_decisions(
        tx,
        account,
        &hub_core::mailbox::grants::StoreGrantState {
            store_id: store,
            updates: hub_core::bounded::BoundedVec::new(vec![row.decision.clone()])
                .map_err(|_| MailboxError::Integrity("owned grant update"))?,
            ext: Default::default(),
        },
    )?;
    let retained = tx
        .open_table(schema::MAILBOX_OWN_GRANTS)?
        .get(owner::grant_decision_key(account, store, GrantKind::WRITE, update.id).as_slice())?
        .map(|v| v.value().to_vec())
        .ok_or(MailboxError::StateChanged)?;
    if retained != row.decision.as_bytes() {
        return Err(MailboxError::StateChanged);
    }
    persistence::put(
        tx,
        schema::MAILBOX_OWN_GRANTS,
        &key,
        &encode_canonical_body(&row)?,
    )?;

    Ok(())
}

fn binding_key(account: AccountId, store: StoreId, grant: GrantId) -> Vec<u8> {
    [
        b"binding/".as_slice(),
        account.as_bytes(),
        store.as_bytes(),
        grant.as_bytes(),
    ]
    .concat()
}
