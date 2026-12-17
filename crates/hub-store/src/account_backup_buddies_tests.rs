use super::*;
use crate::account_backup_test_vectors::{BASE, CONFLICT, NEXT, hex_blob, owner, owner_root};
use hub_core::{
    account_backup_buddy::BackupTrustUnsigned, codec::OpaqueExtensions, wire::WireVersion,
};
use hub_crypto::{AccountMnemonic, RootSigningKey};

fn root(words: &str) -> RootSigningKey {
    AccountMnemonic::import(words)
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
}

/// The account holding the vectors' backups in these tests.
fn holder_root() -> RootSigningKey {
    root("legal winner thank year wave sausage worth useful legal winner thank yellow")
}

fn statement(
    signer: &RootSigningKey,
    grantee: AccountId,
    sequence: u64,
    granted: bool,
) -> SignedBackupTrust {
    signer
        .sign_backup_trust(BackupTrustUnsigned {
            version: WireVersion::new(),
            grantor: signer.account_id(),
            grantee,
            sequence,
            granted,
            ext: OpaqueExtensions::default(),
        })
        .unwrap()
}

fn mutual(store: &Store, local: &RootSigningKey) {
    let owner_key = owner_root();
    store
        .backup_buddies()
        .record_trust(local.account_id(), &statement(local, owner(), 1, true))
        .unwrap();
    store
        .backup_buddies()
        .record_trust(
            local.account_id(),
            &statement(&owner_key, local.account_id(), 1, true),
        )
        .unwrap();
}

#[test]
fn copies_are_held_only_under_mutual_trust_and_a_revocation_drops_them() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let local = holder_root();
    let buddies = store.backup_buddies();
    let base = hex_blob(BASE);
    // One side's grant alone authorizes nothing.
    buddies
        .record_trust(local.account_id(), &statement(&local, owner(), 1, true))
        .unwrap();
    assert!(!buddies.trust(local.account_id(), owner()).unwrap().mutual());
    assert!(matches!(
        buddies.hold(local.account_id(), owner(), &base, 10),
        Err(BackupBuddyStoreError::NotTrusted)
    ));
    buddies
        .record_trust(
            local.account_id(),
            &statement(&owner_root(), local.account_id(), 1, true),
        )
        .unwrap();
    assert!(buddies.trust(local.account_id(), owner()).unwrap().mutual());
    assert_eq!(
        buddies
            .hold(local.account_id(), owner(), &base, 10)
            .unwrap(),
        HoldOutcome::Installed
    );
    // A statement signed by anyone but its grantor is refused, as is one about strangers.
    let mut forged = statement(&local, owner(), 2, false);
    forged.unsigned.grantor = owner();
    forged.unsigned.grantee = local.account_id();
    assert!(matches!(
        buddies.record_trust(local.account_id(), &forged),
        Err(BackupBuddyStoreError::Unverified)
    ));
    let stranger = statement(&owner_root(), AccountId::from_bytes([9; 32]), 1, true);
    assert!(matches!(
        buddies.record_trust(local.account_id(), &stranger),
        Err(BackupBuddyStoreError::NotInvolved)
    ));
    // An older statement never undoes a later one.
    assert_eq!(
        buddies
            .record_trust(
                local.account_id(),
                &statement(&owner_root(), local.account_id(), 1, true)
            )
            .unwrap(),
        BackupTrustRecordOutcome::AlreadyKnown
    );
    drop(store);
    // The held copy survives a restart unchanged.
    let store = Store::open(Some(dir.path())).unwrap();
    let buddies = store.backup_buddies();
    let (held, file) = buddies.held_file(owner()).unwrap().unwrap();
    assert_eq!(file, base);
    assert_eq!(held.file_len as usize, base.len());
    // The owner revokes: trust ends and the holder drops the copy.
    buddies
        .record_trust(
            local.account_id(),
            &statement(&owner_root(), local.account_id(), 2, false),
        )
        .unwrap();
    assert!(!buddies.trust(local.account_id(), owner()).unwrap().mutual());
    assert_eq!(buddies.held(owner()).unwrap(), None);
    assert_eq!(buddies.held_file(owner()).unwrap(), None);
}

