//! Category-separated sealed sibling entries and cursor commit. Uses the existing
//! parked table and its approved 1,000 rows per category/conversation budget.
use crate::{
    MessageArchiveStoreError, ParkedUnknown, ParkedUnknownCategory, ParkedUnknownKey, Store,
    StoreError, schema,
};
use hub_core::{
    dm_history::{DmHistoryEntry, DmHistoryLogId},
    ids::{AccountId, DeviceId},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource,
    local_history::{LocalHistoryScope, MAX_SEALED_HISTORY_BYTES, SealedLocalHistory},
};
use redb::{ReadableDatabase, ReadableTable};

const HISTORY_PAGE_ROWS: usize = 64;
const HISTORY_PAGE_BYTES: usize = 128 * 1024;
const _: () = assert!(MAX_SEALED_HISTORY_BYTES + 4 <= HISTORY_PAGE_BYTES);
/// Opaque fixed-width raw traversal cursor; no network/log cursor semantics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParkedHistoryCursor([u8; 73]);
pub struct ParkedHistoryPage {
    pub rows: Vec<ParkedUnknown>,
    pub next: Option<ParkedHistoryCursor>,
    pub more: bool,
    pub scanned_rows: usize,
    pub copied_bytes: usize,
}

/// Outside-writer encrypted preparation; metadata is not an authority token.
pub struct PreparedParkedHistory {
    row: ParkedUnknown,
    scope: LocalHistoryScope,
}
impl PreparedParkedHistory {
    pub fn new(
        device: &DeviceKeyBundle,
        scope: LocalHistoryScope,
        entry: &DmHistoryEntry,
        admitted_at_ms: u64,
        format_level: u32,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, MessageArchiveStoreError> {
        if admitted_at_ms == 0 || format_level == 0 || format_level > hub_core::FORMAT_LEVEL {
            return Err(MessageArchiveStoreError::InvalidHistoryRequest);
        }
        let sealed = SealedLocalHistory::seal(device, scope, entry, entropy)?;
        Ok(Self {
            row: ParkedUnknown {
                key: ParkedUnknownKey {
                    category: ParkedUnknownCategory::DirectMessageHistory,
                    peer: scope.peer,
                    parked_at_ms: admitted_at_ms,
                    item: *sealed.item(),
                },
                format_level,
                bytes: sealed.encode()?,
            },
            scope,
        })
    }
}

impl Store {
    /// The entire unknown portion of a validated sibling page and its cursor
    /// commit in one writer. Callers revalidate current authority just before this.
    pub fn park_history_and_record_cursor(
        &self,
        account: AccountId,
        sibling: DeviceId,
        generation: u32,
        log: DmHistoryLogId,
        seq: u64,
        expected_identity: &crate::LocalIdentity,
        expected_authority: &crate::PeerCommitAuthority,
        prepared: Vec<PreparedParkedHistory>,
    ) -> Result<u64, MessageArchiveStoreError> {
        if prepared.len() > hub_core::limits::DM_HISTORY_PAGE_ENTRIES
            || prepared.iter().any(|p| {
                p.scope.account != account
                    || p.scope.sibling_device != sibling
                    || p.scope.sibling_generation != generation
                    || p.scope.log_id != log
                    || p.scope.seq > seq
            })
        {
            return Err(MessageArchiveStoreError::InvalidHistoryRequest);
        }
        // Identity installers/restorers use backup_guard before any writer.
        // Preserve that order; raw marker load never nests a read or vault lock.
        let _identity_guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        crate::message_archive::durable_archive_write(&mut write)?;
        if expected_identity.account_id() != account
            || crate::identity_init::current_identity_marker(self)? != Some(*expected_identity)
            || !expected_authority.matches_in_write(&write, account)?
            || prepared.iter().any(|p| {
                p.scope.local_device != expected_identity.device_id()
                    || p.scope.local_generation != expected_identity.device_generation()
            })
        {
            return Err(MessageArchiveStoreError::PreparedStateChanged);
        }
        for prepared in prepared {
            // Cursor retries retain the first exact logical original instead of
            // accumulating new random ciphertext for the same local opaque item.
            let existing = {
                let table = write
                    .open_table(schema::PARKED_UNKNOWN)
                    .map_err(StoreError::from)?;
                let prefix = [vec![2], prepared.scope.peer.as_bytes().to_vec()].concat();
                let mut found = false;
                let mut count = 0;
                for row in table.range(prefix.as_slice()..).map_err(StoreError::from)? {
                    let (key, value) = row.map_err(StoreError::from)?;
                    if !key.value().starts_with(&prefix) {
                        break;
                    }
                    count += 1;
                    if count > crate::MAX_PARKED_UNKNOWN_PER_PEER + 1 {
                        return Err(MessageArchiveStoreError::InvalidRecord);
                    }
                    if key.value().len() != 73
                        || value.value().len() < 4
                        || value.value().len() > 4 + MAX_SEALED_HISTORY_BYTES
                    {
                        return Err(MessageArchiveStoreError::InvalidRecord);
                    }
                    if key.value()[41..] == prepared.row.key.item {
                        let stored = SealedLocalHistory::decode(&value.value()[4..])?;
                        if stored.scope() != prepared.scope
                            || stored.item() != &prepared.row.key.item
                        {
                            return Err(MessageArchiveStoreError::InvalidRecord);
                        }
                        found = true;
                        break;
                    }
                }
                found
            };
            if !existing {
                crate::parked_unknown::park_in_write(&write, &prepared.row)?;
            }
        }
        let seq = crate::message_archive::record_cursor_in_write(
            &write, account, sibling, generation, log, seq,
        )?;
        write.commit().map_err(StoreError::from)?;
        Ok(seq)
    }

