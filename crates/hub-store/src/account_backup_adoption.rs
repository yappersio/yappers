//! P-ACCOUNT-BACKUP: the crash-safe journal of one pending backup-file adoption per account.
//!
//! The journal keeps the exact root-signed encrypted file, never plaintext, so an adoption a
//! crash or restart interrupted resumes from the same bytes once the root is unlocked again.
//! Every adoption step is an idempotent merge of original signed records, so resuming repeats
//! finished steps harmlessly. A row grants nothing: adoption verifies the file again.
//!
//! An adoption into the open account journals its exact file through `begin`. Friend offers
//! use `offer` and the person's own restore file picks use `pick`, each keeping the newest
//! verified copy in one transaction. An explicitly confirmed older restore file uses
//! `confirm_older_selection`, bound to the exact newer row shown in its warning; that choice
//! then stands for the restore: no friend's offer replaces it, only the person's own next pick
//! does. No operation affects a remote copy.
use hub_core::{account_backup::AccountBackupVersion, ids::AccountId};
use hub_crypto::account_backup::verify_account_backup;
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

/// u16 format, u64 counter, device id, ciphertext hash, then the exact file bytes.
const HEADER_BYTES: usize = 2 + 8 + 32 + 32;
/// The row format of a copy the journal holds by the default newest-copy rule.
const NEWEST_ROW_FORMAT: u16 = 1;
/// The row format of an older copy the person chose explicitly, past the warning.
const CHOSEN_ROW_FORMAT: u16 = 2;

#[derive(Debug, thiserror::Error)]
pub enum AccountBackupAdoptionError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("account backup file is not a verified backup of this account")]
    Unverified,
}

/// One unfinished adoption: the verified file it started from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingAccountBackupAdoption {
    pub backup_version: AccountBackupVersion,
    pub ciphertext_hash: [u8; 32],
    blob: Vec<u8>,
    chosen: bool,
}

impl PendingAccountBackupAdoption {
    pub fn blob(&self) -> &[u8] {
        &self.blob
    }

    /// Whether the person chose this older copy explicitly, past the warning: it stands for the
    /// restore against any newer copy a friend serves.
    #[must_use]
    pub const fn chosen(&self) -> bool {
        self.chosen
    }
}

/// What [`AccountBackupAdoptionRepository::offer`] did with a served copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountBackupOffer {
    /// No readable row was held: the copy is journaled now.
    Started,
    /// An older copy was held: this one replaced it.
    Replaced,
    /// This exact copy is held already.
    AlreadyHeld,
    /// A copy of a higher version is held, and stays.
    HeldNewer,
    /// A copy of the same version under another ciphertext is held, and stays.
    HeldConflicting,
    /// An older copy the person chose explicitly is held, and stays for the restore.
    HeldChosen,
}

impl AccountBackupOffer {
    /// Whether the offered copy is the one the journal holds now because of this offer.
    #[must_use]
    pub const fn journaled(self) -> bool {
        matches!(self, Self::Started | Self::Replaced)
    }
}

pub struct AccountBackupAdoptionRepository<'store> {
    store: &'store Store,
}

impl Store {
    pub fn account_backup_adoptions(&self) -> AccountBackupAdoptionRepository<'_> {
        AccountBackupAdoptionRepository { store: self }
    }
}

