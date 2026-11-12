//! Live-card transaction, authority-race and restart regression tests.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use hub_core::{governance::GovernanceRefs, hub_card::HubCardUnsigned, ids::IrohEndpointId};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_viewbase::ManifestCatalog;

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
    account_id: AccountId,
    governance: Vec<GovernanceEnvelope>,
    manifest: ValidatedManifest,
    first: HubCard,
    second: HubCard,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [[11; 32], [12; 32], [13; 32]],
                index: 0,
            },
        )
        .unwrap();
        let authorize = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([14; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let governance = vec![authorize];
        let complete = validate_complete_governance(root.account_id(), &governance).unwrap();
        let manifest_value = complete.authority_snapshot().unwrap().manifest().clone();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&manifest_value, &governance)
            .unwrap();
        let manifest = catalog
            .validated_manifest(manifest_value.manifest_id)
            .unwrap();
        let card = |rotation_epoch| {
            device
                .sign_hub_card(HubCardUnsigned {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    rotation_epoch,
                    signer_device_id: device.device_id(),
                    signer_device_generation: device.generation(),
                    signer_public_key: device.signing_key().public_key(),
                    iroh_endpoint_id: IrohEndpointId::from_bytes([14; 32]),
                    route: None,
                    manifest_id: manifest_value.manifest_id,
                    manifest_generation: manifest_value.id_body.generation,
                    inline_manifest_proof: None,
                })
                .unwrap()
        };
        let first = card(1);
        let second = card(2);
        Self {
            account_id: root.account_id(),
            governance,
            manifest,
            first,
            second,
        }
    }
}

fn prepare(
    store: &crate::Store,
    fixture: &Fixture,
    card: &HubCard,
    _now_ms: u64,
) -> PreparedLocalRouteMutation {
    let read = store.database().begin_read().unwrap();
    let prepared =
        prepare_refresh_route_in_read(&read, &fixture.manifest, card, &fixture.governance).unwrap();
    drop(read);
    prepared
}

fn install_authority(store: &crate::Store, fixture: &Fixture) {
    store
        .governance()
        .merge_closure(
            &fixture.governance,
            fixture
                .manifest
                .manifest()
                .id_body
                .governance_heads
                .as_slice(),
        )
        .unwrap();
    store.manifests().put_trusted(&fixture.manifest).unwrap();
}

fn commit(store: &crate::Store, prepared: &PreparedLocalRouteMutation) {
    let write = store.database().begin_write().unwrap();
    let checked = check_prepared_refresh_route_in_write(&write, prepared).unwrap();
    apply_checked_refresh_route_in_write(checked).unwrap();
    write.commit().unwrap();
}

#[test]
fn prepared_local_route_uses_only_point_guards_and_survives_restart() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    {
        let store = crate::Store::open(Some(temp.path())).unwrap();
        install_authority(&store, &fixture);
        let prepared = prepare(&store, &fixture, &fixture.first, 10);
        crate::peer_governance::reset_prepared_writer_activity();
        let activity_guard = crate::peer_governance::begin_prepared_writer_activity();
        commit(&store, &prepared);
        drop(activity_guard);
        let activity = crate::peer_governance::prepared_writer_activity();
        assert!(activity.point_reads > 0);
        assert_eq!(activity.manifest_scans, 0);
        assert_eq!(activity.manifest_decodes, 0);
        assert_eq!(activity.manifest_trust_reductions, 0);
        assert_eq!(activity.manifest_quota_computations, 0);
        assert_eq!(activity.hub_card_scans, 0);
        assert_eq!(activity.hub_card_decodes, 0);
        assert_eq!(activity.hub_card_trust_reductions, 0);
    }
    let reopened = crate::Store::open(Some(temp.path())).unwrap();
    let stored = reopened
        .hub_cards()
        .local_route_card(fixture.account_id)
        .unwrap()
        .unwrap();
    assert_eq!(stored, fixture.first);
}