    /// One bounded raw traversal page, including already-current rows in the
    /// scan budget. Admission bounds precede every key/value copy. An error
    /// leaves all originals and the caller's traversal cursor unchanged.
    pub fn parked_history_page(
        &self,
        level: u32,
        after: Option<&ParkedHistoryCursor>,
    ) -> Result<ParkedHistoryPage, MessageArchiveStoreError> {
        use std::ops::Bound;
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::PARKED_UNKNOWN)
            .map_err(StoreError::from)?;
        let lower = after.map_or(Bound::Included(&[2u8][..]), |c| {
            Bound::Excluded(c.0.as_slice())
        });
        let mut page = ParkedHistoryPage {
            rows: Vec::new(),
            next: after.cloned(),
            more: false,
            scanned_rows: 0,
            copied_bytes: 0,
        };
        for entry in table
            .range::<&[u8]>((lower, Bound::Unbounded))
            .map_err(StoreError::from)?
        {
            let (key, value) = entry.map_err(StoreError::from)?;
            if key.value().first() != Some(&2) {
                break;
            }
            if page.scanned_rows == HISTORY_PAGE_ROWS {
                page.more = true;
                break;
            }
            if key.value().len() != 73
                || value.value().len() < 4
                || value.value().len() > 4 + MAX_SEALED_HISTORY_BYTES
            {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            let format_level = u32::from_be_bytes(
                value.value()[..4]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            if format_level < level {
                if page.copied_bytes + value.value().len() > HISTORY_PAGE_BYTES {
                    page.more = true;
                    break;
                }
                let peer = AccountId::from_bytes(
                    key.value()[1..33]
                        .try_into()
                        .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
                );
                page.rows.push(ParkedUnknown {
                    key: ParkedUnknownKey {
                        category: ParkedUnknownCategory::DirectMessageHistory,
                        peer,
                        parked_at_ms: u64::from_be_bytes(
                            key.value()[33..41]
                                .try_into()
                                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
                        ),
                        item: key.value()[41..73]
                            .try_into()
                            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
                    },
                    format_level,
                    bytes: value.value()[4..].to_vec(),
                });
                page.copied_bytes += value.value().len();
            }
            page.next = Some(ParkedHistoryCursor(
                key.value()
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            ));
            page.scanned_rows += 1;
        }
        Ok(page)
    }

    /// Exact-row CAS protects originals from a concurrent page or restart. An
    /// applied entry removes only this original; still-unknown raises only it.
    pub fn settle_parked_history(
        &self,
        row: &ParkedUnknown,
        applied: bool,
        level: u32,
        expected_identity: &crate::LocalIdentity,
        expected_authority: &crate::PeerCommitAuthority,
    ) -> Result<(), MessageArchiveStoreError> {
        if row.key.category != ParkedUnknownCategory::DirectMessageHistory
            || level < row.format_level
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let _identity_guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        crate::message_archive::durable_archive_write(&mut write)?;
        if crate::identity_init::current_identity_marker(self)? != Some(*expected_identity)
            || !expected_authority.matches_in_write(&write, expected_identity.account_id())?
        {
            return Err(MessageArchiveStoreError::PreparedStateChanged);
        }
        {
            let mut table = write
                .open_table(schema::PARKED_UNKNOWN)
                .map_err(StoreError::from)?;
            let key = row.key.encode();
            let expected = crate::parked_unknown::encode_value(row.format_level, &row.bytes);
            if table
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .is_none_or(|v| v.value() != expected.as_slice())
            {
                return Err(MessageArchiveStoreError::PreparedStateChanged);
            }
            if applied {
                table.remove(key.as_slice()).map_err(StoreError::from)?;
            } else {
                table
                    .insert(
                        key.as_slice(),
                        crate::parked_unknown::encode_value(level, &row.bytes).as_slice(),
                    )
                    .map_err(StoreError::from)?;
            }
        }
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        bounded::BoundedBytes,
        dm_history::{DM_HISTORY_ENTRY_PAYLOAD_BYTES, DmHistoryEntryKind},
        ids::IrohEndpointId,
    };
    struct Entropy(u64);
    impl EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), hub_crypto::EntropyError> {
            self.0 += 1;
            for (i, byte) in bytes.iter_mut().enumerate() {
                *byte = self.0.to_be_bytes()[i % 8].wrapping_add(i as u8);
            }
            Ok(())
        }
    }
    fn account() -> AccountId {
        static ACCOUNT: std::sync::OnceLock<AccountId> = std::sync::OnceLock::new();
        *ACCOUNT.get_or_init(|| hub_crypto::AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap().derive_root_signing_key().unwrap().account_id())
    }
    fn install(store: &Store, device: &DeviceKeyBundle) {
        use hub_core::{governance::GovernanceRefs, ids::MailboxInboxId};
        use hub_crypto::{AccountMnemonic, IrohEndpointSecret, VaultPassword, VaultRecord};
        let mnemonic = AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap();
        let root = mnemonic.derive_root_signing_key().unwrap();
        let endpoint = IrohEndpointSecret::from_bytes([6; 32]);
        let password = VaultPassword::new("parked-history-guard-test");
        let mut entropy = Entropy(200);
        let root_vault =
            VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
        let device_vault = VaultRecord::seal_device_password(
            root.account_id(),
            device,
            &endpoint,
            &password,
            &mut entropy,
        )
        .unwrap();
        let authorization = root
            .authorize_device(
                device,
                endpoint.endpoint_id(),
                MailboxInboxId::from_bytes([7; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        store
            .install_initial_identity(
                &crate::InitialIdentity::new(root_vault, device_vault, authorization).unwrap(),
            )
            .unwrap();
    }
    fn identity(store: &Store) -> crate::LocalIdentity {
        store.local_identity().unwrap().unwrap()
    }
    fn authority(store: &Store) -> crate::PeerCommitAuthority {
        crate::PeerCommitAuthority::new(store.governance().frontier(account()).unwrap()).unwrap()
    }
    fn collect_pages(store: &Store) -> Vec<ParkedUnknown> {
        let mut rows = Vec::new();
        let mut after = None;
        loop {
            let page = store
                .parked_history_page(hub_core::FORMAT_LEVEL, after.as_ref())
                .unwrap();
            assert!(page.scanned_rows <= 64);
            assert!(page.copied_bytes <= 128 * 1024);
            rows.extend(page.rows);
            after = page.next;
            if !page.more {
                return rows;
            }
        }
    }
    fn scope(device: &DeviceKeyBundle, seq: u64, peer: u8) -> LocalHistoryScope {
        LocalHistoryScope {
            account: account(),
            local_device: device.device_id(),
            local_generation: device.generation(),
            sibling_device: DeviceId::from_bytes([3; 32]),
            sibling_generation: 1,
            sibling_endpoint: IrohEndpointId::from_bytes([4; 32]),
            log_id: [5; 16],
            seq,
            peer: AccountId::from_bytes([peer; 32]),
        }
    }
    fn unknown(scope: LocalHistoryScope) -> DmHistoryEntry {
        DmHistoryEntry {
            seq: scope.seq,
            peer: scope.peer,
            kind: postcard::from_bytes::<DmHistoryEntryKind>(&[9]).unwrap(),
            payload: BoundedBytes::new(b"retained exact opaque future body".to_vec()).unwrap(),
        }
    }
    #[test]
    fn sealed_unknown_cursor_restart_budget_and_content_marker_are_independent() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let device = DeviceKeyBundle::generate(1, &mut Entropy(10)).unwrap();
        install(&store, &device);
        let mut entropy = Entropy(50);
        for after in (0..1001).step_by(64) {
            let end = (after + 64).min(1001);
            let prepared = (after + 1..=end)
                .map(|seq| {
                    let s = scope(&device, seq as u64, 2);
                    PreparedParkedHistory::new(&device, s, &unknown(s), seq as u64, 1, &mut entropy)
                        .unwrap()
                })
                .collect();
            assert_eq!(
                store
                    .park_history_and_record_cursor(
                        account(),
                        DeviceId::from_bytes([3; 32]),
                        1,
                        [5; 16],
                        end as u64,
                        &identity(&store),
                        &authority(&store),
                        prepared,
                    )
                    .unwrap(),
                end as u64
            );
        }
        store.settle_parked_unknown(hub_core::FORMAT_LEVEL).unwrap();
        let rows = collect_pages(&store);
        assert_eq!(rows.len(), 1000);
        assert_eq!(rows[0].key.parked_at_ms, 2);
        assert_eq!(
            SealedLocalHistory::decode(&rows[0].bytes)
                .unwrap()
                .open(&device)
                .unwrap(),
            unknown(scope(&device, 2, 2))
        );
        drop(store);
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(collect_pages(&store), rows);
        assert_eq!(
            store
                .message_archive()
                .history_cursor(account(), DeviceId::from_bytes([3; 32]), 1, [5; 16])
                .unwrap(),
            1001
        );
        let first = &rows[0];
        store
            .settle_parked_history(
                first,
                false,
                hub_core::FORMAT_LEVEL,
                &identity(&store),
                &authority(&store),
            )
            .unwrap();
        assert!(matches!(
            store.settle_parked_history(
                first,
                true,
                hub_core::FORMAT_LEVEL,
                &identity(&store),
                &authority(&store)
            ),
            Err(MessageArchiveStoreError::PreparedStateChanged)
        ));
        let retained = store
            .parked_unknown(ParkedUnknownCategory::DirectMessageHistory, first.key.peer)
            .unwrap();
        assert_eq!(retained.len(), 1000);
        assert_eq!(retained[0].bytes, first.bytes);
        assert_eq!(retained[0].format_level, hub_core::FORMAT_LEVEL);
    }

    #[test]
    fn malformed_source_rolls_back_other_parked_row_and_cursor_without_losing_original() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let device = DeviceKeyBundle::generate(1, &mut Entropy(30)).unwrap();
        install(&store, &device);
        let malformed_key = [vec![2], vec![8; 32], vec![9]].concat();
        let original = vec![71; 32];
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::PARKED_UNKNOWN)
            .unwrap()
            .insert(malformed_key.as_slice(), original.as_slice())
            .unwrap();
        write.commit().unwrap();
        let prepared = [scope(&device, 1, 2), scope(&device, 2, 8)]
            .into_iter()
            .map(|s| {
                PreparedParkedHistory::new(
                    &device,
                    s,
                    &unknown(s),
                    5000,
                    1,
                    &mut Entropy(s.seq + 40),
                )
                .unwrap()
            })
            .collect();
        assert!(matches!(
            store.park_history_and_record_cursor(
                account(),
                DeviceId::from_bytes([3; 32]),
                1,
                [5; 16],
                2,
                &identity(&store),
                &authority(&store),
                prepared,
            ),
            Err(MessageArchiveStoreError::InvalidRecord)
        ));
        assert!(
            store
                .parked_unknown(
                    ParkedUnknownCategory::DirectMessageHistory,
                    AccountId::from_bytes([2; 32])
                )
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .message_archive()
                .history_cursor(account(), DeviceId::from_bytes([3; 32]), 1, [5; 16])
                .unwrap(),
            0
        );
        let read = store.database().begin_read().unwrap();
        assert_eq!(
            read.open_table(schema::PARKED_UNKNOWN)
                .unwrap()
                .get(malformed_key.as_slice())
                .unwrap()
                .unwrap()
                .value(),
            original
        );
    }