#[test]
fn held_copies_only_move_forward_and_conflicts_keep_the_last_valid_copy() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let local = holder_root();
    mutual(&store, &local);
    let buddies = store.backup_buddies();
    let base = hex_blob(BASE);
    let next = hex_blob(NEXT);
    buddies
        .hold(local.account_id(), owner(), &next, 10)
        .unwrap();
    // A5: an older copy that does not build on the held one takes the second slot; the
    // chained copy stays.
    assert_eq!(
        buddies
            .hold(local.account_id(), owner(), &base, 11)
            .unwrap(),
        HoldOutcome::Installed
    );
    for (file, at) in [(&next, 12), (&base, 13)] {
        assert_eq!(
            buddies.hold(local.account_id(), owner(), file, at).unwrap(),
            HoldOutcome::AlreadyHeld
        );
    }
    let held = buddies.held_files(owner()).unwrap();
    assert_eq!(held.chained.unwrap().1, next);
    assert_eq!(held.other.unwrap().1, base);
    assert_eq!(buddies.held_file(owner()).unwrap().unwrap().1, next);
    // A revocation drops both copies.
    assert!(buddies.drop_held(owner()).unwrap());
    assert_eq!(
        buddies.held_files(owner()).unwrap(),
        HeldBackupFiles::default()
    );
    let fresh_dir = tempfile::tempdir().unwrap();
    let fresh = Store::open(Some(fresh_dir.path())).unwrap();
    mutual(&fresh, &local);
    fresh
        .backup_buddies()
        .hold(local.account_id(), owner(), &base, 10)
        .unwrap();
    assert!(matches!(
        fresh
            .backup_buddies()
            .hold(local.account_id(), owner(), &hex_blob(CONFLICT), 11),
        Err(BackupBuddyStoreError::Conflict)
    ));
    let mut tampered = base.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    assert!(matches!(
        fresh
            .backup_buddies()
            .hold(local.account_id(), owner(), &tampered, 12),
        Err(BackupBuddyStoreError::Unverified)
    ));
    assert!(matches!(
        fresh.backup_buddies().hold(
            local.account_id(),
            owner(),
            &vec![0; MAX_ACCOUNT_BACKUP_BYTES + 1],
            13
        ),
        Err(BackupBuddyStoreError::TooLarge)
    ));
    assert_eq!(
        fresh
            .backup_buddies()
            .held_file(owner())
            .unwrap()
            .unwrap()
            .1,
        base
    );
}

/// Two independent devices, with two more exports on the first device.
fn branch_copies() -> [Vec<u8>; 4] {
    use hub_crypto::{OsEntropy, VaultPassword, VaultRecord};

    let mnemonic = AccountMnemonic::import(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    )
    .unwrap();
    let password = VaultPassword::new("test-buddy-lineage");
    let signer = VaultRecord::seal_root_password(&mnemonic, &password, &mut OsEntropy)
        .unwrap()
        .unlock_root_password(&password, &mut Default::default(), 1)
        .unwrap();
    let version = |counter, device| AccountBackupVersion {
        counter,
        author_device_id: DeviceId::from_bytes([device; 32]),
    };
    let seal = |version, based_on| {
        signer
            .seal_account_backup_with(
                version,
                1,
                b"state",
                AccountBackupExt {
                    based_on,
                    ..Default::default()
                },
                &mut OsEntropy,
            )
            .unwrap()
    };
    let (a1, b1, a2, a3) = (version(1, 1), version(1, 2), version(2, 1), version(3, 1));
    [
        seal(a1, None),
        seal(b1, None),
        seal(a2, Some(a1)),
        seal(a3, Some(a2)),
    ]
}

#[test]
fn hold_003_a_missed_export_advances_only_the_matching_branch() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let local = holder_root();
    mutual(&store, &local);
    let buddies = store.backup_buddies();
    let hold = |file: &[u8]| buddies.hold(local.account_id(), owner(), file, 10);
    let [a1, b1, a2, a3] = branch_copies();
    // A gap can advance the matching device in either slot. If both slots
    // match, prefer the exact base over the older copy.
    for (chained, other, target) in [
        (&a1, &b1, HeldSlot::Chained),
        (&b1, &a1, HeldSlot::Other),
        (&a2, &a1, HeldSlot::Chained),
    ] {
        hold(chained).unwrap();
        hold(other).unwrap();
        let before = buddies.held_files(owner()).unwrap();
        assert_eq!(hold(&a3).unwrap(), HoldOutcome::Installed);
        let after = buddies.held_files(owner()).unwrap();
        match target {
            HeldSlot::Chained => {
                assert_eq!(after.chained.unwrap().1, a3);
                assert_eq!(after.other, before.other);
            }
            HeldSlot::Other => {
                assert_eq!(after.other.unwrap().1, a3);
                assert_eq!(after.chained, before.chained);
            }
        }
        assert!(buddies.drop_held(owner()).unwrap());
    }
}

