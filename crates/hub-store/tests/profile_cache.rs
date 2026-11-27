use hub_core::{
    domain::{ProfileBannerKey, ProfileDisplayName, ProfileText},
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{AccountId, IrohEndpointId},
    limits::MAX_JS_SAFE_INTEGER,
    profile_card::{ProfileCardExt, ProfileCardUnsigned},
    wire::WireVersion,
};
use hub_crypto::{
    AccountMnemonic, CryptographicallyVerifiedProfileCard, DeviceKeyBundle, EntropyError,
    EntropySource, RootSigningKey, verify_profile_card,
};
use hub_store::{
    ProfileCachePutOutcome, ProfileCacheStoreError, ProfileCardPublication, Store, StoreTableState,
};
use hub_viewbase::{ManifestCatalog, ValidatedManifest, reduce_governance};
use redb::{ReadableTable, TableDefinition};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct ScriptEntropy {
    values: [[u8; 32]; 3],
    index: usize,
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.copy_from_slice(&self.values[self.index]);
        self.index += 1;
        Ok(())
    }
}

struct Fixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    governance: GovernanceEnvelope,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = device(10);
        let governance = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([40; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        Self {
            root,
            device,
            governance,
        }
    }

    fn profile(
        &self,
        revision: u64,
        display_name: &str,
        issued_at_ms: u64,
    ) -> (ValidatedManifest, CryptographicallyVerifiedProfileCard) {
        self.profile_with_banner(revision, display_name, issued_at_ms, None)
    }

    fn profile_with_banner(
        &self,
        revision: u64,
        display_name: &str,
        issued_at_ms: u64,
        banner: Option<&str>,
    ) -> (ValidatedManifest, CryptographicallyVerifiedProfileCard) {
        let operations = [self.governance.clone()];
        let manifest = reduce_governance(self.root.account_id(), &operations)
            .unwrap()
            .manifest
            .unwrap();
        let card = self
            .device
            .sign_profile_card(ProfileCardUnsigned {
                version: WireVersion::new(),
                account_id: self.root.account_id(),
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                profile_revision: revision,
                display_name: ProfileDisplayName::new(display_name.to_owned()).unwrap(),
                about: Some(ProfileText::new("math and machines".to_owned()).unwrap()),
                status: None,
                issued_at_ms,
                ext: ProfileCardExt {
                    banner: banner.map(|key| ProfileBannerKey::new(key.to_owned()).unwrap()),
                    ..ProfileCardExt::default()
                },
            })
            .unwrap();
        let verified = verify_profile_card(&card, &manifest).unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &operations).unwrap();
        let validated = catalog.validated_manifest(manifest.manifest_id).unwrap();
        (validated, verified)
    }

    /// One card signed under a manifest of a newer generation, with the same
    /// signer device (still active in that manifest).
    fn profile_under_newer_generation(
        &self,
        revision: u64,
        display_name: &str,
        issued_at_ms: u64,
    ) -> (ValidatedManifest, CryptographicallyVerifiedProfileCard) {
        let second = device(11);
        let authorization = self
            .root
            .authorize_device(
                &second,
                IrohEndpointId::from_bytes([41; 32]),
                GovernanceRefs::new(vec![self.governance.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let operations = [self.governance.clone(), authorization];
        let manifest = reduce_governance(self.root.account_id(), &operations)
            .unwrap()
            .manifest
            .unwrap();
        assert!(manifest.id_body.generation > 1);
        let card = self
            .device
            .sign_profile_card(ProfileCardUnsigned {
                version: WireVersion::new(),
                account_id: self.root.account_id(),
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                profile_revision: revision,
                display_name: ProfileDisplayName::new(display_name.to_owned()).unwrap(),
                about: Some(ProfileText::new("math and machines".to_owned()).unwrap()),
                status: None,
                issued_at_ms,
                ext: ProfileCardExt::default(),
            })
            .unwrap();
        let verified = verify_profile_card(&card, &manifest).unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &operations).unwrap();
        let validated = catalog.validated_manifest(manifest.manifest_id).unwrap();
        (validated, verified)
    }
}

#[test]
fn signed_profile_cache_survives_restart_and_searches_normalized_prefix() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let (manifest, profile) = fixture.profile(1, "Ａda   Lovelace", 100);
    let account_id = fixture.root.account_id();

    let store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        store
            .profile_cache()
            .put(account_id, &manifest, &profile, 200)
            .unwrap(),
        ProfileCachePutOutcome::Inserted
    );
    let results = store
        .profile_cache()
        .search(account_id, "ada l", 50)
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].card(), profile.card());
    assert_eq!(results[0].cached_at_ms(), 200);
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .profile_cache()
            .get(account_id, account_id)
            .unwrap()
            .unwrap()
            .card(),
        profile.card()
    );
    // G7-02: the batched read sees what `get` sees, and leaves out accounts it may not see.
    let stranger = AccountId::from_bytes([98; 32]);
    let many = reopened
        .profile_cache()
        .get_many(account_id, [stranger, account_id])
        .unwrap();
    assert_eq!(many.len(), 1);
    assert_eq!(many[&account_id].card(), profile.card());
}