    #[test]
    fn history_pager_stops_at_byte_budget_and_rejects_oversized_original_before_copy() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let device = DeviceKeyBundle::generate(1, &mut Entropy(80)).unwrap();
        install(&store, &device);
        let mut entropy = Entropy(90);
        let prepared = (1..=40)
            .map(|seq| {
                let s = scope(&device, seq, 2);
                let mut entry = unknown(s);
                entry.payload =
                    BoundedBytes::new(vec![61; DM_HISTORY_ENTRY_PAYLOAD_BYTES]).unwrap();
                PreparedParkedHistory::new(&device, s, &entry, seq, 1, &mut entropy).unwrap()
            })
            .collect();
        store
            .park_history_and_record_cursor(
                account(),
                DeviceId::from_bytes([3; 32]),
                1,
                [5; 16],
                40,
                &identity(&store),
                &authority(&store),
                prepared,
            )
            .unwrap();
        let first = store
            .parked_history_page(hub_core::FORMAT_LEVEL, None)
            .unwrap();
        assert!(first.more);
        assert!(first.rows.len() < 40);
        assert!(first.copied_bytes <= HISTORY_PAGE_BYTES);
        assert!(first.next.is_some());
        assert_eq!(collect_pages(&store).len(), 40);
        let key = first.rows[0].key.encode();
        let original = vec![63; MAX_SEALED_HISTORY_BYTES + 5];
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::PARKED_UNKNOWN)
            .unwrap()
            .insert(key.as_slice(), original.as_slice())
            .unwrap();
        write.commit().unwrap();
        assert!(matches!(
            store.parked_history_page(hub_core::FORMAT_LEVEL, None),
            Err(MessageArchiveStoreError::InvalidRecord)
        ));
        let read = store.database().begin_read().unwrap();
        let table = read.open_table(schema::PARKED_UNKNOWN).unwrap();
        assert_eq!(
            table.get(key.as_slice()).unwrap().unwrap().value(),
            original.as_slice()
        );
        assert_eq!(
            store
                .message_archive()
                .history_cursor(account(), DeviceId::from_bytes([3; 32]), 1, [5; 16])
                .unwrap(),
            40
        );
    }

    #[test]
    fn invalid_or_oversized_entry_and_ciphertext_never_grant_admission() {
        let device = DeviceKeyBundle::generate(1, &mut Entropy(60)).unwrap();
        let s = scope(&device, 1, 2);
        let mut bad = unknown(s);
        bad.kind = DmHistoryEntryKind::READ;
        bad.payload = BoundedBytes::new(vec![255]).unwrap();
        assert!(PreparedParkedHistory::new(&device, s, &bad, 5000, 1, &mut Entropy(61)).is_err());
        assert!(
            BoundedBytes::<DM_HISTORY_ENTRY_PAYLOAD_BYTES>::new(vec![
                0;
                DM_HISTORY_ENTRY_PAYLOAD_BYTES
                    + 1
            ])
            .is_err()
        );
        assert!(SealedLocalHistory::decode(&vec![0; MAX_SEALED_HISTORY_BYTES + 1]).is_err());
        let sealed = SealedLocalHistory::seal(&device, s, &unknown(s), &mut Entropy(62)).unwrap();
        let mut encoded = sealed.encode().unwrap();
        *encoded.last_mut().unwrap() ^= 1;
        let corrupted = SealedLocalHistory::decode(&encoded).unwrap();
        assert!(corrupted.open(&device).is_err());
        assert_eq!(
            sealed.open(&device).unwrap(),
            unknown(s),
            "untouched original still opens exact opaque bytes"
        );
        let other_device = DeviceKeyBundle::generate(1, &mut Entropy(70)).unwrap();
        assert!(sealed.open(&other_device).is_err());
    }
}