type RawRows = (Option<Vec<u8>>, Option<Vec<u8>>);

/// Read the raw rows set aside for repair, including any missing half of a pair.
fn repair_rows(store: &Store) -> Vec<RawRows> {
    let read = store.database().begin_read().unwrap();
    let mut pairs = std::collections::BTreeMap::<_, RawRows>::new();
    for (table, metadata) in [
        (schema::BACKUP_HELD_META, true),
        (schema::BACKUP_HELD_COPIES, false),
    ] {
        for row in read.open_table(table).unwrap().iter().unwrap() {
            let (key, value) = row.unwrap();
            if decode_held_key(key.value()).is_some() {
                continue;
            }
            let pair = pairs.entry(key.value().to_vec()).or_default();
            if metadata {
                pair.0 = Some(value.value().to_vec());
            } else {
                pair.1 = Some(value.value().to_vec());
            }
        }
    }
    pairs.into_values().collect()
}

#[test]
fn hold_003_an_isolated_own_copy_is_set_aside_before_the_next_export() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let buddies = store.backup_buddies();
    let (base, next) = (hex_blob(BASE), hex_blob(NEXT));
    buddies.hold(owner(), owner(), &base, 1).unwrap();
    let key = held_key(owner(), HeldSlot::Chained);
    let bad = b"unreadable metadata";
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::BACKUP_HELD_META)
        .unwrap()
        .insert(key.as_slice(), bad.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(buddies.held_file(owner()).unwrap().is_none());

    let delayed = buddies
        .prepare_hold(owner(), owner(), &base, 2, None)
        .unwrap();
    assert_eq!(
        buddies.hold(owner(), owner(), &next, 3).unwrap(),
        HoldOutcome::Installed
    );
    assert!(matches!(delayed(), Err(BackupBuddyStoreError::Conflict)));
    drop(store);
    let reopened = Store::open(Some(dir.path())).unwrap();
    let buddies = reopened.backup_buddies();
    let (held, file) = buddies.held_file(owner()).unwrap().unwrap();
    assert_eq!(file, next);
    assert_eq!(buddies.held_copies().unwrap(), vec![held]);
    assert_eq!(
        repair_rows(&reopened),
        vec![(Some(bad.to_vec()), Some(base))]
    );
}

#[test]
fn hold_003_a_late_orphan_file_is_preserved_on_retry() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let buddies = store.backup_buddies();
    let (base, next) = (hex_blob(BASE), hex_blob(NEXT));
    let pending = buddies
        .prepare_hold(owner(), owner(), &next, 2, None)
        .unwrap();
    let key = held_key(owner(), HeldSlot::Chained);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::BACKUP_HELD_COPIES)
        .unwrap()
        .insert(key.as_slice(), base.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(matches!(pending(), Err(BackupBuddyStoreError::Conflict)));
    assert!(repair_rows(&store).is_empty());
    assert_eq!(
        buddies.hold(owner(), owner(), &next, 3).unwrap(),
        HoldOutcome::Installed
    );
    assert_eq!(repair_rows(&store), vec![(None, Some(base))]);
    assert_eq!(buddies.held_file(owner()).unwrap().unwrap().1, next);
}

#[test]
fn hold_003_a_signed_continuation_repairs_a_damaged_other_slot() {
    let [a1, b1, a2, a3] = branch_copies();
    for (replacement, next) in [(Some(b"broken".as_slice()), &a2), (None, &a3)] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let local = holder_root();
        mutual(&store, &local);
        let buddies = store.backup_buddies();
        let hold = |file: &[u8]| buddies.hold(local.account_id(), owner(), file, 10);
        hold(&b1).unwrap();
        hold(&a1).unwrap();
        let before = buddies.held_files(owner()).unwrap();
        let descriptor = encode_meta(&before.other.unwrap().0);
        let key = held_key(owner(), HeldSlot::Other);
        let write = store.database().begin_write().unwrap();
        {
            let mut files = write.open_table(schema::BACKUP_HELD_COPIES).unwrap();
            if let Some(bytes) = replacement {
                files.insert(key.as_slice(), bytes).unwrap();
            } else {
                files.remove(key.as_slice()).unwrap();
            }
        }
        write.commit().unwrap();
        assert!(buddies.held_files(owner()).unwrap().other.is_none());
        assert_eq!(hold(next).unwrap(), HoldOutcome::Installed);
        let after = buddies.held_files(owner()).unwrap();
        assert_eq!(after.chained, before.chained);
        assert_eq!(&after.other.unwrap().1, next);
        assert!(!buddies.drop_held(AccountId::from_bytes([7; 32])).unwrap());
        assert_eq!(
            repair_rows(&store),
            vec![(Some(descriptor), replacement.map(<[u8]>::to_vec))]
        );
        buddies
            .record_trust(local.account_id(), &statement(&local, owner(), 2, false))
            .unwrap();
        assert!(repair_rows(&store).is_empty());
    }
}