#[test]
fn prepared_local_route_descriptor_race_fails_before_route_write() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    install_authority(&store, &fixture);
    let first = prepare(&store, &fixture, &fixture.first, 10);
    commit(&store, &first);
    let second = prepare(&store, &fixture, &fixture.second, 11);
    let current_revision = second
        .hub_card_revision
        .expected
        .as_deref()
        .map(decode_current_revision)
        .transpose()
        .unwrap()
        .unwrap_or(0);
    let raced = encode_current_revision(current_revision + 1).unwrap();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::HUB_CARD_CURRENT)
        .unwrap()
        .insert(CURRENT_DESCRIPTOR_REVISION_KEY, raced.as_slice())
        .unwrap();
    write.commit().unwrap();

    let write = store.database().begin_write().unwrap();
    assert!(matches!(
        check_prepared_refresh_route_in_write(&write, &second),
        Err(HubCardStoreError::PreparedStateChanged)
    ));
    drop(write);
    assert_eq!(
        store
            .hub_cards()
            .local_route_card(fixture.account_id)
            .unwrap()
            .unwrap(),
        fixture.first
    );
}

#[test]
fn prepared_local_route_abort_leaves_no_partial_state_after_restart() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    {
        let store = crate::Store::open(Some(temp.path())).unwrap();
        install_authority(&store, &fixture);
        let first = prepare(&store, &fixture, &fixture.first, 10);
        commit(&store, &first);
        let second = prepare(&store, &fixture, &fixture.second, 11);
        let write = store.database().begin_write().unwrap();
        let checked = check_prepared_refresh_route_in_write(&write, &second).unwrap();
        assert_eq!(
            apply_checked_refresh_route_in_write(checked).unwrap(),
            HubCardPutOutcome::Updated
        );
        drop(write);
    }
    let reopened = crate::Store::open(Some(temp.path())).unwrap();
    let route = reopened
        .hub_cards()
        .local_route_card(fixture.account_id)
        .unwrap()
        .unwrap();
    assert_eq!(route, fixture.first);
    hub_crypto::verify_hub_card(
        &route,
        &hub_crypto::TestValidatedManifest(fixture.manifest.manifest()),
    )
    .unwrap();
}

#[test]
fn prepared_local_route_rejects_unpersisted_authority_across_restart() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    {
        let store = crate::Store::open(Some(temp.path())).unwrap();
        let read = store.database().begin_read().unwrap();
        assert!(matches!(
            prepare_refresh_route_in_read(
                &read,
                &fixture.manifest,
                &fixture.first,
                &fixture.governance,
            ),
            Err(HubCardStoreError::AuthorityMismatch)
        ));
    }
    let reopened = crate::Store::open(Some(temp.path())).unwrap();
    assert!(
        reopened
            .hub_cards()
            .local_route_card(fixture.account_id)
            .unwrap()
            .is_none()
    );
    assert!(
        reopened
            .manifests()
            .get_trusted(fixture.account_id, fixture.manifest.manifest_id())
            .unwrap()
            .is_none()
    );
}

/// SW-17: a governance change the device had no time to follow with its card -- an approver
/// killed between its commit of a new device and its route refresh -- leaves the card naming
/// the manifest before. That card is stale and the next refresh replaces it; the startup audit
/// must not report it as a corrupt table.
#[test]
fn a_card_a_later_governance_change_left_behind_audits_as_stale_not_corrupt() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    install_authority(&store, &fixture);
    commit(&store, &prepare(&store, &fixture, &fixture.first, 10));
    audit(&store.database()).unwrap();

    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let joined = DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[21; 32], [22; 32], [23; 32]],
            index: 0,
        },
    )
    .unwrap();
    let mut governance = fixture.governance.clone();
    governance.push(
        root.authorize_device(
            &joined,
            IrohEndpointId::from_bytes([24; 32]),
            GovernanceRefs::new(vec![fixture.governance[0].unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap(),
    );
    let complete = validate_complete_governance(fixture.account_id, &governance).unwrap();
    let manifest = complete.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &governance).unwrap();
    store
        .governance()
        .merge_closure(&governance, manifest.id_body.governance_heads.as_slice())
        .unwrap();
    store
        .manifests()
        .put_trusted(&catalog.validated_manifest(manifest.manifest_id).unwrap())
        .unwrap();

    audit(&store.database()).expect("a stale card is not a corrupt table");
}
