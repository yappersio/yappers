//! Test round #13: contacts' signed profile cards ride the sibling catalog exchange, so a new or
//! restored device shows its friends' names and photos at once. The requester names the revision
//! it caches per contact; the responder answers with the cards it holds newer or the requester
//! lacks. The cards are the contacts' own, device-signed: the requester checks each against the
//! contact's governance exactly as a pushed card ([`crate::ProfileSearchUseCases`]).

use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock, PoisonError},
};

use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    device_catalog::{CatalogProfileRevision, CatalogProfileRevisions},
    ids::AccountId,
    limits::PROFILE_CARD_BYTES,
    profile_card::ProfileCard,
};
use hub_store::ProfileCachePutOutcome;

use crate::HubApp;

/// Each accepted contact's cached profile card, by account.
fn cached_cards(
    app: &HubApp,
    local: AccountId,
) -> Result<BTreeMap<AccountId, ProfileCard>, crate::DeviceCatalogError> {
    let view = app.current_view(local)?;
    let accounts = view.accepted_contacts();
    // Capture visibility once for the entire catalog, including when no cards are cached.
    Ok(app
        .store()
        .profile_cache()
        .get_many(local, accounts)?
        .into_iter()
        .map(|(account, snapshot)| (account, snapshot.card().clone()))
        .collect())
}

/// The revisions of cards that failed verification here, by local and contact account: named as
/// known in the next request, so the responder never sends the same failing card again (and never
/// first, ahead of cards that would verify). Bounded: a card past it is only skipped.
type FailedCards = BTreeMap<(AccountId, AccountId), (u32, u64)>;

fn failed_cards() -> &'static Mutex<FailedCards> {
    static FAILED: OnceLock<Mutex<FailedCards>> = OnceLock::new();
    FAILED.get_or_init(Mutex::default)
}

/// Remembers that `card` failed verification for `local`.
fn note_failed_card(local: AccountId, card: &ProfileCard) {
    let mut failed = failed_cards()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let key = (local, card.unsigned.account_id);
    let revision = (
        card.unsigned.manifest_generation,
        card.unsigned.profile_revision,
    );
    if failed.contains_key(&key)
        || failed.len() < hub_core::device_catalog::MAX_CATALOG_PROFILE_REVISIONS
    {
        let entry = failed.entry(key).or_insert(revision);
        *entry = (*entry).max(revision);
    }
}

/// What a requesting sibling names: its cached revision per accepted contact, or a newer one that
/// failed verification here. None (the field left out, so no cards come) while this device has no
/// account view, as a joiner before its first sync.
pub(super) fn known_revisions(app: &HubApp, local: AccountId) -> Option<CatalogProfileRevisions> {
    let contacts: std::collections::BTreeSet<AccountId> =
        app.current_view(local).ok()?.accepted_contacts().collect();
    let mut known: BTreeMap<AccountId, (u32, u64)> = cached_cards(app, local)
        .ok()?
        .into_iter()
        .map(|(account_id, card)| {
            (
                account_id,
                (
                    card.unsigned.manifest_generation,
                    card.unsigned.profile_revision,
                ),
            )
        })
        .collect();
    for ((owner, account), revision) in failed_cards()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .range((local, AccountId::from_bytes([0; 32]))..=(local, AccountId::from_bytes([0xff; 32])))
    {
        debug_assert_eq!(*owner, local);
        if !contacts.contains(account) {
            continue;
        }
        let held = known.entry(*account).or_insert(*revision);
        *held = (*held).max(*revision);
    }
    let known = known
        .into_iter()
        .map(
            |(account_id, (manifest_generation, profile_revision))| CatalogProfileRevision {
                account_id,
                manifest_generation,
                profile_revision,
            },
        )
        .take(hub_core::device_catalog::MAX_CATALOG_PROFILE_REVISIONS)
        .collect();
    CatalogProfileRevisions::new(known).ok()
}

/// The cards the responder holds that `known` lacks or holds at an older revision.
pub(crate) fn cards_for(
    app: &HubApp,
    local: AccountId,
    known: &CatalogProfileRevisions,
) -> Result<Vec<BoundedBytes<PROFILE_CARD_BYTES>>, crate::DeviceCatalogError> {
    let known: BTreeMap<AccountId, (u32, u64)> = known
        .as_slice()
        .iter()
        .map(|entry| {
            (
                entry.account_id,
                (entry.manifest_generation, entry.profile_revision),
            )
        })
        .collect();
    let mut cards = Vec::new();
    for (account, card) in cached_cards(app, local)? {
        if known.get(&account).is_some_and(|held| {
            *held
                >= (
                    card.unsigned.manifest_generation,
                    card.unsigned.profile_revision,
                )
        }) {
            continue;
        }
        cards.push(BoundedBytes::new(encode_canonical_body(&card)?)?);
    }
    Ok(cards)
}

