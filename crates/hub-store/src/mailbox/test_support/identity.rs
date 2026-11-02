//! Existing identity installer setup stays isolated until phase 5 changes its format.
//! Packet/governance evidence exercised by these tests always uses current formats.

use super::*;
use hub_core::{
    account_view::*,
    device_sync::SyncHeads,
    document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
    governance::GovernanceRefs,
    ids::{FriendRequestId, ManifestId, RelationshipEventId},
    peer_governance::{
        PeerGovernanceEvidenceSetHashBody, PeerGovernanceFrontier,
        derive_peer_governance_evidence_set_hash,
    },
    relationship_store::RelationshipQuarantineFrontier,
    view::{
        ContactView, RelationshipEventProvenance, RelationshipFreezeGovernanceIds,
        RelationshipGovernanceHeads, SpaceDirectoryViews, TrustedSourceHeads,
    },
    wire::{ContactState, WireVersion},
};
use hub_crypto::{VaultPassword, VaultRecord};

pub(super) fn install(
    store: &crate::Store,
    local: &TestAccount,
) -> hub_core::manifest::DeviceManifest {
    type IdentityKey = (AccountId, hub_core::ids::DeviceId, u32);
    type IdentityCache =
        std::sync::Mutex<std::collections::BTreeMap<IdentityKey, crate::InitialIdentity>>;
    static INITIAL: std::sync::OnceLock<IdentityCache> = std::sync::OnceLock::new();
    let mut cached = INITIAL.get_or_init(Default::default).lock().unwrap();
    let identity = cached
        .entry((
            local.account(),
            local.device.device_id(),
            local.device.generation(),
        ))
        .or_insert_with(|| {
            let mut entropy = Entropy(101);
            let password = VaultPassword::new("mailbox-local-test");
            let root_vault =
                VaultRecord::seal_root_password(&local.mnemonic, &password, &mut entropy).unwrap();
            let device_vault = VaultRecord::seal_device_password(
                local.account(),
                &local.device,
                &local.endpoint,
                &password,
                &mut entropy,
            )
            .unwrap();
            let authorization = local
                .root
                .authorize_device(
                    &local.device,
                    local.endpoint.endpoint_id(),
                    GovernanceRefs::new(vec![]).unwrap(),
                    0,
                )
                .unwrap();
            crate::InitialIdentity::new(root_vault, device_vault, authorization).unwrap()
        });
    store.install_initial_identity(identity).unwrap()
}

pub(super) fn accept(
    store: &crate::Store,
    local_account: AccountId,
    local_manifest: &hub_core::manifest::DeviceManifest,
    peer_account: AccountId,
) {
    relationship_view(
        store,
        local_account,
        local_manifest,
        peer_account,
        Some(ContactState::ACCEPTED),
    );
}
pub(super) fn unaccept(
    store: &crate::Store,
    local_account: AccountId,
    local_manifest: &hub_core::manifest::DeviceManifest,
    peer_account: AccountId,
) {
    relationship_view(store, local_account, local_manifest, peer_account, None);
}
/// Supplies a pending projection input to isolated receive-boundary fixtures only.
pub(super) fn pending(
    store: &crate::Store,
    local_account: AccountId,
    local_manifest: &hub_core::manifest::DeviceManifest,
    peer_account: AccountId,
) {
    relationship_view(
        store,
        local_account,
        local_manifest,
        peer_account,
        Some(ContactState::PENDING),
    );
}
fn relationship_view(
    store: &crate::Store,
    local_account: AccountId,
    local_manifest: &hub_core::manifest::DeviceManifest,
    peer_account: AccountId,
    state: Option<ContactState>,
) {
    let relationship = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local_account,
        peer_account,
        generation: 1,
    };
    let descriptor = SyncDocumentDescriptor::relationship(relationship);
    let document_id = descriptor.derive_document_id().unwrap();
    let governance_hash_body =
        PeerGovernanceEvidenceSetHashBody::new(local_account, peer_account, Vec::new()).unwrap();
    let provenance = |event_account, marker| RelationshipEventProvenance {
        version: WireVersion::new(),
        event_id: RelationshipEventId::from_bytes([marker; 32]),
        event_account,
        author_manifest_id: ManifestId::from_bytes([marker.wrapping_add(1); 32]),
        governance_heads: RelationshipGovernanceHeads::new(Vec::new()).unwrap(),
        freeze_governance_ids: RelationshipFreezeGovernanceIds::new(Vec::new()).unwrap(),
    };
    let id_body = AccountViewIdBody {
        version: WireVersion::new(),
        account_id: local_account,
        manifest: local_manifest.clone(),
        source_heads: TrustedSourceHeads::new(Vec::new()).unwrap(),
        relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
        profile: None,
        contacts: ContactViews::new(if let Some(state) = state {
            vec![ContactView {
                version: WireVersion::new(),
                peer_account,
                state,
                request_id: Some(FriendRequestId::from_bytes([41; 16])),
                requested: Some(provenance(peer_account, 42)),
                accepted: (state == ContactState::ACCEPTED).then(|| provenance(local_account, 43)),
                private_policy_operation_id: None,
            }]
        } else {
            Vec::new()
        })
        .unwrap(),
        space_directory: SpaceDirectoryViews::new(Vec::new()).unwrap(),
    };
    let checkpoint = AccountViewCheckpoint {
        version: WireVersion::new(),
        account_id: local_account,
        frontier: AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id: local_account,
            governance_heads: AccountGovernanceHeads::new(
                local_manifest.id_body.governance_heads.as_slice().to_vec(),
            )
            .unwrap(),
            source_heads: TrustedSourceHeads::new(Vec::new()).unwrap(),
            quarantine: RelationshipQuarantineFrontier::empty(local_account).unwrap(),
            documents: AccountDocumentFrontiers::new(vec![AccountDocumentFrontier {
                document_id,
                descriptor,
                revision: 1,
                heads: SyncHeads::new(Vec::new()).unwrap(),
            }])
            .unwrap(),
            peer_governance: AccountPeerGovernanceFrontiers::new(vec![PeerGovernanceFrontier {
                version: WireVersion::new(),
                local_account,
                peer_account,
                revision: 0,
                evidence_set_hash: derive_peer_governance_evidence_set_hash(&governance_hash_body)
                    .unwrap(),
                record_count: 0,
                canonical_bytes: 0,
                refresh_required: false,
            }])
            .unwrap(),
        },
        snapshot: AccountViewSnapshot {
            version: WireVersion::new(),
            view_id: derive_account_view_id(&id_body).unwrap(),
            id_body,
        },
    };
    #[cfg(test)]
    crate::account_view::put_trusted_checkpoint_for_test(store, &checkpoint);
    #[cfg(all(not(test), feature = "test-support"))]
    {
        let db = store.database();
        let write = crate::durable_write(&db).unwrap();
        write
            .open_table(crate::schema::ACCOUNT_VIEW_CHECKPOINTS)
            .unwrap()
            .insert(
                local_account.as_bytes().as_slice(),
                hub_core::codec::encode_canonical_body(&checkpoint)
                    .unwrap()
                    .as_slice(),
            )
            .unwrap();
        crate::account_evidence::record_accepted_contacts_in_write(
            &write,
            local_account,
            &checkpoint,
        )
        .unwrap();
        write.commit().unwrap();
    }
}