#[test]
fn profile_revision_rollback_and_same_revision_conflict_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let account_id = fixture.root.account_id();
    let store = Store::open(Some(temp.path())).unwrap();
    let (manifest, current) = fixture.profile(2, "Ada", 200);
    store
        .profile_cache()
        .put(account_id, &manifest, &current, 300)
        .unwrap();

    let (manifest, same_profile_new_attestation) = fixture.profile(2, "Ada", 999);
    assert_eq!(
        store
            .profile_cache()
            .put(account_id, &manifest, &same_profile_new_attestation, 400)
            .unwrap(),
        ProfileCachePutOutcome::AlreadyPresent
    );

    let (manifest, stale) = fixture.profile(1, "Ada", 300);
    assert!(matches!(
        store
            .profile_cache()
            .put(account_id, &manifest, &stale, 400),
        Err(ProfileCacheStoreError::StaleProfile)
    ));
    let (manifest, conflict) = fixture.profile(2, "Mallory", 300);
    assert!(matches!(
        store
            .profile_cache()
            .put(account_id, &manifest, &conflict, 400),
        Err(ProfileCacheStoreError::ConflictingProfile)
    ));
}

#[test]
fn a_card_under_a_newer_manifest_generation_replaces_a_higher_revision() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let account_id = fixture.root.account_id();
    let store = Store::open(Some(temp.path())).unwrap();
    let (manifest, held) = fixture.profile(MAX_JS_SAFE_INTEGER, "Ada", 100);
    store
        .profile_cache()
        .put(account_id, &manifest, &held, 200)
        .unwrap();

    let (manifest, proposed) = fixture.profile_under_newer_generation(5, "Grace", 300);
    assert_eq!(
        store
            .profile_cache()
            .put(account_id, &manifest, &proposed, 400)
            .unwrap(),
        ProfileCachePutOutcome::Updated
    );
    assert_eq!(
        store
            .profile_cache()
            .get(account_id, account_id)
            .unwrap()
            .unwrap()
            .card(),
        proposed.card()
    );
}

#[test]
fn a_card_under_the_same_generation_never_goes_back() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let account_id = fixture.root.account_id();
    let store = Store::open(Some(temp.path())).unwrap();
    let (manifest, current) = fixture.profile(5, "Ada", 100);
    store
        .profile_cache()
        .put(account_id, &manifest, &current, 200)
        .unwrap();

    let (manifest, stale) = fixture.profile(4, "Ada", 200);
    assert!(matches!(
        store
            .profile_cache()
            .put(account_id, &manifest, &stale, 300),
        Err(ProfileCacheStoreError::StaleProfile)
    ));
}

/// A cached card without a banner reopens as "no banner"; a banner card
/// reopens with its banner and signature; one revision naming two banners is
/// a conflict.
#[test]
fn cached_cards_keep_their_banner_or_none_across_restarts() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let account_id = fixture.root.account_id();
    let (manifest, core_only) = fixture.profile(1, "Ada", 100);
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .profile_cache()
        .put(account_id, &manifest, &core_only, 200)
        .unwrap();
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    let cached = reopened
        .profile_cache()
        .get(account_id, account_id)
        .unwrap()
        .unwrap();
    assert_eq!(cached.card(), core_only.card());
    assert_eq!(cached.card().unsigned.ext.banner, None);

    let (manifest, with_banner) = fixture.profile_with_banner(2, "Ada", 300, Some("abstract-01"));
    assert_eq!(
        reopened
            .profile_cache()
            .put(account_id, &manifest, &with_banner, 400)
            .unwrap(),
        ProfileCachePutOutcome::Updated
    );
    drop(reopened);

    let reopened = Store::open(Some(temp.path())).unwrap();
    let cached = reopened
        .profile_cache()
        .get(account_id, account_id)
        .unwrap()
        .unwrap();
    assert_eq!(cached.card(), with_banner.card());
    let expected = ProfileBannerKey::new("abstract-01".to_owned()).unwrap();
    assert_eq!(cached.card().unsigned.ext.banner, Some(expected));
    for other in [None, Some("abstract-02")] {
        let (manifest, conflict) = fixture.profile_with_banner(2, "Ada", 500, other);
        assert!(matches!(
            reopened
                .profile_cache()
                .put(account_id, &manifest, &conflict, 600),
            Err(ProfileCacheStoreError::ConflictingProfile)
        ));
    }
}