impl AccountBackupAdoptionRepository<'_> {
    /// The unfinished adoption of `owner`, if any. A row this build cannot read, or one whose
    /// file no longer verifies, reads as none: the next import replaces it, and startup never
    /// fails on it.
    pub fn pending(
        &self,
        owner: AccountId,
    ) -> Result<Option<PendingAccountBackupAdoption>, AccountBackupAdoptionError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
            .map_err(StoreError::from)?;
        let Some(row) = table
            .get(owner.as_bytes().as_slice())
            .map_err(StoreError::from)?
        else {
            return Ok(None);
        };
        Ok(decode(owner, row.value()))
    }

    /// Durably records the exact file of an adoption before any record is merged. Default
    /// restore selection uses `offer`; deliberate older selection uses the warned-row CAS.
    /// The file must verify as `owner`'s root-signed backup.
    pub fn begin(
        &self,
        owner: AccountId,
        blob: &[u8],
    ) -> Result<PendingAccountBackupAdoption, AccountBackupAdoptionError> {
        let (pending, value) = prepare(owner, blob, NEWEST_ROW_FORMAT)?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable(&mut write)?;
        write
            .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
            .map_err(StoreError::from)?
            .insert(owner.as_bytes().as_slice(), value.as_slice())
            .map_err(StoreError::from)?;
        write.commit().map_err(StoreError::from)?;
        Ok(pending)
    }

    /// An explicitly confirmed older local file replaces only the exact copy shown in the
    /// warning. A concurrent newer offer, completed adoption or conflicting copy invalidates
    /// that confirmation. The chosen copy then stands for the restore: `offer` keeps it against
    /// newer copies, and only the person's own next `pick` replaces it. This changes only the
    /// local pending journal, never a friend's copy.
    pub fn confirm_older_selection(
        &self,
        owner: AccountId,
        expected_ciphertext_hash: [u8; 32],
        blob: &[u8],
    ) -> Result<Option<PendingAccountBackupAdoption>, AccountBackupAdoptionError> {
        let (selected, value) = prepare(owner, blob, CHOSEN_ROW_FORMAT)?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable(&mut write)?;
        let replaced = {
            let mut table = write
                .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
                .map_err(StoreError::from)?;
            let held = table
                .get(owner.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .and_then(|row| decode(owner, row.value()));
            let matches = held.is_some_and(|held| {
                held.ciphertext_hash == expected_ciphertext_hash
                    && selected.backup_version < held.backup_version
            });
            if matches {
                table
                    .insert(owner.as_bytes().as_slice(), value.as_slice())
                    .map_err(StoreError::from)?;
            }
            matches
        };
        if replaced {
            write.commit().map_err(StoreError::from)?;
            Ok(Some(selected))
        } else {
            write.abort().map_err(StoreError::from)?;
            Ok(None)
        }
    }

    /// A copy of `owner`'s backup a friend served during a restore: journaled only over no
    /// readable row or an older one, as the newest valid copy wins, and never over an older copy
    /// the person chose explicitly. The held row is read and replaced in one write transaction,
    /// so concurrent offers keep the newest copy whatever order they commit in. The same version
    /// under another ciphertext never replaces the held copy. The file must verify as `owner`'s
    /// root-signed backup.
    pub fn offer(
        &self,
        owner: AccountId,
        blob: &[u8],
    ) -> Result<AccountBackupOffer, AccountBackupAdoptionError> {
        self.journal_newest(owner, blob, true)
    }

    /// A restore file the person picked: the newest valid copy wins as with [`Self::offer`],
    /// and a newer pick also replaces an older copy the person chose earlier -- the pick is the
    /// person's new choice. An older pick keeps the held copy; its warning then offers
    /// [`Self::confirm_older_selection`].
    pub fn pick(
        &self,
        owner: AccountId,
        blob: &[u8],
    ) -> Result<AccountBackupOffer, AccountBackupAdoptionError> {
        self.journal_newest(owner, blob, false)
    }

    fn journal_newest(
        &self,
        owner: AccountId,
        blob: &[u8],
        keep_chosen: bool,
    ) -> Result<AccountBackupOffer, AccountBackupAdoptionError> {
        let (offered, value) = prepare(owner, blob, NEWEST_ROW_FORMAT)?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable(&mut write)?;
        let outcome = {
            let mut table = write
                .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
                .map_err(StoreError::from)?;
            let held = table
                .get(owner.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .and_then(|row| decode(owner, row.value()));
            let outcome = match held {
                None => AccountBackupOffer::Started,
                Some(held) if held.chosen && keep_chosen => {
                    if held.ciphertext_hash == offered.ciphertext_hash {
                        AccountBackupOffer::AlreadyHeld
                    } else {
                        AccountBackupOffer::HeldChosen
                    }
                }
                Some(held) if held.backup_version < offered.backup_version => {
                    AccountBackupOffer::Replaced
                }
                Some(held) if held.backup_version > offered.backup_version => {
                    AccountBackupOffer::HeldNewer
                }
                Some(held) if held.ciphertext_hash == offered.ciphertext_hash => {
                    AccountBackupOffer::AlreadyHeld
                }
                Some(_) => AccountBackupOffer::HeldConflicting,
            };
            if outcome.journaled() {
                table
                    .insert(owner.as_bytes().as_slice(), value.as_slice())
                    .map_err(StoreError::from)?;
            }
            outcome
        };
        if outcome.journaled() {
            write.commit().map_err(StoreError::from)?;
        } else {
            write.abort().map_err(StoreError::from)?;
        }
        Ok(outcome)
    }

    /// Ends the adoption of the file with `ciphertext_hash`. A row of another file -- a newer
    /// import that replaced it meanwhile -- stays. Returns whether a row was removed.
    pub fn finish(
        &self,
        owner: AccountId,
        ciphertext_hash: [u8; 32],
    ) -> Result<bool, AccountBackupAdoptionError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable(&mut write)?;
        let removed = {
            let mut table = write
                .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
                .map_err(StoreError::from)?;
            let matches = match table
                .get(owner.as_bytes().as_slice())
                .map_err(StoreError::from)?
            {
                // An unreadable row is dropped too: it can never resume.
                Some(row) => decode(owner, row.value())
                    .is_none_or(|pending| pending.ciphertext_hash == ciphertext_hash),
                None => false,
            };
            if matches {
                table
                    .remove(owner.as_bytes().as_slice())
                    .map_err(StoreError::from)?;
            }
            matches
        };
        write.commit().map_err(StoreError::from)?;
        Ok(removed)
    }
}