#[test]
fn hold_003_each_damaged_payload_is_isolated_and_an_identical_offer_repairs_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let local = holder_root();
    mutual(&store, &local);
    let buddies = store.backup_buddies();
    let hold = |file: &[u8]| buddies.hold(local.account_id(), owner(), file, 10);
    let (first, second) = (hex_blob(BASE), hex_blob(NEXT));
    hold(&first).unwrap();
    hold(&second).unwrap();
    let original = buddies.held_files(owner()).unwrap();
    for (slot, file) in [(HeldSlot::Chained, &first), (HeldSlot::Other, &second)] {
        let mut damaged = file.clone();
        *damaged.last_mut().unwrap() ^= 1;
        let key = held_key(owner(), slot);
        for replacement in [Some(damaged.as_slice()), Some(&file[..5]), None] {
            let write = store.database().begin_write().unwrap();
            {
                let mut files = write.open_table(schema::BACKUP_HELD_COPIES).unwrap();
                if let Some(bytes) = replacement {
                    files.insert(key.as_slice(), bytes).unwrap();
                } else {
                    files.remove(key.as_slice()).unwrap();
                }
            }
            write.commit().unwrap();
            let mut expected = original.clone();
            match slot {
                HeldSlot::Chained => expected.chained = None,
                HeldSlot::Other => expected.other = None,
            }
            assert_eq!(buddies.held_files(owner()).unwrap(), expected);
            let standing = buddies.trust(local.account_id(), owner()).unwrap();
            let delayed = buddies
                .prepare_hold(local.account_id(), owner(), file, 10, Some(&standing))
                .unwrap();
            assert_eq!(hold(file).unwrap(), HoldOutcome::Installed);
            // The descriptor is unchanged, but the payload has been repaired.
            assert!(matches!(delayed(), Err(BackupBuddyStoreError::Conflict)));
            assert_eq!(buddies.held_files(owner()).unwrap(), original);
            assert_eq!(hold(file).unwrap(), HoldOutcome::AlreadyHeld);
        }
    }
    drop(store);
    let reopened = Store::open(Some(dir.path())).unwrap();
    // Each slot lost three distinct payloads at the same timestamp. No repair
    // may overwrite an earlier damaged pair.
    assert_eq!(repair_rows(&reopened).len(), 6);
    assert_eq!(
        reopened.backup_buddies().held_files(owner()).unwrap(),
        original
    );
}

#[test]
fn hold_003_damaged_metadata_is_never_a_free_slot() {
    for slot in [HeldSlot::Chained, HeldSlot::Other] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let local = holder_root();
        mutual(&store, &local);
        let buddies = store.backup_buddies();
        let hold = |file: &[u8]| buddies.hold(local.account_id(), owner(), file, 10);
        let (first, second) = (hex_blob(BASE), hex_blob(NEXT));
        hold(&first).unwrap();
        hold(&second).unwrap();
        let key = held_key(owner(), slot);
        let (isolated, good) = match slot {
            HeldSlot::Chained => (&first, &second),
            HeldSlot::Other => (&second, &first),
        };
        let original = buddies.held_files(owner()).unwrap();
        let mut wrong_hash = encode_meta(&match slot {
            HeldSlot::Chained => original.chained.unwrap().0,
            HeldSlot::Other => original.other.unwrap().0,
        });
        wrong_hash[42] ^= 1;
        for bytes in [wrong_hash.as_slice(), b"bad metadata".as_slice()] {
            let write = store.database().begin_write().unwrap();
            write
                .open_table(schema::BACKUP_HELD_META)
                .unwrap()
                .insert(key.as_slice(), bytes)
                .unwrap();
            write.commit().unwrap();
            let held = buddies.held_files(owner()).unwrap();
            assert_eq!(held.chained.is_some(), slot == HeldSlot::Other);
            assert_eq!(held.other.is_some(), slot == HeldSlot::Chained);
            assert_eq!(hold(good).unwrap(), HoldOutcome::AlreadyHeld);
            assert!(hold(&hex_blob(crate::account_backup_test_vectors::MAX)).is_err());
            let read = store.database().begin_read().unwrap();
            for (table, expected) in [
                (schema::BACKUP_HELD_META, bytes),
                (schema::BACKUP_HELD_COPIES, isolated.as_slice()),
            ] {
                assert_eq!(
                    read.open_table(table)
                        .unwrap()
                        .get(key.as_slice())
                        .unwrap()
                        .unwrap()
                        .value(),
                    expected
                );
            }
        }
    }
}