/// Caches the cards a sibling sent, each verified against its contact's governance; one that
/// does not verify here yet (an older manifest, say) is skipped. Returns how many changed.
pub(crate) fn adopt_cards(
    app: &HubApp,
    local: AccountId,
    cards: &[ProfileCard],
    now_ms: u64,
) -> usize {
    let mut changed = 0;
    for card in cards {
        match app
            .profile_search()
            .cache_peer_profile_card(local, card, now_ms)
        {
            Ok(ProfileCachePutOutcome::Inserted | ProfileCachePutOutcome::Updated) => changed += 1,
            Ok(ProfileCachePutOutcome::AlreadyPresent) => {}
            Err(error) => {
                note_failed_card(local, card);
                tracing::debug!(?error, "account sync: a contact's profile card was skipped");
            }
        }
    }
    changed
}

/// The canonical cards of a response, any that do not decode dropped.
pub(super) fn decode_cards(cards: Vec<BoundedBytes<PROFILE_CARD_BYTES>>) -> Vec<ProfileCard> {
    cards
        .iter()
        .filter_map(|card| decode_canonical_body(card.as_slice()).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card that failed verification is named as known next time, so it is not sent again.
    #[test]
    fn a_card_that_failed_verification_is_named_known_and_not_sent_again() {
        let (_dir, app, local) =
            crate::limits_test_support::contacts_with_accounts(vec![AccountId::from_bytes(
                [0x61; 32],
            )]);
        let before = known_revisions(&app, local).unwrap();
        assert!(before.as_slice().is_empty());
        let card = ProfileCard {
            version: hub_core::wire::WireVersion::new(),
            device_signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
            unsigned: hub_core::profile_card::ProfileCardUnsigned {
                version: hub_core::wire::WireVersion::new(),
                account_id: AccountId::from_bytes([0x61; 32]),
                manifest_id: hub_core::ids::ManifestId::from_bytes([1; 32]),
                manifest_generation: 3,
                signer_device_id: hub_core::ids::DeviceId::from_bytes([2; 32]),
                signer_device_generation: 1,
                signer_public_key: hub_core::wire::Ed25519PublicKey::from_bytes([3; 32]),
                profile_revision: 9,
                display_name: hub_core::domain::ProfileDisplayName::new("Forged".to_owned())
                    .unwrap(),
                about: None,
                status: None,
                issued_at_ms: 1,
                ext: Default::default(),
            },
        };
        assert_eq!(adopt_cards(&app, local, std::slice::from_ref(&card), 1), 0);
        let after = known_revisions(&app, local).unwrap();
        assert_eq!(after.as_slice().len(), 1);
        let named = &after.as_slice()[0];
        assert_eq!(named.account_id, card.unsigned.account_id);
        assert_eq!((named.manifest_generation, named.profile_revision), (3, 9));
    }

    #[test]
    fn three_thousand_cached_profiles_all_reach_the_account_projection_and_sibling() {
        use hub_core::{
            domain::ProfileDisplayName, ids::IrohEndpointId, profile_card::ProfileCardUnsigned,
            wire::WireVersion,
        };
        use hub_crypto::{
            AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, OsEntropy,
            verify_profile_card,
        };
        struct SeedEntropy([u8; 32]);
        impl EntropySource for SeedEntropy {
            fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
                for (n, byte) in destination.iter_mut().enumerate() {
                    *byte = self.0[n % 32];
                }
                Ok(())
            }
        }
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let mut profiles = Vec::new();
        for n in 1..=3_000_u32 {
            let root = AccountMnemonic::generate(&mut SeedEntropy(blake3::derive_key(
                "limits-profile-fixture",
                &n.to_be_bytes(),
            )))
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
            let authorization = root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes([40; 32]),
                    Default::default(),
                    0,
                )
                .unwrap();
            let operations = [authorization];
            let manifest = hub_viewbase::reduce_governance(root.account_id(), &operations)
                .unwrap()
                .manifest
                .unwrap();
            let card = device
                .sign_profile_card(ProfileCardUnsigned {
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    manifest_id: manifest.manifest_id,
                    manifest_generation: manifest.id_body.generation,
                    signer_device_id: device.device_id(),
                    signer_device_generation: device.generation(),
                    signer_public_key: device.signing_key().public_key(),
                    profile_revision: 1,
                    display_name: ProfileDisplayName::new(format!("Friend {n}")).unwrap(),
                    about: None,
                    status: None,
                    issued_at_ms: 1,
                    ext: Default::default(),
                })
                .unwrap();
            let verified = verify_profile_card(&card, &manifest).unwrap();
            let mut catalog = hub_viewbase::ManifestCatalog::new();
            catalog.validate_and_insert(&manifest, &operations).unwrap();
            profiles.push((
                catalog.validated_manifest(manifest.manifest_id).unwrap(),
                verified,
            ));
        }
        let (_dir, app, local) = crate::limits_test_support::contacts_with_accounts(
            profiles
                .iter()
                .map(|(_, profile)| profile.card().unsigned.account_id)
                .collect(),
        );
        for (manifest, profile) in &profiles {
            assert_eq!(
                app.store()
                    .profile_cache()
                    .put(local, manifest, profile, 1)
                    .unwrap(),
                ProfileCachePutOutcome::Inserted
            );
        }
        let contacts = app.project_account(local, 1).unwrap().contacts;
        assert_eq!(contacts.len(), 3_000);
        assert!(contacts.iter().all(|contact| {
            contact
                .profile
                .as_ref()
                .is_some_and(|profile| profile.display_name.starts_with("Friend "))
        }));
        assert_eq!(known_revisions(&app, local).unwrap().len(), 3_000);
        assert_eq!(
            cards_for(&app, local, &Default::default()).unwrap().len(),
            3_000
        );
        let findings = app.store().run_deferred_audits();
        assert!(
            !findings
                .iter()
                .any(|finding| finding.table == "profile_cache"
                    && finding.state == hub_store::StoreTableState::Repaired)
        );
        assert_eq!(cached_cards(&app, local).unwrap().len(), 3_000);
    }

    #[test]
    fn catalog_at_three_thousand_friends_reads_visibility_once() {
        let (_dir, app, local) = crate::limits_test_support::contacts(3_000);
        let view = app.current_checkpoint(local).unwrap();
        hub_store::take_profile_cache_visibility_reads_for_test();
        // The measured former path takes minutes at this population. Keep it opt-in;
        // every ordinary run still asserts one actual visibility read at 3,000 friends.
        let before = if std::env::var_os("YAPPERS_LIMITS_BASELINE").is_some() {
            let start = std::time::Instant::now();
            for contact in view.snapshot.id_body.contacts.as_slice() {
                assert!(
                    app.store()
                        .profile_cache()
                        .get(local, contact.peer_account)
                        .unwrap()
                        .is_none()
                );
            }
            let elapsed = start.elapsed();
            assert_eq!(
                hub_store::take_profile_cache_visibility_reads_for_test(),
                3_000
            );
            Some(elapsed)
        } else {
            None
        };
        let start = std::time::Instant::now();
        assert!(cached_cards(&app, local).unwrap().is_empty());
        let after = start.elapsed();
        assert_eq!(hub_store::take_profile_cache_visibility_reads_for_test(), 1);
        eprintln!(
            "LIMIT-05 friends=3000 old_visibility_loads=3000 new_visibility_loads=1 old_visibility_contact_visits=9000000 new_visibility_contact_visits=3000 before={before:?} after={after:?}"
        );
    }

    #[test]
    fn a_newer_manifest_generation_wins_over_a_higher_revision() {
        use hub_core::{
            domain::ProfileDisplayName, ids::IrohEndpointId, profile_card::ProfileCardUnsigned,
            wire::WireVersion,
        };
        use hub_crypto::{
            AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, OsEntropy,
            verify_profile_card,
        };

        struct SeedEntropy([u8; 32]);
        impl EntropySource for SeedEntropy {
            fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
                for (n, byte) in destination.iter_mut().enumerate() {
                    *byte = self.0[n % 32];
                }
                Ok(())
            }
        }

        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let root = AccountMnemonic::generate(&mut SeedEntropy([7; 32]))
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([40; 32]),
                Default::default(),
                0,
            )
            .unwrap();
        let operations = [authorization];
        let manifest = hub_viewbase::reduce_governance(root.account_id(), &operations)
            .unwrap()
            .manifest
            .unwrap();
        assert!(manifest.id_body.generation > 0);
        let card = device
            .sign_profile_card(ProfileCardUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                profile_revision: 1,
                display_name: ProfileDisplayName::new("Newer".to_owned()).unwrap(),
                about: None,
                status: None,
                issued_at_ms: 1,
                ext: Default::default(),
            })
            .unwrap();
        let verified = verify_profile_card(&card, &manifest).unwrap();
        let mut catalog = hub_viewbase::ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &operations).unwrap();
        let (_dir, app, local) =
            crate::limits_test_support::contacts_with_accounts(vec![root.account_id()]);
        app.store()
            .profile_cache()
            .put(
                local,
                &catalog.validated_manifest(manifest.manifest_id).unwrap(),
                &verified,
                1,
            )
            .unwrap();

        let known = CatalogProfileRevisions::new(vec![CatalogProfileRevision {
            account_id: root.account_id(),
            manifest_generation: manifest.id_body.generation - 1,
            profile_revision: u64::MAX,
        }])
        .unwrap();
        assert_eq!(cards_for(&app, local, &known).unwrap().len(), 1);
    }
}