/// Verifies `blob` as `owner`'s backup and encodes its journal row in `format`, before any
/// transaction.
fn prepare(
    owner: AccountId,
    blob: &[u8],
    format: u16,
) -> Result<(PendingAccountBackupAdoption, Vec<u8>), AccountBackupAdoptionError> {
    let verified =
        verify_account_backup(blob, owner).map_err(|_| AccountBackupAdoptionError::Unverified)?;
    let unsigned = &verified.envelope().unsigned;
    let pending = PendingAccountBackupAdoption {
        backup_version: unsigned.metadata.backup_version,
        ciphertext_hash: unsigned.ciphertext_hash,
        blob: blob.to_vec(),
        chosen: format == CHOSEN_ROW_FORMAT,
    };
    let mut value = Vec::with_capacity(HEADER_BYTES + blob.len());
    value.extend_from_slice(&format.to_be_bytes());
    value.extend_from_slice(&pending.backup_version.counter.to_be_bytes());
    value.extend_from_slice(pending.backup_version.author_device_id.as_bytes());
    value.extend_from_slice(&pending.ciphertext_hash);
    value.extend_from_slice(blob);
    Ok((pending, value))
}

fn durable(write: &mut redb::WriteTransaction) -> Result<(), AccountBackupAdoptionError> {
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}