#[test]
fn hold_003_proof_for_a_replaced_or_revoked_copy_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let holder = holder_root();
    mutual(&store, &holder);
    let buddies = store.backup_buddies();
    buddies.hold(owner(), owner(), &hex_blob(BASE), 1).unwrap();
    let held = buddies.held(owner()).unwrap().unwrap();
    let check = BackupHolderCheck {
        holder: holder.account_id(),
        backup_version: held.backup_version,
        ciphertext_hash: held.ciphertext_hash,
        verified_at_ms: 20,
    };
    let standing = buddies.trust(owner(), holder.account_id()).unwrap();
    let record = |check| {
        buddies
            .prepare_holder_check(owner(), &standing, check)
            .and_then(|commit| commit())
    };
    let earlier = buddies
        .prepare_holder_check(owner(), &standing, check)
        .unwrap();
    buddies.hold(owner(), owner(), &hex_blob(NEXT), 2).unwrap();
    assert!(earlier().is_err());
    assert!(record(check).is_err());
    let held = buddies.held(owner()).unwrap().unwrap();
    let current = BackupHolderCheck {
        backup_version: held.backup_version,
        ciphertext_hash: held.ciphertext_hash,
        ..check
    };
    let mut wrong_hash = current;
    wrong_hash.ciphertext_hash[31] ^= 1;
    assert!(record(wrong_hash).is_err());
    record(current).unwrap();
    buddies
        .record_trust(owner(), &statement(&holder, owner(), 2, false))
        .unwrap();
    assert!(record(current).is_err());
    assert!(buddies.holder_checks().unwrap().is_empty());
}

#[test]
fn any_number_of_friends_can_be_trusted_and_a_revocation_counts_as_standing() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let local = holder_root();
    let buddies = store.backup_buddies();
    // No quota: well past the 3-5 buddies a typical account picks.
    for friend in 1..=40_u8 {
        buddies
            .record_trust(
                local.account_id(),
                &statement(&local, AccountId::from_bytes([friend; 32]), 1, true),
            )
            .unwrap();
    }
    buddies
        .record_trust(
            local.account_id(),
            &statement(&local, AccountId::from_bytes([1; 32]), 2, false),
        )
        .unwrap();
    let standings = buddies.standings(local.account_id()).unwrap();
    assert_eq!(standings.len(), 40);
    assert_eq!(
        standings
            .iter()
            .filter(|(_, standing)| standing.own_granted())
            .count(),
        39
    );
}

#[test]
fn holder_checks_keep_the_newest_verified_version() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let holder = holder_root();
    mutual(&store, &holder);
    let buddies = store.backup_buddies();
    let peer = holder.account_id();
    let standing = buddies.trust(owner(), peer).unwrap();
    let install = |file, verified_at_ms| {
        buddies.hold(owner(), owner(), &hex_blob(file), 1).unwrap();
        let held = buddies.held(owner()).unwrap().unwrap();
        BackupHolderCheck {
            holder: peer,
            backup_version: held.backup_version,
            ciphertext_hash: held.ciphertext_hash,
            verified_at_ms,
        }
    };
    let record = |check| {
        buddies
            .prepare_holder_check(owner(), &standing, check)
            .and_then(|commit| commit())
    };
    let old = install(BASE, 500);
    let current = install(NEXT, 100);
    record(current).unwrap();
    assert!(record(old).is_err());
    assert_eq!(buddies.holder_checks().unwrap(), vec![current]);
    let latest = BackupHolderCheck {
        verified_at_ms: 300,
        ..current
    };
    record(latest).unwrap();
    record(current).unwrap();
    assert_eq!(buddies.holder_checks().unwrap(), vec![latest]);
}