#[test]
fn profile_search_privacy() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let (manifest, profile) = fixture.profile(1, "Ada", 100);
    let store = Store::open(Some(temp.path())).unwrap();
    let unknown_owner = AccountId::from_bytes([99; 32]);

    assert!(matches!(
        store
            .profile_cache()
            .put(unknown_owner, &manifest, &profile, 200,),
        Err(ProfileCacheStoreError::ProfileNotVisible)
    ));
    assert!(
        store
            .profile_cache()
            .search(unknown_owner, "ada", 50)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn restart_rebuilds_a_corrupt_profile_cache_keeping_the_own_card() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let account_id = fixture.root.account_id();
    let (manifest, profile) = fixture.profile(1, "Ada", 100);
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .profile_cache()
        .put(account_id, &manifest, &profile, 200)
        .unwrap();
    let path = store.database_path();
    drop(store);

    let database = hub_store::open_database_file(path, false).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut index = write
            .open_table(TableDefinition::<&[u8], &[u8]>::new("profile_search_index"))
            .unwrap();
        let key = index
            .iter()
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .0
            .value()
            .to_vec();
        index.insert(key.as_slice(), &[2][..]).unwrap();
    }
    write.commit().unwrap();
    drop(database);

    // A cache of cards fetched again later: the store opens and the checks after open rebuild
    // it, keeping the account's own card, which still verifies.
    let reopened = Store::open(Some(temp.path())).unwrap();
    let findings = reopened.run_deferred_audits();
    assert!(findings.iter().any(|entry| {
        entry.table == "profile_cache" && entry.state == StoreTableState::Repaired
    }));
    assert_eq!(
        reopened
            .profile_cache()
            .search(account_id, "ada", 50)
            .unwrap()
            .len(),
        1
    );
}

/// A cached card that no longer decodes (here its device signature sits after the unsigned card)
/// is only a stale cache. The store opens, the checks after open drop it, and the publication rows
/// go with it, so this device sends its card to every contact again; nothing of it is fatal.
#[test]
fn restart_drops_an_undecodable_cached_card_and_publishes_again() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let account_id = fixture.root.account_id();
    let (manifest, profile) = fixture.profile(1, "Ada", 100);
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .profile_cache()
        .put(account_id, &manifest, &profile, 200)
        .unwrap();
    let peer = AccountId::from_bytes([9; 32]);
    store
        .record_profile_card_publication(
            peer,
            ProfileCardPublication {
                profile_revision: 1,
                manifest_id: manifest.manifest().manifest_id,
            },
        )
        .unwrap();
    let path = store.database_path();
    drop(store);

    // Today's value: version (2), cached time (8), length (4), then the card -- its version
    // byte, its 64-byte signature and the unsigned card. The old layout put the signature last.
    let database = hub_store::open_database_file(path, false).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut cache = write
            .open_table(TableDefinition::<&[u8], &[u8]>::new("profile_cache"))
            .unwrap();
        let (key, value) = {
            let row = cache.iter().unwrap().next().unwrap().unwrap();
            (row.0.value().to_vec(), row.1.value().to_vec())
        };
        let (header, card) = value.split_at(14);
        let mut old = header.to_vec();
        old.push(card[0]);
        old.extend_from_slice(&card[65..]);
        old.extend_from_slice(&card[1..65]);
        cache.insert(key.as_slice(), old.as_slice()).unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let reopened = Store::open(Some(temp.path())).unwrap();
    let findings = reopened.run_deferred_audits();
    assert!(findings.iter().any(|entry| {
        entry.table == "profile_cache" && entry.state == StoreTableState::Repaired
    }));
    assert!(
        reopened
            .profile_cache()
            .get(account_id, account_id)
            .unwrap()
            .is_none()
    );
    assert!(reopened.profile_card_publications().unwrap().is_empty());
}

fn device(marker: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [
                [marker; 32],
                [marker.wrapping_add(1); 32],
                [marker.wrapping_add(2); 32],
            ],
            index: 0,
        },
    )
    .unwrap()
}