fn decode(owner: AccountId, bytes: &[u8]) -> Option<PendingAccountBackupAdoption> {
    if bytes.len() <= HEADER_BYTES {
        return None;
    }
    let chosen = match u16::from_be_bytes([bytes[0], bytes[1]]) {
        NEWEST_ROW_FORMAT => false,
        CHOSEN_ROW_FORMAT => true,
        _ => return None,
    };
    let blob = &bytes[HEADER_BYTES..];
    let verified = verify_account_backup(blob, owner).ok()?;
    let unsigned = &verified.envelope().unsigned;
    let counter = u64::from_be_bytes(bytes[2..10].try_into().ok()?);
    let device: [u8; 32] = bytes[10..42].try_into().ok()?;
    let hash: [u8; 32] = bytes[42..74].try_into().ok()?;
    if unsigned.metadata.backup_version.counter != counter
        || unsigned.metadata.backup_version.author_device_id.as_bytes() != &device
        || unsigned.ciphertext_hash != hash
    {
        return None;
    }
    Some(PendingAccountBackupAdoption {
        backup_version: unsigned.metadata.backup_version,
        ciphertext_hash: hash,
        blob: blob.to_vec(),
        chosen,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_backup_test_vectors::{BASE, CONFLICT, NEXT, TIE, hex_blob, owner};

    fn held(store: &Store) -> Option<Vec<u8>> {
        store
            .account_backup_adoptions()
            .pending(owner())
            .unwrap()
            .map(|pending| pending.blob().to_vec())
    }

    /// BE-08: an older copy offered after a newer one -- the order two concurrent restore
    /// offers can commit in -- never replaces it, after a reopen too; a newer copy always does.
    #[test]
    fn offers_keep_the_newest_copy_in_any_commit_order_and_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let (base, tie, next) = (hex_blob(BASE), hex_blob(TIE), hex_blob(NEXT));
        {
            let store = Store::open(Some(dir.path())).unwrap();
            let offers = store.account_backup_adoptions();
            assert_eq!(
                offers.offer(owner(), &next).unwrap(),
                AccountBackupOffer::Started
            );
            for older in [&base, &tie] {
                assert_eq!(
                    offers.offer(owner(), older).unwrap(),
                    AccountBackupOffer::HeldNewer
                );
            }
            assert_eq!(held(&store), Some(next.clone()));
        }
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(held(&store), Some(next.clone()));

        // The other order: each newer version replaces the held one. The same counter by a
        // higher device id is a higher version.
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let offers = store.account_backup_adoptions();
        assert_eq!(
            offers.offer(owner(), &base).unwrap(),
            AccountBackupOffer::Started
        );
        for newer in [&tie, &next] {
            assert_eq!(
                offers.offer(owner(), newer).unwrap(),
                AccountBackupOffer::Replaced
            );
            assert_eq!(held(&store).as_ref(), Some(newer));
        }
    }

    /// BE-08: the same copy again is already held; the same version under another ciphertext,
    /// a file of another owner and a damaged row are each handled without losing the newest.
    #[test]
    fn offers_of_equal_conflicting_and_foreign_copies_keep_the_held_row() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let offers = store.account_backup_adoptions();
        let (base, conflict) = (hex_blob(BASE), hex_blob(CONFLICT));
        assert_eq!(
            offers.offer(owner(), &base).unwrap(),
            AccountBackupOffer::Started
        );
        assert_eq!(
            offers.offer(owner(), &base).unwrap(),
            AccountBackupOffer::AlreadyHeld
        );
        assert_eq!(
            offers.offer(owner(), &conflict).unwrap(),
            AccountBackupOffer::HeldConflicting
        );
        assert_eq!(held(&store), Some(base.clone()));
        let other = AccountId::from_bytes([9; 32]);
        assert!(matches!(
            offers.offer(other, &base),
            Err(AccountBackupAdoptionError::Unverified)
        ));
        assert_eq!(offers.pending(other).unwrap(), None);
        assert_eq!(held(&store), Some(base.clone()));

        // A damaged row reads as none, so an offer takes its place.
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
            .unwrap()
            .insert(owner().as_bytes().as_slice(), &[0, 1, 2][..])
            .unwrap();
        write.commit().unwrap();
        assert_eq!(
            offers.offer(owner(), &conflict).unwrap(),
            AccountBackupOffer::Started
        );
        assert_eq!(held(&store), Some(conflict));
    }

    /// The explicit manual-import contract: a picked file replaces any held row, older or
    /// newer; a newer served copy then replaces the pick, an older one does not.
    #[test]
    fn a_picked_file_replaces_any_held_copy_and_offers_still_compare_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let adoptions = store.account_backup_adoptions();
        let (base, tie, next) = (hex_blob(BASE), hex_blob(TIE), hex_blob(NEXT));
        assert_eq!(
            adoptions.offer(owner(), &next).unwrap(),
            AccountBackupOffer::Started
        );
        adoptions.begin(owner(), &base).unwrap();
        assert_eq!(held(&store), Some(base.clone()));
        assert_eq!(
            adoptions.offer(owner(), &base).unwrap(),
            AccountBackupOffer::AlreadyHeld
        );
        assert_eq!(
            adoptions.offer(owner(), &tie).unwrap(),
            AccountBackupOffer::Replaced
        );
        assert_eq!(held(&store), Some(tie));
    }

    /// A warned, confirmed older choice stands for its restore: a newer or a still newer copy a
    /// friend serves is kept out, after a reopen too. The person's own newer pick replaces the
    /// choice, and friends' newer copies replace that pick again.
    #[test]
    fn a_confirmed_older_choice_stands_against_offers_until_the_person_picks_again() {
        let dir = tempfile::tempdir().unwrap();
        let (base, tie, next) = (hex_blob(BASE), hex_blob(TIE), hex_blob(NEXT));
        {
            let store = Store::open(Some(dir.path())).unwrap();
            let adoptions = store.account_backup_adoptions();
            assert_eq!(
                adoptions.offer(owner(), &tie).unwrap(),
                AccountBackupOffer::Started
            );
            let shown = adoptions.pending(owner()).unwrap().unwrap();
            assert!(!shown.chosen());
            let chosen = adoptions
                .confirm_older_selection(owner(), shown.ciphertext_hash, &base)
                .unwrap()
                .unwrap();
            assert!(chosen.chosen());
            for newer in [&tie, &next] {
                assert_eq!(
                    adoptions.offer(owner(), newer).unwrap(),
                    AccountBackupOffer::HeldChosen
                );
            }
            assert_eq!(
                adoptions.offer(owner(), &base).unwrap(),
                AccountBackupOffer::AlreadyHeld
            );
            assert_eq!(held(&store), Some(base.clone()));
        }
        let store = Store::open(Some(dir.path())).unwrap();
        let adoptions = store.account_backup_adoptions();
        assert!(adoptions.pending(owner()).unwrap().unwrap().chosen());
        assert_eq!(
            adoptions.offer(owner(), &next).unwrap(),
            AccountBackupOffer::HeldChosen
        );
        assert_eq!(
            adoptions.pick(owner(), &tie).unwrap(),
            AccountBackupOffer::Replaced
        );
        assert!(!adoptions.pending(owner()).unwrap().unwrap().chosen());
        assert_eq!(
            adoptions.offer(owner(), &next).unwrap(),
            AccountBackupOffer::Replaced
        );
        assert_eq!(held(&store), Some(next));
    }

    #[test]
    fn journal_survives_restart_and_finishes_only_its_own_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let base = hex_blob(BASE);
        let next = hex_blob(NEXT);
        assert_eq!(
            store.account_backup_adoptions().pending(owner()).unwrap(),
            None
        );
        let started = store
            .account_backup_adoptions()
            .begin(owner(), &base)
            .unwrap();
        assert_eq!(started.blob(), base.as_slice());
        drop(store);
        // A crash after begin: the same verified bytes are found after reopening.
        let store = Store::open(Some(dir.path())).unwrap();
        let pending = store
            .account_backup_adoptions()
            .pending(owner())
            .unwrap()
            .unwrap();
        assert_eq!(pending, started);
        // A newer import replaces the row; finishing the older file leaves it.
        let replaced = store
            .account_backup_adoptions()
            .begin(owner(), &next)
            .unwrap();
        assert!(
            !store
                .account_backup_adoptions()
                .finish(owner(), started.ciphertext_hash)
                .unwrap()
        );
        assert_eq!(
            store.account_backup_adoptions().pending(owner()).unwrap(),
            Some(replaced.clone())
        );
        assert!(
            store
                .account_backup_adoptions()
                .finish(owner(), replaced.ciphertext_hash)
                .unwrap()
        );
        assert_eq!(
            store.account_backup_adoptions().pending(owner()).unwrap(),
            None
        );
    }

    #[test]
    fn unverified_files_are_never_journaled_and_damaged_rows_read_as_none() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let mut tampered = hex_blob(BASE);
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(matches!(
            store.account_backup_adoptions().begin(owner(), &tampered),
            Err(AccountBackupAdoptionError::Unverified)
        ));
        let other = AccountId::from_bytes([9; 32]);
        assert!(matches!(
            store
                .account_backup_adoptions()
                .begin(other, &hex_blob(BASE)),
            Err(AccountBackupAdoptionError::Unverified)
        ));
        assert_eq!(
            store.account_backup_adoptions().pending(owner()).unwrap(),
            None
        );
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
            .unwrap()
            .insert(owner().as_bytes().as_slice(), &[0, 1, 2][..])
            .unwrap();
        write.commit().unwrap();
        assert_eq!(
            store.account_backup_adoptions().pending(owner()).unwrap(),
            None
        );
        // A damaged row never blocks a later import, and finishing drops it.
        assert!(
            store
                .account_backup_adoptions()
                .finish(owner(), [0; 32])
                .unwrap()
        );
    }
}