#[test]
fn hold_003_a_new_grant_either_way_invalidates_even_a_matching_late_proof() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let holder = holder_root();
    mutual(&store, &holder);
    let buddies = store.backup_buddies();
    let peer = holder.account_id();
    buddies.hold(owner(), owner(), &hex_blob(BASE), 1).unwrap();
    let held = buddies.held(owner()).unwrap().unwrap();
    let check = BackupHolderCheck {
        holder: peer,
        backup_version: held.backup_version,
        ciphertext_hash: held.ciphertext_hash,
        verified_at_ms: 2,
    };
    for grant in [
        statement(&holder, owner(), 2, true),
        statement(&owner_root(), peer, 2, true),
    ] {
        let standing = buddies.trust(owner(), peer).unwrap();
        let prepare = || {
            buddies
                .prepare_holder_check(owner(), &standing, check)
                .unwrap()
        };
        let first = prepare();
        first().unwrap();
        let late = prepare();
        buddies.record_trust(owner(), &grant).unwrap();
        assert!(buddies.trust(owner(), peer).unwrap().mutual());
        assert!(late().is_err());
        assert!(buddies.holder_checks().unwrap().is_empty());
    }
    let key = held_key(owner(), HeldSlot::Chained);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::BACKUP_HELD_COPIES)
        .unwrap()
        .remove(key.as_slice())
        .unwrap();
    write.commit().unwrap();
    let standing = buddies.trust(owner(), peer).unwrap();
    assert!(
        buddies
            .prepare_holder_check(owner(), &standing, check)
            .is_err()
    );
}

#[test]
fn hold_003_changed_slot_or_trust_cancels_a_prepared_write() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let local = holder_root();
    mutual(&store, &local);
    let buddies = store.backup_buddies();
    let peer = local.account_id();
    let standing = buddies.trust(peer, owner()).unwrap();
    let base = hex_blob(BASE);
    let next = hex_blob(NEXT);
    let install = buddies
        .prepare_hold(peer, owner(), &base, 1, Some(&standing))
        .unwrap();
    buddies.hold(peer, owner(), &next, 2).unwrap();
    assert!(install().is_err());
    assert_eq!(buddies.held_file(owner()).unwrap().unwrap().1, next);
    let install = buddies
        .prepare_hold(peer, owner(), &base, 3, Some(&standing))
        .unwrap();
    buddies
        .record_trust(peer, &statement(&local, owner(), 2, false))
        .unwrap();
    buddies
        .record_trust(peer, &statement(&local, owner(), 3, true))
        .unwrap();
    assert!(install().is_err());
    assert_eq!(
        buddies.held_files(owner()).unwrap(),
        HeldBackupFiles::default()
    );
}

/// HUNT-sync-backup-6: a holder reports the sequence it holds when a revocation is stale, and
/// the owner's re-signed statement at held + 1 then lands.
#[test]
fn a_holder_reports_the_held_sequence_and_accepts_the_re_signed_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let local = holder_root();
    let owner_key = owner_root();
    let buddies = store.backup_buddies();
    let now = 1_700_000_000_000;
    let grant_sequence = 1_700_000_000_000;
    buddies
        .record_trust_at(
            local.account_id(),
            &statement(&owner_key, local.account_id(), grant_sequence, true),
            now,
        )
        .unwrap();
    assert_eq!(
        buddies
            .record_trust_at(
                local.account_id(),
                &statement(&owner_key, local.account_id(), 1_000, false),
                now,
            )
            .unwrap(),
        BackupTrustRecordOutcome::Stale {
            held_sequence: grant_sequence
        }
    );
    assert_eq!(
        buddies
            .record_trust_at(
                local.account_id(),
                &statement(&owner_key, local.account_id(), grant_sequence + 1, false),
                now,
            )
            .unwrap(),
        BackupTrustRecordOutcome::Recorded
    );
    let standing = buddies.trust(local.account_id(), owner()).unwrap();
    assert!(
        !standing
            .peer
            .as_ref()
            .is_some_and(|statement| statement.unsigned.granted),
        "the re-signed revocation replaced the grant"
    );
}

