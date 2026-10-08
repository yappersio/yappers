//! Durable sealed restore staging. Pending credentials never authorize a device.
use crate::{Store, StoreError, StoreResult, schema};
use hub_core::ids::{AccountId, DeviceId, IrohEndpointId};
use hub_crypto::{VaultRecord, VaultRecordKind};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};
use serde::{Deserialize, Serialize};

const KEY: &[u8] = b"pending";
const MAX_JOURNAL_BYTES: usize = 512 * 1024;
#[cfg(test)]
thread_local! { static FAIL_AFTER_JOURNAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccountRestoreJournalPhase {
    Pending,
    FetchingHistory,
    AuthorizingDevice,
    Activating,
    Ready,
    Incomplete,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccountRestoreJournalReason {
    MailboxUnavailable,
    HistoryNotFound,
    Unsupported,
    InvalidHistory,
    DiscoveryUnavailable,
    ActivationFailed,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRestoreJournalStatus {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub endpoint_id: IrohEndpointId,
    pub attempt_generation: u64,
    pub phase: AccountRestoreJournalPhase,
    pub reason: Option<AccountRestoreJournalReason>,
    pub retry_at_ms: Option<u64>,
    pub retrying: bool,
}

#[derive(Clone)]
pub struct PendingAccountRestore {
    root_vault: VaultRecord,
    device_vault: VaultRecord,
    status: AccountRestoreJournalStatus,
    nonce: [u8; 32],
}
impl PendingAccountRestore {
    pub fn new(
        root_vault: VaultRecord,
        device_vault: VaultRecord,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        endpoint_id: IrohEndpointId,
        nonce: [u8; 32],
    ) -> StoreResult<Self> {
        let value = Self {
            root_vault,
            device_vault,
            nonce,
            status: AccountRestoreJournalStatus {
                account_id,
                device_id,
                device_generation,
                endpoint_id,
                attempt_generation: 1,
                phase: AccountRestoreJournalPhase::Pending,
                reason: None,
                retry_at_ms: None,
                retrying: false,
            },
        };
        value.validate()?;
        Ok(value)
    }
    pub fn root_vault(&self) -> &VaultRecord {
        &self.root_vault
    }
    pub fn device_vault(&self) -> &VaultRecord {
        &self.device_vault
    }
    pub fn status(&self) -> &AccountRestoreJournalStatus {
        &self.status
    }
    pub fn nonce(&self) -> [u8; 32] {
        self.nonce
    }
    fn validate(&self) -> StoreResult<()> {
        if self.root_vault.kind() != VaultRecordKind::Root
            || self.device_vault.kind() != VaultRecordKind::Device
            || self.root_vault.account_id() != self.status.account_id
            || self.device_vault.account_id() != self.status.account_id
            || self.status.account_id.as_bytes() == &[0; 32]
            || self.status.device_id.as_bytes() == &[0; 32]
            || self.status.endpoint_id.as_bytes() == &[0; 32]
            || self.status.device_generation == 0
            || self.nonce == [0; 32]
            || self.status.attempt_generation == 0
        {
            return Err(StoreError::IdentityInitCorrupt(
                "invalid pending restore selectors",
            ));
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
struct Journal {
    version: u16,
    root: Vec<u8>,
    device: Vec<u8>,
    status: AccountRestoreJournalStatus,
    nonce: [u8; 32],
}
fn encode(pending: &PendingAccountRestore) -> StoreResult<Vec<u8>> {
    pending.validate()?;
    let value = Journal {
        version: 1,
        root: pending
            .root_vault
            .encode()
            .map_err(StoreError::VaultCodec)?,
        device: pending
            .device_vault
            .encode()
            .map_err(StoreError::VaultCodec)?,
        status: pending.status.clone(),
        nonce: pending.nonce,
    };
    let bytes = postcard::to_allocvec(&value)
        .map_err(|_| StoreError::IdentityInitCorrupt("restore journal encode"))?;
    if bytes.len() > MAX_JOURNAL_BYTES {
        return Err(StoreError::IdentityInitCorrupt("restore journal too large"));
    }
    Ok(bytes)
}
fn decode(bytes: &[u8]) -> StoreResult<PendingAccountRestore> {
    if bytes.len() > MAX_JOURNAL_BYTES {
        return Err(StoreError::IdentityInitCorrupt("restore journal too large"));
    }
    let journal: Journal = postcard::from_bytes(bytes)
        .map_err(|_| StoreError::IdentityInitCorrupt("restore journal decode"))?;
    if journal.version != 1 {
        return Err(StoreError::IdentityInitCorrupt("restore journal version"));
    }
    let value = PendingAccountRestore {
        root_vault: VaultRecord::decode(&journal.root).map_err(StoreError::VaultCodec)?,
        device_vault: VaultRecord::decode(&journal.device).map_err(StoreError::VaultCodec)?,
        status: journal.status,
        nonce: journal.nonce,
    };
    value.validate()?;
    Ok(value)
}

impl Store {
    pub fn pending_restore_material(&self) -> StoreResult<Option<PendingAccountRestore>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::PENDING_ACCOUNT_RESTORE)?;
        if table.len()? > 1 {
            return Err(StoreError::IdentityInitCorrupt("multiple pending restores"));
        }
        table.get(KEY)?.map(|row| decode(row.value())).transpose()
    }
    pub fn pending_account_restore(&self) -> StoreResult<Option<AccountRestoreJournalStatus>> {
        Ok(self
            .pending_restore_material()?
            .map(|pending| pending.status))
    }
    pub fn stage_account_restore(
        &self,
        pending: &PendingAccountRestore,
    ) -> StoreResult<AccountRestoreJournalStatus> {
        let bytes = encode(pending)?;
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::account_backup::ensure_absent(self)?;
        if crate::identity_init::current_identity_marker(self)?.is_some() {
            return Err(StoreError::IdentityInitConflict);
        }
        if let Some(existing) = self.pending_restore_material()? {
            if encode(&existing)? != bytes {
                return Err(StoreError::IdentityInitConflict);
            }
        } else {
            if self.vault().has_any_records()? || crate::identity_init::has_pending_install(self)? {
                return Err(StoreError::IdentityInitConflict);
            }
            let mut write = self.database().begin_write()?;
            crate::relationship::durable_write(&mut write).map_err(|error| match error {
                crate::RelationshipStoreError::Store(error) => error,
                _ => StoreError::IdentityInitCorrupt("restore durability"),
            })?;
            write
                .open_table(schema::PENDING_ACCOUNT_RESTORE)?
                .insert(KEY, bytes.as_slice())?;
            write.commit()?;
        }
        #[cfg(test)]
        if FAIL_AFTER_JOURNAL.with(|fail| fail.replace(false)) {
            return Err(StoreError::IdentityInitCorrupt(
                "injected failure after restore journal commit",
            ));
        }
        recover_pending(self)?;
        Ok(pending.status.clone())
    }
    pub fn update_account_restore(
        &self,
        expected_generation: u64,
        phase: AccountRestoreJournalPhase,
        reason: Option<AccountRestoreJournalReason>,
        retry_at_ms: Option<u64>,
        retrying: bool,
    ) -> StoreResult<AccountRestoreJournalStatus> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut write = self.database().begin_write()?;
        crate::relationship::durable_write(&mut write).map_err(|error| match error {
            crate::RelationshipStoreError::Store(error) => error,
            _ => StoreError::IdentityInitCorrupt("restore durability"),
        })?;
        let mut table = write.open_table(schema::PENDING_ACCOUNT_RESTORE)?;
        let mut pending = table
            .get(KEY)?
            .map(|row| decode(row.value()))
            .transpose()?
            .ok_or(StoreError::IdentityInitConflict)?;
        if pending.status.attempt_generation != expected_generation
            || pending.status.phase == AccountRestoreJournalPhase::Ready
        {
            return Err(StoreError::IdentityInitConflict);
        }
        if phase == AccountRestoreJournalPhase::Ready {
            return Err(StoreError::IdentityInitConflict);
        }
        pending.status.attempt_generation = pending
            .status
            .attempt_generation
            .checked_add(1)
            .ok_or(StoreError::IdentityInitConflict)?;
        pending.status.phase = phase;
        pending.status.reason = reason;
        pending.status.retry_at_ms = retry_at_ms;
        pending.status.retrying = retrying;
        table.insert(KEY, encode(&pending)?.as_slice())?;
        drop(table);
        write.commit()?;
        Ok(pending.status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
        VaultPassword,
    };
    struct Entropy(u8);
    impl EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }
    #[test]
    fn sealed_restore_stages_without_authority_survives_restart_and_rejects_stale_attempts() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let mut entropy = Entropy(20);
        let words = AccountMnemonic::generate(&mut entropy).unwrap();
        let root = words.derive_root_signing_key().unwrap();
        let account = root.account_id();
        let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let endpoint = IrohEndpointSecret::generate(&mut entropy).unwrap();
        let password = VaultPassword::new("pending-restore-test");
        let root_vault = VaultRecord::seal_root_password(&words, &password, &mut entropy).unwrap();
        let device_vault =
            VaultRecord::seal_device_password(account, &device, &endpoint, &password, &mut entropy)
                .unwrap();
        let pending = PendingAccountRestore::new(
            root_vault,
            device_vault,
            account,
            device.device_id(),
            1,
            IrohEndpointId::from_bytes([7; 32]),
            [8; 32],
        )
        .unwrap();
        FAIL_AFTER_JOURNAL.with(|fail| fail.set(true));
        assert!(store.stage_account_restore(&pending).is_err());
        assert!(
            !store.vault().has_any_records().unwrap(),
            "the injected crash precedes any vault file"
        );
        assert!(
            store.account_backup().begin(account).is_err(),
            "a staged DB journal excludes creation backup ownership before vault files exist"
        );
        assert!(
            store
                .begin_pairing_attempt(hub_core::ids::PairingSessionId::from_bytes([11; 16]))
                .is_err()
        );
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([7; 32]),
                hub_core::ids::MailboxInboxId::from_bytes([12; 32]),
                hub_core::governance::GovernanceRefs::new(vec![]).unwrap(),
                0,
            )
            .unwrap();
        let fresh = crate::InitialIdentity::new(
            pending.root_vault().clone(),
            pending.device_vault().clone(),
            authorization,
        )
        .unwrap();
        assert!(
            store.install_initial_identity(&fresh).is_err(),
            "CREATE cannot race a committed restore with missing vault files"
        );
        let status = store.stage_account_restore(&pending).unwrap();
        assert_eq!(store.stage_account_restore(&pending).unwrap(), status);
        assert!(store.local_identity().unwrap().is_none());
        assert!(store.governance().frontier(account).unwrap().is_empty());
        assert!(
            store
                .manifests()
                .list_trusted_page(account, None, 10)
                .unwrap()
                .manifests
                .is_empty()
        );
        let changed = store
            .update_account_restore(
                1,
                AccountRestoreJournalPhase::Incomplete,
                Some(AccountRestoreJournalReason::MailboxUnavailable),
                Some(1000),
                true,
            )
            .unwrap();
        assert_eq!(changed.attempt_generation, 2);
        assert!(
            store
                .update_account_restore(
                    1,
                    AccountRestoreJournalPhase::AuthorizingDevice,
                    None,
                    None,
                    false
                )
                .is_err()
        );
        assert!(
            store
                .update_account_restore(2, AccountRestoreJournalPhase::Ready, None, None, false)
                .is_err(),
            "status transitions alone cannot authorize readiness"
        );
        let restored = store.pending_restore_material().unwrap().unwrap();
        assert_eq!(
            restored.root_vault().encode().unwrap(),
            pending.root_vault().encode().unwrap()
        );
        assert_eq!(
            restored.device_vault().encode().unwrap(),
            pending.device_vault().encode().unwrap()
        );
        drop(store);
        let reopened = Store::open(Some(dir.path())).unwrap();
        let mut stopped = changed;
        stopped.retrying = false;
        assert_eq!(reopened.pending_account_restore().unwrap(), Some(stopped));
        assert!(reopened.local_identity().unwrap().is_none());
        let mut other = pending.clone();
        other.nonce[0] ^= 1;
        assert!(reopened.stage_account_restore(&other).is_err());
        assert!(reopened.governance().frontier(account).unwrap().is_empty());
        let other_dir = tempfile::tempdir().unwrap();
        let other_store = Store::open(Some(other_dir.path())).unwrap();
        other_store.account_backup().begin(account).unwrap();
        assert!(
            other_store.stage_account_restore(&pending).is_err(),
            "creation backup ownership excludes restore staging symmetrically"
        );
        assert!(other_store.pending_account_restore().unwrap().is_none());
    }
}
pub(crate) fn recover_pending(store: &Store) -> StoreResult<()> {
    let Some(pending) = store.pending_restore_material()? else {
        return Ok(());
    };
    crate::identity_init::ensure_vault(store, &pending.root_vault)?;
    crate::identity_init::ensure_vault(store, &pending.device_vault)?;
    if pending.status.retrying {
        let mut stopped = pending;
        stopped.status.retrying = false;
        let write = store.database().begin_write()?;
        write
            .open_table(schema::PENDING_ACCOUNT_RESTORE)?
            .insert(KEY, encode(&stopped)?.as_slice())?;
        write.commit()?;
    }
    Ok(())
}
