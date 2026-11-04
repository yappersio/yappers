//! Large projection fixtures. Seed a shape-valid checkpoint directly so these tests measure
//! projection costs rather than the unrelated cost of authoring thousands of relationships.
use crate::{AccountInitializationOutcome, HubApp, InitialVaultProtector};
use hub_core::{
    account_view::derive_account_view_id,
    bounded::BoundedVec,
    codec::encode_canonical_body,
    ids::{AccountId, FriendRequestId, ManifestId, RelationshipEventId},
    view::{ContactView, RelationshipEventProvenance},
    wire::{ContactState, WireVersion},
};

pub(crate) fn account(n: u32) -> AccountId {
    let mut bytes = [0; 32];
    bytes[..4].copy_from_slice(&n.to_be_bytes());
    AccountId::from_bytes(bytes)
}

pub(crate) fn contacts(count: u32) -> (tempfile::TempDir, HubApp, AccountId) {
    contacts_with_accounts((1..=count).map(account).collect())
}

pub(crate) fn contacts_with_accounts(
    peer_accounts: Vec<AccountId>,
) -> (tempfile::TempDir, HubApp, AccountId) {
    contacts_inner(peer_accounts, false)
}

pub(crate) fn contacts_profiled_with_accounts(
    peers: Vec<AccountId>,
) -> (tempfile::TempDir, HubApp, AccountId) {
    contacts_inner(peers, true)
}
fn contacts_inner(
    mut peer_accounts: Vec<AccountId>,
    profiled: bool,
) -> (tempfile::TempDir, HubApp, AccountId) {
    peer_accounts.sort_unstable();
    peer_accounts.dedup();
    let dir = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(dir.path())).unwrap();
    let password = hub_crypto::VaultPassword::new("limits projection fixture");
    let AccountInitializationOutcome::Ready(initialized) = app.create_seeded_account_fixture(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        InitialVaultProtector::Password(&password),
    ).unwrap() else { panic!("fresh account") };
    let local = initialized.identity().account_id();
    if profiled {
        let device = app.unlock_local_device_password(&password, 1).unwrap();
        app.profile_authoring()
            .set(
                device.signing_device(),
                crate::ProfileUpdate {
                    display_name: hub_core::domain::ProfileDisplayName::new("Limits owner".into())
                        .unwrap(),
                    about: None,
                    status: None,
                    avatar: crate::ProfileAvatarUpdate::Keep,
                    banner: crate::ProfileBannerUpdate::Keep,
                },
                1_000,
            )
            .unwrap();
    }
    if profiled {
        let device = app.unlock_local_device_password(&password, 1).unwrap();
        let authority = app.current_manifest_authority(local).unwrap();
        let mnemonic = hub_crypto::AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap();
        crate::friend_test_support::install_local(
            &app,
            &mnemonic,
            device.signing_device(),
            authority.operations(),
        );
        app.rebuild_account_view(local).unwrap();
        app.profile_search()
            .author_local_profile_card(device.signing_device(), 2_000)
            .unwrap();
    }
    let mut checkpoint = app
        .store()
        .account_views()
        .load_current_checkpoint(local)
        .unwrap()
        .unwrap();
    checkpoint.snapshot.id_body.contacts = BoundedVec::new(
        peer_accounts
            .iter()
            .copied()
            .map(|peer| {
                let provenance = |event_account| RelationshipEventProvenance {
                    version: WireVersion::new(),
                    event_account,
                    event_id: RelationshipEventId::from_bytes([1; 32]),
                    author_manifest_id: ManifestId::from_bytes([2; 32]),
                    governance_heads: Default::default(),
                    freeze_governance_ids: Default::default(),
                };
                ContactView {
                    version: WireVersion::new(),
                    peer_account: peer,
                    state: ContactState::ACCEPTED,
                    request_id: Some(FriendRequestId::from_bytes([1; 16])),
                    requested: Some(provenance(peer)),
                    accepted: Some(provenance(local)),
                    private_policy_operation_id: None,
                }
            })
            .collect(),
    )
    .unwrap();
    checkpoint.snapshot.view_id = derive_account_view_id(&checkpoint.snapshot.id_body).unwrap();
    let mut documents = checkpoint.frontier.documents.as_slice().to_vec();
    let mut peers = Vec::new();
    for peer in peer_accounts.iter().copied() {
        let descriptor = hub_core::document::SyncDocumentDescriptor::relationship(
            hub_core::document::RelationshipDocumentIdBody {
                version: WireVersion::new(),
                owner_account: local,
                peer_account: peer,
                generation: 1,
            },
        );
        documents.push(hub_core::account_view::AccountDocumentFrontier {
            document_id: descriptor.derive_document_id().unwrap(),
            descriptor,
            revision: 1,
            heads: Default::default(),
        });
        peers.push(hub_core::peer_governance::PeerGovernanceFrontier {
            version: WireVersion::new(),
            local_account: local,
            peer_account: peer,
            revision: 1,
            evidence_set_hash: hub_core::ids::PeerGovernanceEvidenceSetHash::from_bytes([3; 32]),
            record_count: 1,
            canonical_bytes: 100,
            refresh_required: false,
        });
    }
    documents.sort_by_key(|d| d.document_id);
    checkpoint.frontier.documents = BoundedVec::new(documents).unwrap();
    checkpoint.frontier.peer_governance = BoundedVec::new(peers).unwrap();
    checkpoint.validate_integrity().unwrap();
    let path = app.store().database_path();
    drop(initialized);
    drop(app);
    let db = redb::Database::open(path).unwrap();
    let write = db.begin_write().unwrap();
    write
        .open_table(redb::TableDefinition::<&[u8], &[u8]>::new(
            "account_view_checkpoints",
        ))
        .unwrap()
        .insert(
            local.as_bytes().as_slice(),
            encode_canonical_body(&checkpoint).unwrap().as_slice(),
        )
        .unwrap();
    let accepted: Vec<u8> = peer_accounts
        .iter()
        .flat_map(|peer| peer.as_bytes().iter().copied())
        .collect();
    write
        .open_table(redb::TableDefinition::<&[u8], &[u8]>::new(
            "account_view_accepted_contacts",
        ))
        .unwrap()
        .insert(local.as_bytes().as_slice(), accepted.as_slice())
        .unwrap();
    {
        let mut table = write
            .open_table(redb::TableDefinition::<&[u8], &[u8]>::new(
                "account_view_accepted_peers",
            ))
            .unwrap();
        table
            .insert(local.as_bytes().as_slice(), [1].as_slice())
            .unwrap();
        for peer in &peer_accounts {
            let mut key = local.as_bytes().to_vec();
            key.extend_from_slice(peer.as_bytes());
            table.insert(key.as_slice(), [].as_slice()).unwrap();
        }
    }
    write.commit().unwrap();
    drop(db);
    let app = HubApp::open(Some(dir.path())).unwrap();
    (dir, app, local)
}