/// HIGH: a statement beyond `now + ALLOWED_CLOCK_SKEW_MS` is refused outright, so a wrong
/// clock cannot store a floor at all; a valid revocation then lands normally.
#[test]
fn a_far_future_statement_cannot_freeze_trust() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let local = holder_root();
    let owner_key = owner_root();
    let buddies = store.backup_buddies();
    let now = 1_000_000;
    let limit = now + hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    assert_eq!(
        buddies
            .record_trust_at(
                local.account_id(),
                &statement(&owner_key, local.account_id(), limit + 1, true),
                now,
            )
            .unwrap(),
        BackupTrustRecordOutcome::Stale { held_sequence: 0 }
    );
    assert!(
        buddies
            .trust(local.account_id(), owner())
            .unwrap()
            .peer
            .is_none(),
        "the far-future statement was never stored"
    );
    assert_eq!(
        buddies
            .record_trust_at(
                local.account_id(),
                &statement(&owner_key, local.account_id(), limit, false),
                now,
            )
            .unwrap(),
        BackupTrustRecordOutcome::Recorded
    );
    assert!(
        !buddies
            .trust(local.account_id(), owner())
            .unwrap()
            .peer
            .as_ref()
            .is_some_and(|statement| statement.unsigned.granted)
    );
}

/// HIGH-2: a grant carried by an older backup -- or signed by another device -- cannot undo
/// a later revocation. It reports the revocation's sequence and leaves the standing opinion.
#[test]
fn a_stale_grant_never_undoes_a_later_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let local = holder_root();
    let owner_key = owner_root();
    let buddies = store.backup_buddies();
    let now = 1_700_000_000_000;
    buddies
        .record_trust_at(
            local.account_id(),
            &statement(&owner_key, local.account_id(), 100, true),
            now,
        )
        .unwrap();
    buddies
        .record_trust_at(
            local.account_id(),
            &statement(&owner_key, local.account_id(), 150, false),
            now,
        )
        .unwrap();
    assert_eq!(
        buddies
            .record_trust_at(
                local.account_id(),
                &statement(&owner_key, local.account_id(), 120, true),
                now,
            )
            .unwrap(),
        BackupTrustRecordOutcome::Stale { held_sequence: 150 }
    );
    let standing = buddies.trust(local.account_id(), owner()).unwrap();
    assert!(
        standing
            .peer
            .as_ref()
            .is_some_and(|statement| !statement.unsigned.granted),
        "the later revocation stays"
    );
}

/// HIGH, two clocks: the owner signs a grant while its clock is one hour ahead; the holder
/// refuses it at its earlier now, then accepts the same statement once its own clock reaches
/// the signed time. The owner's later revocation lands above it.
#[test]
fn a_one_hour_ahead_statement_is_refused_until_its_time_arrives() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let local = holder_root();
    let owner_key = owner_root();
    let buddies = store.backup_buddies();
    let owner_now = 1_700_000_000_000;
    let high = owner_now + 60 * 60 * 1_000;
    let grant = statement(&owner_key, local.account_id(), high, true);
    assert_eq!(
        buddies
            .record_trust_at(local.account_id(), &grant, owner_now)
            .unwrap(),
        BackupTrustRecordOutcome::Stale { held_sequence: 0 }
    );
    assert_eq!(
        buddies
            .record_trust_at(local.account_id(), &grant, high)
            .unwrap(),
        BackupTrustRecordOutcome::Recorded,
        "the same statement is accepted once the holder's clock reaches it"
    );
    assert_eq!(
        buddies
            .record_trust_at(
                local.account_id(),
                &statement(&owner_key, local.account_id(), high + 1, false),
                high + 1,
            )
            .unwrap(),
        BackupTrustRecordOutcome::Recorded,
        "the owner's revocation above the held grant lands"
    );
    let standing = buddies.trust(local.account_id(), owner()).unwrap();
    assert!(
        standing
            .peer
            .as_ref()
            .is_some_and(|statement| !statement.unsigned.granted),
        "the revocation is the standing statement"
    );
}

/// HIGH: two real clocks. The owner revokes at its own `t_o + skew`; the holder records that
/// later, at `t_h`. The holder never stored the u64::MAX grant in the first place, so the
/// revocation lands and the pair is not frozen. A later re-grant still works.
#[test]
fn a_u64_max_statement_cannot_freeze_the_pair() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let local = holder_root();
    let owner_key = owner_root();
    let buddies = store.backup_buddies();
    let owner_now = 1_700_000_000_000;
    let holder_now = owner_now + 60_000;
    assert_eq!(
        buddies
            .record_trust_at(
                local.account_id(),
                &statement(&owner_key, local.account_id(), u64::MAX, true),
                holder_now,
            )
            .unwrap(),
        BackupTrustRecordOutcome::Stale { held_sequence: 0 }
    );
    let owner_limit = owner_now + hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    assert_eq!(
        buddies
            .record_trust_at(
                local.account_id(),
                &statement(&owner_key, local.account_id(), owner_limit, false),
                holder_now,
            )
            .unwrap(),
        BackupTrustRecordOutcome::Recorded,
        "the owner's revocation at its own accepted limit lands on the holder"
    );
    let later = holder_now + 10 * hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    assert_eq!(
        buddies
            .record_trust_at(
                local.account_id(),
                &statement(
                    &owner_key,
                    local.account_id(),
                    later + hub_core::limits::ALLOWED_CLOCK_SKEW_MS,
                    true,
                ),
                later,
            )
            .unwrap(),
        BackupTrustRecordOutcome::Recorded
    );
    let standing = buddies.trust(local.account_id(), owner()).unwrap();
    assert!(
        standing
            .peer
            .as_ref()
            .is_some_and(|statement| statement.unsigned.granted),
        "a later re-grant after the revoke works"
    );
}

/// A revocation from a fast clock is accepted even beyond the skew bound: it fails closed.
#[test]
fn a_far_future_revocation_is_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let local = holder_root();
    let owner_key = owner_root();
    let buddies = store.backup_buddies();
    let now = 1_700_000_000_000;
    let sequence = now + 60 * 60 * 1_000;
    assert_eq!(
        buddies
            .record_trust_at(
                local.account_id(),
                &statement(&owner_key, local.account_id(), sequence, false),
                now,
            )
            .unwrap(),
        BackupTrustRecordOutcome::Recorded
    );
    let standing = buddies.trust(local.account_id(), owner()).unwrap();
    assert!(
        standing.peer.as_ref().is_some_and(
            |statement| !statement.unsigned.granted && statement.unsigned.sequence == sequence
        ),
        "the fast-clock revocation is stored at face value"
    );
}

/// MEDIUM (review 2026-11-24): a revocation stored while this device's clock was ahead stands
/// at face value after the clock rolls back. An older grant replayed inside the new window is
/// stale, so trust cannot revive.
#[test]
fn a_rolled_back_clock_does_not_revive_trust_from_an_old_grant() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let local = holder_root();
    let owner_key = owner_root();
    let buddies = store.backup_buddies();
    let ahead = 1_700_000_000_000;
    let revocation_sequence = ahead + 60 * 60 * 1_000;
    assert_eq!(
        buddies
            .record_trust_at(
                local.account_id(),
                &statement(&owner_key, local.account_id(), revocation_sequence, false,),
                ahead,
            )
            .unwrap(),
        BackupTrustRecordOutcome::Recorded
    );
    let rolled_back = ahead - 60 * 60 * 1_000;
    let old_grant_sequence = rolled_back + hub_core::limits::ALLOWED_CLOCK_SKEW_MS - 1_000;
    assert_eq!(
        buddies
            .record_trust_at(
                local.account_id(),
                &statement(&owner_key, local.account_id(), old_grant_sequence, true),
                rolled_back,
            )
            .unwrap(),
        BackupTrustRecordOutcome::Stale {
            held_sequence: revocation_sequence
        },
        "the old grant is inside the new window but below the stored revocation"
    );
    let standing = buddies.trust(local.account_id(), owner()).unwrap();
    assert!(
        standing.peer.as_ref().is_some_and(|statement| {
            !statement.unsigned.granted && statement.unsigned.sequence == revocation_sequence
        }),
        "the revocation stays standing"
    );
}

#[test]
fn equal_sequence_statements_converge_independently_of_arrival_order() {
    let signer = owner_root();
    let peer = holder_root().account_id();
    let a = statement(&signer, peer, 1, true);
    let mut unsigned = a.unsigned.clone();
    unsigned.ext = postcard::from_bytes(&[3, 2, 1, 9]).unwrap();
    let b = signer.sign_backup_trust(unsigned).unwrap();
    let expected = if a.precedence() > b.precedence() {
        &a
    } else {
        &b
    };
    for order in [[&a, &b], [&b, &a]] {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        for statement in order {
            store
                .backup_buddies()
                .record_trust(signer.account_id(), statement)
                .unwrap();
        }
        assert_eq!(
            store
                .backup_buddies()
                .trust(signer.account_id(), peer)
                .unwrap()
                .own
                .as_ref(),
            Some(expected)
        );
        store
            .backup_buddies()
            .record_trust(signer.account_id(), &statement(&signer, peer, 1, false))
            .unwrap();
        assert!(
            !store
                .backup_buddies()
                .trust(signer.account_id(), peer)
                .unwrap()
                .own_granted()
        );
    }
}
