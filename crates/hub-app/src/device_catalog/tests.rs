use hub_core::ids::CatalogId;
use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    ids::{ManifestAuthorityEvidenceSetHash, PeerGovernanceEvidenceSetHash},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes},
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthoritySubject,
    },
};
use hub_crypto::{AccountMnemonic, EntropyError, EntropySource};

use super::*;
use crate::{AccountInitializationOutcome, InitialVaultProtector};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn summary(peer: u8, hash: u8) -> PeerGovernanceSummary {
    PeerGovernanceSummary {
        version: WireVersion::new(),
        peer_account: AccountId::from_bytes([peer; 32]),
        target_manifest_id: Some(hub_core::ids::ManifestId::from_bytes([hash; 32])),
        target_governance_op_ids: hub_core::governance::GovernanceRefs::new(vec![
            hub_core::ids::GovernanceOpId::from_bytes([hash; 32]),
        ])
        .unwrap(),
        evidence_set_hash: PeerGovernanceEvidenceSetHash::from_bytes([hash; 32]),
        record_count: 1,
        canonical_bytes: 100,
    }
}

#[test]
fn summary_pages_split_by_bytes_and_preserve_local_planning() {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
    let account = AccountId::from_bytes([11; 32]);
    let manifest = ManifestId::from_bytes([12; 32]);
    let summaries = BoundedVec::new((20..36).map(|peer| summary(peer, peer)).collect()).unwrap();
    let unsigned = CatalogRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: account,
        requester_device_id: device.device_id(),
        requester_device_generation: 1,
        requester_manifest_id: manifest,
        initiator_endpoint_id: IrohEndpointId::from_bytes([13; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes([14; 32]),
        request_nonce: CatalogRequestNonce::from_bytes([15; 32]),
        limit: 256,
    };
    let request = device.sign_catalog_request(unsigned).unwrap();
    let catalog_id = derive_catalog_id(&CatalogIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: account,
        entries: BoundedVec::new(vec![]).unwrap(),
        manifest_refs: BoundedVec::new(vec![]).unwrap(),
        hub_card_refs: BoundedVec::new(vec![]).unwrap(),
        peer_governance_summaries: summaries.clone(),
    })
    .unwrap();
    let pages = build_catalog_pages_with_budget(
        &request,
        &[],
        &[],
        &[],
        &summaries,
        catalog_id,
        manifest,
        &device,
        1500,
    )
    .unwrap();
    assert!(pages.len() > 1);
    for (index, page) in pages.iter().enumerate() {
        assert_eq!(page.unsigned.page_index, index as u32);
        assert_eq!(page.unsigned.complete, index + 1 == pages.len());
        assert!(!page.unsigned.peer_governance_summaries.is_empty());
        assert!(encode_canonical_body(page).unwrap().len() <= 1500);
        verify_catalog_page_signature(device.signing_key().public_key(), page).unwrap();
    }
    let assembled = assemble_catalog_peer_governance_summaries(account, &pages).unwrap();
    assert_eq!(assembled, summaries);
    assert!(
        plan_refreshes(summaries.as_slice(), assembled.as_slice()).is_empty(),
        "identical remote targets need no refresh when the full local list is retained"
    );
    let default = build_catalog_pages(
        &request,
        &[],
        &[],
        &[],
        &summaries,
        catalog_id,
        manifest,
        &device,
    )
    .unwrap();
    assert_eq!(default.len(), 1);
    assert!(
        build_catalog_pages_with_budget(
            &request,
            &[],
            &[],
            &[],
            &summaries,
            catalog_id,
            manifest,
            &device,
            MAX_CATALOG_SELECTED_BODY_BYTES + 1
        )
        .is_err()
    );
}

fn test_manifest(mnemonic: &str, value: u8) -> hub_core::manifest::DeviceManifest {
    let root = AccountMnemonic::import(mnemonic)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(value)).unwrap();
    let authorization = root
        .authorize_device(
            &device,
            IrohEndpointId::from_bytes([value.wrapping_add(1); 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    hub_viewbase::validate_complete_governance(
        root.account_id(),
        std::slice::from_ref(&authorization),
    )
    .unwrap()
    .authority_snapshot()
    .unwrap()
    .manifest()
    .clone()
}

/// R-SYNC-4/R-SYNC-5: a peer met without a relationship -- a Space member's closure the
/// session handshake persists -- stays out of the account evidence, so the stored
/// checkpoint stays current and the catalog summarizes no such peer.
#[test]
fn non_relationship_peer_closure_keeps_checkpoint_current() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = hub_crypto::VaultPassword::new("device-catalog-checkpoint-test");
    let AccountInitializationOutcome::Ready(initialized) = app
        .create_seeded_account_fixture(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            InitialVaultProtector::Password(&password),
        )
        .unwrap()
    else {
        panic!("fresh store must create account");
    };
    let account_id = initialized.identity().account_id();
    let initial = app
        .store()
        .account_views()
        .materialize_current_checkpoint(account_id)
        .unwrap()
        .unwrap();

    let peer_root = AccountMnemonic::import(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(151)).unwrap();
    let peer_authorization = peer_root
        .authorize_device(
            &peer_device,
            IrohEndpointId::from_bytes([152; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    app.store()
        .peer_governance()
        .merge_verified_closure(account_id, peer_root.account_id(), &[peer_authorization])
        .unwrap();

    assert_eq!(
        app.store()
            .account_views()
            .materialize_current_checkpoint(account_id)
            .unwrap(),
        Some(initial.clone())
    );
    assert_eq!(
        current_view_or_rebuild(&app, account_id)
            .unwrap()
            .materialize_checkpoint()
            .unwrap(),
        (*initial).clone()
    );
    let authority = app.current_manifest_authority(account_id).unwrap();
    assert!(
        initial_peer_governance_summaries(&app, &authority)
            .unwrap()
            .is_empty()
    );
    let (manifest, summaries) = manifest_and_summaries_from_checkpoint(&app, &initial).unwrap();
    assert_eq!(manifest, initial.snapshot.id_body.manifest);
    assert!(summaries.is_empty());
}

/// HIGH: a reserved peer whose pair snapshot has not arrived is summarized from the row view
/// exactly as its materialized checkpoint states it.
#[test]
fn a_reserved_peer_without_governance_is_summarized_from_the_view() {
    use crate::friend_private_decision::lifecycle_tests::AcceptedFixture;

    let fixture = AcceptedFixture::new();
    let app = Arc::clone(&fixture.app);
    let account = fixture.local.account_id();
    app.rebuild_account_view(account).unwrap();
    let peer = AccountId::from_bytes([203; 32]);
    let descriptor = hub_core::document::RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: account,
        peer_account: peer,
        generation: 1,
    };
    let entry = hub_core::device_catalog::CatalogEntry {
        version: WireVersion::new(),
        document_id: hub_core::document::derive_relationship_document_id(&descriptor).unwrap(),
        descriptor: hub_core::document::SyncDocumentDescriptor::relationship(descriptor),
        heads: hub_core::device_sync::SyncHeads::new(Vec::new()).unwrap(),
    };
    app.store()
        .relationships()
        .reserve_sibling_catalog(account, &[entry])
        .unwrap();
    app.rebuild_account_view(account).unwrap();

    let view = app
        .store()
        .account_views()
        .current_view(account)
        .unwrap()
        .unwrap();
    let (_, from_view) = manifest_and_summaries_from_view(&app, &view).unwrap();
    let checkpoint = view.materialize_checkpoint().unwrap();
    let (_, from_checkpoint) = manifest_and_summaries_from_checkpoint(&app, &checkpoint).unwrap();
    assert_eq!(
        from_view, from_checkpoint,
        "the view and checkpoint catalogs must agree"
    );
    assert!(
        from_view
            .as_slice()
            .iter()
            .any(|summary| summary.peer_account == peer),
        "the reserved peer is summarized"
    );
}

#[test]
fn catalog_authority_subject_and_signer_fail_closed_before_proof_use() {
    let manifest = test_manifest(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        11,
    );
    let requester = DeviceKeyBundle::generate(1, &mut PatternEntropy(21)).unwrap();
    let other = DeviceKeyBundle::generate(1, &mut PatternEntropy(31)).unwrap();
    let unsigned = CatalogRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: manifest.id_body.account_id,
        requester_device_id: requester.device_id(),
        requester_device_generation: requester.generation(),
        requester_manifest_id: manifest.manifest_id,
        initiator_endpoint_id: IrohEndpointId::from_bytes([41; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes([42; 32]),
        request_nonce: hub_core::wire::CatalogRequestNonce::from_bytes([43; 32]),
        limit: 1,
    };
    let request = CatalogRequest {
        version: WireVersion::new(),
        request_id: hub_core::device_catalog::derive_catalog_request_id(&unsigned).unwrap(),
        unsigned,
        device_signature: hub_core::wire::Ed25519Signature::from_bytes([44; 64]),
    };
    let commitment = ManifestAuthorityCommitment {
        version: WireVersion::new(),
        account_id: manifest.id_body.account_id,
        target_manifest_id: manifest.manifest_id,
        target_manifest_generation: manifest.id_body.generation,
        target_governance_heads: manifest.id_body.governance_heads.clone(),
        evidence_set_hash: ManifestAuthorityEvidenceSetHash::from_bytes([45; 32]),
        operation_count: 1,
        aggregate_closure_byte_count: 1,
    };
    let wrong_subject = requester
        .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            subject: ManifestAuthoritySubject::Catalog(
                hub_core::ids::CatalogRequestId::from_bytes([46; 32]),
            ),
            signer_device_id: requester.device_id(),
            signer_device_generation: requester.generation(),
            commitment: commitment.clone(),
        })
        .unwrap();
    let wrong_signer = other
        .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            subject: ManifestAuthoritySubject::Catalog(request.request_id),
            signer_device_id: other.device_id(),
            signer_device_generation: other.generation(),
            commitment,
        })
        .unwrap();
    for binding in [wrong_subject, wrong_signer] {
        let carrier = ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding,
            inline_manifest_proof: None,
        };
        assert!(matches!(
            validate_request_authority(&request, &carrier, &[], &manifest),
            Err(DeviceCatalogError::Unauthorized)
        ));
    }
}

/// App-content #1/#2: a request is checked before any page work, and only a request naming
/// an unknown manifest wakes account sync and the account authority refresh: at once when a
/// current device signed it, else at most once a minute.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_requests_are_authorized_first_and_only_a_signed_ahead_sibling_wakes_at_once() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let password = hub_crypto::VaultPassword::new("device-catalog-wake-test");
    let AccountInitializationOutcome::Ready(initialized) = app
        .create_seeded_account_fixture(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            InitialVaultProtector::Password(&password),
        )
        .unwrap()
    else {
        panic!("fresh store must create account");
    };
    let account_id = initialized.identity().account_id();
    let device = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .into_shared_signing_device();
    let manifest = app
        .store()
        .account_views()
        .materialize_current_checkpoint(account_id)
        .unwrap()
        .unwrap()
        .snapshot
        .id_body
        .manifest
        .clone();
    let endpoint = active_device(&manifest, device.device_id(), device.generation())
        .unwrap()
        .iroh_endpoint_id;
    let ingress = DeviceCatalogIngress::new_with_manifest(
        Arc::clone(&app),
        Arc::clone(&device),
        manifest.clone(),
    )
    .unwrap();
    let stranger = DeviceKeyBundle::generate(1, &mut PatternEntropy(90)).unwrap();
    let request = |signer: &DeviceKeyBundle, manifest_id: ManifestId, nonce: u8| {
        let unsigned = CatalogRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            requester_device_id: signer.device_id(),
            requester_device_generation: signer.generation(),
            requester_manifest_id: manifest_id,
            initiator_endpoint_id: endpoint,
            responder_endpoint_id: endpoint,
            request_nonce: CatalogRequestNonce::from_bytes([nonce; 32]),
            limit: 1,
        };
        signer.sign_catalog_request(unsigned).unwrap()
    };
    let carrier = |request: &CatalogRequest| ManifestAuthorityCarrier {
        version: WireVersion::new(),
        binding: device
            .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                subject: ManifestAuthoritySubject::Catalog(request.request_id),
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                commitment: ManifestAuthorityCommitment {
                    version: WireVersion::new(),
                    account_id,
                    target_manifest_id: manifest.manifest_id,
                    target_manifest_generation: manifest.id_body.generation,
                    target_governance_heads: manifest.id_body.governance_heads.clone(),
                    evidence_set_hash: ManifestAuthorityEvidenceSetHash::from_bytes([7; 32]),
                    operation_count: 1,
                    aggregate_closure_byte_count: 1,
                },
            })
            .unwrap(),
        inline_manifest_proof: None,
    };
    let wakes = app.subscribe_account_sync_wakes();
    let authority_wakes = app.subscribe_authority_refresh_wakes();
    let send = |peer: IrohEndpointId, request: CatalogRequest| {
        let carrier = carrier(&request);
        let ingress = &ingress;
        async move {
            ingress
                .handle(
                    AuthenticatedTransportPeer::from_endpoint_id(peer),
                    request,
                    carrier,
                    Vec::new(),
                )
                .await
        }
    };
    let unknown = ManifestId::from_bytes([77; 32]);

    // Another endpoint than the request names: refused before anything else, no wake.
    let refused = send(
        IrohEndpointId::from_bytes([5; 32]),
        request(&device, unknown, 1),
    )
    .await;
    assert!(matches!(refused, Err(DeviceCatalogServiceError::Rejected)));
    assert_eq!(*wakes.borrow(), 0);
    assert_eq!(*authority_wakes.borrow(), 0);
    assert_eq!(app.summary_targets.builds(), 0);

    // Unknown manifest, signed by a device this manifest does not hold, or not signed by
    // the device it names: one wake for both.
    let mut forged = request(&device, unknown, 3);
    forged.device_signature = hub_core::wire::Ed25519Signature::from_bytes([9; 64]);
    for unverified in [request(&stranger, unknown, 2), forged] {
        assert!(matches!(
            send(endpoint, unverified).await,
            Err(DeviceCatalogServiceError::ManifestNotCurrent)
        ));
    }
    assert_eq!(*wakes.borrow(), 1);
    assert_eq!(
        *authority_wakes.borrow(),
        1,
        "unverified ingress requests re-read the account authority at most once a minute"
    );

    // Unknown manifest signed by a current device: a sibling ahead, so account sync wakes for
    // every request while the forced authority re-read stays inside its spacing from the
    // unverified wake above.
    for nonce in [4, 5] {
        assert!(matches!(
            send(endpoint, request(&device, unknown, nonce)).await,
            Err(DeviceCatalogServiceError::ManifestNotCurrent)
        ));
    }
    assert_eq!(*wakes.borrow(), 3);
    assert_eq!(
        *authority_wakes.borrow(),
        1,
        "the unverified re-read covers the burst; a verified wake inside the spacing is coalesced"
    );
}

/// M2: the unverified ingress path keeps its own minute between authority re-reads, so a
/// stranger repeating a request cannot publish more often than the review accepted.
#[tokio::test(start_paused = true)]
async fn unverified_ingress_requests_re_read_the_authority_once_a_minute() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let password = hub_crypto::VaultPassword::new("unverified-authority-wake-test");
    let AccountInitializationOutcome::Ready(initialized) = app
        .create_seeded_account_fixture(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            InitialVaultProtector::Password(&password),
        )
        .unwrap()
    else {
        panic!("fresh store must create account");
    };
    let account_id = initialized.identity().account_id();
    let wakes = app.subscribe_authority_refresh_wakes();
    for _ in 0..20 {
        app.wake_authority_refresh_for_unverified_copy(account_id);
    }
    assert_eq!(*wakes.borrow(), 1, "a burst re-reads the authority once");
    tokio::time::advance(std::time::Duration::from_secs(59)).await;
    app.wake_authority_refresh_for_unverified_copy(account_id);
    assert_eq!(
        *wakes.borrow(),
        1,
        "the minute still holds at fifty-nine seconds"
    );
    tokio::time::advance(std::time::Duration::from_secs(1)).await;
    app.wake_authority_refresh_for_unverified_copy(account_id);
    assert_eq!(
        *wakes.borrow(),
        2,
        "a request a minute later re-reads again"
    );
}

/// M2: a sibling that repeats the verified request cannot keep this device publishing back to
/// back; the re-read re-arms only after the one spacing.
#[tokio::test(start_paused = true)]
async fn repeated_verified_sibling_requests_re_read_the_authority_once_per_spacing() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let password = hub_crypto::VaultPassword::new("authority-wake-spacing-test");
    let AccountInitializationOutcome::Ready(initialized) = app
        .create_seeded_account_fixture(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            InitialVaultProtector::Password(&password),
        )
        .unwrap()
    else {
        panic!("fresh store must create account");
    };
    let account_id = initialized.identity().account_id();
    let wakes = app.subscribe_authority_refresh_wakes();
    for _ in 0..20 {
        app.wake_authority_refresh(account_id);
    }
    assert_eq!(*wakes.borrow(), 1, "a burst re-reads the authority once");
    tokio::time::advance(
        crate::AUTHORITY_REFRESH_WAKE_SPACING - std::time::Duration::from_millis(1),
    )
    .await;
    app.wake_authority_refresh(account_id);
    assert_eq!(
        *wakes.borrow(),
        1,
        "the spacing still holds one millisecond early"
    );
    tokio::time::advance(std::time::Duration::from_millis(1)).await;
    app.wake_authority_refresh(account_id);
    assert_eq!(
        *wakes.borrow(),
        2,
        "a request after the spacing re-reads again"
    );
    app.wake_authority_refresh(AccountId::from_bytes([9; 32]));
    assert_eq!(
        *wakes.borrow(),
        2,
        "a claim for another account wakes nothing"
    );
}

#[test]
fn unequal_and_one_sided_summaries_require_reciprocal_refresh() {
    let local = [summary(1, 10), summary(2, 20)];
    let remote = [summary(2, 21), summary(3, 30)];
    let plan = plan_refreshes(&local, &remote);
    assert_eq!(
        plan.iter()
            .map(|requirement| requirement.peer_account)
            .collect::<Vec<_>>(),
        vec![
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
            AccountId::from_bytes([3; 32]),
        ]
    );
    assert!(plan[0].remote.is_none());
    assert!(plan[1].local.is_some() && plan[1].remote.is_some());
    assert!(plan[2].local.is_none());
    assert!(plan_refreshes(&local, &local).is_empty());
}

#[test]
fn offline_sibling_ahead_side_plans_no_refresh_for_held_targets() {
    // This device is ahead for peer 1 and behind for peer 2; it alone knows peer 3, and
    // the sibling's peer-4 closure is mid-refresh.
    let mut refreshing = summary(4, 40);
    refreshing.target_manifest_id = None;
    let local = [summary(1, 11), summary(2, 20), summary(3, 30)];
    let remote = [summary(1, 10), summary(2, 21), refreshing];
    let held = std::collections::BTreeMap::from([
        (
            AccountId::from_bytes([1; 32]),
            BTreeSet::from([
                GovernanceOpId::from_bytes([10; 32]),
                GovernanceOpId::from_bytes([11; 32]),
            ]),
        ),
        (
            AccountId::from_bytes([2; 32]),
            BTreeSet::from([GovernanceOpId::from_bytes([20; 32])]),
        ),
    ]);
    let mut asked = Vec::new();

    let plan = retain_remote_ahead(plan_refreshes(&local, &remote), |peer, targets| {
        asked.push(peer);
        Ok(held
            .get(&peer)
            .is_some_and(|held| holds_every_target(held, targets)))
    })
    .unwrap();

    assert_eq!(
        plan.iter()
            .map(|requirement| requirement.peer_account)
            .collect::<Vec<_>>(),
        vec![
            AccountId::from_bytes([2; 32]),
            AccountId::from_bytes([3; 32]),
            AccountId::from_bytes([4; 32]),
        ],
        "the side that is ahead never pulls the older target"
    );
    assert_eq!(
        asked,
        vec![
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32])
        ]
    );
    assert!(!holds_every_target(&BTreeSet::new(), &[]));
}

#[test]
fn peer_hub_card_catalog_selects_only_accepted_or_pending_inbound_contacts() {
    let root = AccountMnemonic::import(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(100)).unwrap();
    let authorization = root
        .authorize_device(
            &device,
            IrohEndpointId::from_bytes([101; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let manifest =
        validate_complete_governance(root.account_id(), std::slice::from_ref(&authorization))
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest.clone()))
            .expect("canonical manifest fixture"),
        governance_operations: GovernanceProofOperations::new(vec![authorization]).unwrap(),
        checkpoint: None,
    };
    let card = device
        .sign_hub_card(HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: root.account_id(),
            rotation_epoch: 1,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            signer_public_key: device.signing_key().public_key(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([101; 32]),
            route: None,
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: Some(
                ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
            ),
        })
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    app.import_hub_card(&card).unwrap();
    let summary = PeerGovernanceSummary {
        peer_account: root.account_id(),
        target_manifest_id: Some(manifest.manifest_id),
        target_governance_op_ids: manifest.id_body.governance_heads.clone(),
        ..summary(105, 106)
    };
    let repeated = summary.clone();

    assert!(
        load_peer_hub_cards(
            &app,
            std::slice::from_ref(&summary),
            &Default::default(),
            &Default::default()
        )
        .unwrap()
        .is_empty()
    );
    let accepted = std::collections::BTreeSet::from([root.account_id()]);
    assert_eq!(
        load_peer_hub_cards(
            &app,
            std::slice::from_ref(&summary),
            &accepted,
            &Default::default()
        )
        .unwrap(),
        vec![card.clone()]
    );
    assert_eq!(
        load_peer_hub_cards(&app, &[summary], &Default::default(), &accepted).unwrap(),
        vec![card]
    );
    let many = vec![repeated; 600];
    assert_eq!(
        load_peer_hub_cards(&app, &many, &accepted, &Default::default())
            .unwrap()
            .len(),
        hub_core::device_catalog::CATALOG_HUB_CARDS_PER_EXCHANGE
    );
}

#[test]
fn peer_summary_derives_exact_target_and_hides_stale_target() {
    let root = AccountMnemonic::import(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
    let endpoint_id = IrohEndpointId::from_bytes([41; 32]);
    let authorization = root
        .authorize_device(
            &device,
            endpoint_id,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let manifest = hub_viewbase::validate_complete_governance(
        root.account_id(),
        std::slice::from_ref(&authorization),
    )
    .unwrap()
    .authority_snapshot()
    .unwrap()
    .manifest()
    .clone();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let frontier = app
        .store()
        .peer_governance()
        .merge_verified_closure(
            AccountId::from_bytes([43; 32]),
            root.account_id(),
            &[authorization],
        )
        .unwrap();

    let summary = peer_governance_summary(&app, &frontier).unwrap();
    assert_eq!(summary.target_manifest_id, Some(manifest.manifest_id));
    assert_eq!(
        summary.target_governance_op_ids,
        manifest.id_body.governance_heads
    );
    // R-SYNC-3: the same closure validates once; later serves read the cached target.
    assert_eq!(peer_governance_summary(&app, &frontier).unwrap(), summary);
    assert_eq!(app.summary_targets.builds(), 1);

    let stale = hub_core::peer_governance::PeerGovernanceFrontier {
        refresh_required: true,
        ..frontier
    };
    let summary = peer_governance_summary(&app, &stale).unwrap();
    assert_eq!(summary.target_manifest_id, None);
    assert!(summary.target_governance_op_ids.is_empty());

    // App-content #7: a closure that moved since the checkpoint named it no longer
    // fails the catalog; it is summarized as one this device must refresh.
    let moved = hub_core::peer_governance::PeerGovernanceFrontier {
        evidence_set_hash: PeerGovernanceEvidenceSetHash::from_bytes([44; 32]),
        ..frontier.clone()
    };
    let summary = peer_governance_summary(&app, &moved).unwrap();
    assert_eq!(summary.target_manifest_id, None);
    assert!(summary.target_governance_op_ids.is_empty());

    // An installed closure's history is not installed again; an uncached one is not marked.
    assert!(
        !app.summary_targets
            .history_installed(frontier.evidence_set_hash)
    );
    app.summary_targets
        .mark_history_installed(frontier.evidence_set_hash);
    assert!(
        app.summary_targets
            .history_installed(frontier.evidence_set_hash)
    );
    app.summary_targets
        .mark_history_installed(moved.evidence_set_hash);
    assert!(
        !app.summary_targets
            .history_installed(moved.evidence_set_hash)
    );
}

#[test]
fn a_catalog_page_keeps_a_newer_document_kind_and_the_fetch_skips_only_that_entry() {
    let account_id = AccountId::from_bytes([11; 32]);
    let scope_id = hub_core::governance::derive_scope_id(
        &hub_core::governance::ScopeIdBody::account(account_id),
    )
    .unwrap();
    let entry = |document_kind, partition| {
        let descriptor = hub_core::document::SyncDocumentDescriptor::account(
            hub_core::governance::DocumentIdBody {
                version: WireVersion::new(),
                scope_id,
                document_kind,
                partition,
                generation: 1,
            },
        );
        CatalogEntry {
            version: WireVersion::new(),
            document_id: descriptor.derive_document_id().unwrap(),
            descriptor,
            heads: SyncHeads::new(vec![[1; 32]]).unwrap(),
        }
    };
    let note = entry(hub_core::wire::DocumentKind::NOTE, 1);
    let newer = entry(hub_core::wire::DocumentKind::from_code(9).unwrap(), 2);
    let mut entries = vec![note.clone(), newer.clone()];
    entries.sort_by_key(|entry| entry.document_id);
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
    let manifest_id = hub_core::ids::ManifestId::from_bytes([12; 32]);
    let request = device
        .sign_catalog_request(CatalogRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            requester_device_id: device.device_id(),
            requester_device_generation: device.generation(),
            requester_manifest_id: manifest_id,
            initiator_endpoint_id: IrohEndpointId::from_bytes([13; 32]),
            responder_endpoint_id: IrohEndpointId::from_bytes([14; 32]),
            request_nonce: CatalogRequestNonce::from_bytes([15; 32]),
            limit: 256,
        })
        .unwrap();
    let summaries = BoundedVec::new(Vec::new()).unwrap();
    let catalog_id = derive_catalog_id(&CatalogIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        entries: BoundedVec::new(entries.clone()).unwrap(),
        manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
        hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
        peer_governance_summaries: summaries.clone(),
    })
    .unwrap();
    let pages = build_catalog_pages(
        &request,
        &entries,
        &[],
        &[],
        &summaries,
        catalog_id,
        manifest_id,
        &device,
    )
    .unwrap();
    // The signed page holding it stays valid and decodes, its catalog id covering it.
    for page in &pages {
        let bytes = encode_canonical_body(page).unwrap();
        assert_eq!(
            &hub_core::codec::decode_canonical_body::<CatalogPage>(&bytes).unwrap(),
            page
        );
    }
    assert!(is_known_document(&note));
    assert!(!is_known_document(&newer));
    let mut fetched = entries;
    fetched.retain(is_known_document);
    assert_eq!(fetched, vec![note]);
}

#[test]
fn head_heavy_catalog_uses_byte_bounded_pages() {
    let account_id = AccountId::from_bytes([11; 32]);
    let scope_id = hub_core::governance::derive_scope_id(
        &hub_core::governance::ScopeIdBody::account(account_id),
    )
    .unwrap();
    let heads = (0_u16..1024)
        .map(|value| {
            let mut head = [0_u8; 32];
            head[..2].copy_from_slice(&value.to_be_bytes());
            head
        })
        .collect::<Vec<_>>();
    let mut entries = (0_u32..20)
        .map(|partition| {
            let descriptor = hub_core::document::SyncDocumentDescriptor::account(
                hub_core::governance::DocumentIdBody {
                    version: WireVersion::new(),
                    scope_id,
                    document_kind: hub_core::wire::DocumentKind::NOTE,
                    partition,
                    generation: 1,
                },
            );
            CatalogEntry {
                version: WireVersion::new(),
                document_id: descriptor.derive_document_id().unwrap(),
                descriptor,
                heads: SyncHeads::new(heads.clone()).unwrap(),
            }
        })
        .collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.document_id);
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
    let manifest_id = hub_core::ids::ManifestId::from_bytes([12; 32]);
    let request = device
        .sign_catalog_request(CatalogRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            requester_device_id: device.device_id(),
            requester_device_generation: device.generation(),
            requester_manifest_id: manifest_id,
            initiator_endpoint_id: IrohEndpointId::from_bytes([13; 32]),
            responder_endpoint_id: IrohEndpointId::from_bytes([14; 32]),
            request_nonce: CatalogRequestNonce::from_bytes([15; 32]),
            limit: 256,
        })
        .unwrap();
    let summaries = BoundedVec::new(Vec::new()).unwrap();
    let catalog_id = derive_catalog_id(&CatalogIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        entries: BoundedVec::new(entries.clone()).unwrap(),
        manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
        hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
        peer_governance_summaries: summaries.clone(),
    })
    .unwrap();
    let pages = build_catalog_pages(
        &request,
        &entries,
        &[],
        &[],
        &summaries,
        catalog_id,
        manifest_id,
        &device,
    )
    .unwrap();
    assert!(pages.len() > 1);
    assert!(pages.iter().all(|page| encode_canonical_body(page).is_ok()));
    assert_eq!(
        pages
            .iter()
            .flat_map(|page| page.unsigned.entries.as_slice().iter().cloned())
            .collect::<Vec<_>>(),
        entries
    );
    assert!(pages.last().unwrap().unsigned.complete);
}

#[test]
fn manifest_pagination_cursor_follows_own_manifests() {
    let local = test_manifest(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        60,
    );
    let earlier = test_manifest(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        70,
    );
    let peer = test_manifest(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
        75,
    );
    let mut manifests = vec![local.clone(), earlier];
    manifests.sort_by_key(|manifest| manifest.manifest_id);
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(80)).unwrap();
    let request = device
        .sign_catalog_request(CatalogRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: local.id_body.account_id,
            requester_device_id: device.device_id(),
            requester_device_generation: device.generation(),
            requester_manifest_id: hub_core::ids::ManifestId::from_bytes([81; 32]),
            initiator_endpoint_id: IrohEndpointId::from_bytes([82; 32]),
            responder_endpoint_id: IrohEndpointId::from_bytes([83; 32]),
            request_nonce: CatalogRequestNonce::from_bytes([84; 32]),
            limit: 1,
        })
        .unwrap();
    let summaries = BoundedVec::new(vec![PeerGovernanceSummary {
        peer_account: peer.id_body.account_id,
        target_manifest_id: Some(peer.manifest_id),
        ..summary(90, 91)
    }])
    .unwrap();
    let references = manifests
        .iter()
        .map(|manifest| CatalogManifestRef {
            account_id: manifest.id_body.account_id,
            manifest_id: manifest.manifest_id,
        })
        .collect::<Vec<_>>();
    let catalog_id = derive_catalog_id(&CatalogIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: local.id_body.account_id,
        entries: BoundedVec::new(Vec::new()).unwrap(),
        manifest_refs: BoundedVec::new(references.clone()).unwrap(),
        hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
        peer_governance_summaries: summaries.clone(),
    })
    .unwrap();
    let pages = build_catalog_pages(
        &request,
        &[],
        &manifests,
        &[],
        &summaries,
        catalog_id,
        hub_core::ids::ManifestId::from_bytes([81; 32]),
        &device,
    )
    .unwrap();
    assert_eq!(pages.len(), 3);
    assert!(pages[0].unsigned.manifests.is_empty());
    assert!(!pages[0].unsigned.complete);
    assert_eq!(pages[1].unsigned.next_manifest_cursor, Some(references[0]));
    assert!(pages[2].unsigned.complete);
    assert!(pages.iter().all(|page| encode_canonical_body(page).is_ok()));

    // R-SYNC-3: a peer's manifest no longer fits any page.
    let mut with_peer = manifests;
    with_peer.push(peer);
    with_peer.sort_by_key(|manifest| (manifest.id_body.account_id, manifest.manifest_id));
    assert!(matches!(
        build_catalog_pages(
            &request,
            &[],
            &with_peer,
            &[],
            &summaries,
            catalog_id,
            hub_core::ids::ManifestId::from_bytes([81; 32]),
            &device,
        ),
        Err(DeviceCatalogError::InvalidPagination)
    ));
}

#[test]
fn pending_card_precedes_a_full_accepted_catalog_prefix() {
    let summaries: Vec<_> = (1_u16..=513)
        .map(|n| {
            let mut bytes = [0; 32];
            bytes[..2].copy_from_slice(&n.to_be_bytes());
            PeerGovernanceSummary {
                peer_account: AccountId::from_bytes(bytes),
                ..summary(7, 8)
            }
        })
        .collect();
    let pending = BTreeSet::from([summaries[512].peer_account]);
    let selected: Vec<_> = pending_first(&summaries, &pending)
        .take(hub_core::device_catalog::CATALOG_HUB_CARDS_PER_EXCHANGE)
        .map(|s| s.peer_account)
        .collect();
    assert_eq!(selected.len(), 512);
    assert_eq!(selected[0], summaries[512].peer_account);
    assert_eq!(
        selected[1..],
        summaries[..511]
            .iter()
            .map(|s| s.peer_account)
            .collect::<Vec<_>>()
    );
}

#[test]
fn retain_live_drops_retired_relationship_documents_only() {
    use hub_core::document::RelationshipDocumentIdBody;
    use hub_core::governance::{DocumentIdBody, ScopeIdBody, derive_scope_id};
    use hub_core::wire::DocumentKind;

    let account = AccountId::from_bytes([1; 32]);
    let live_peer = AccountId::from_bytes([2; 32]);
    let retired_peer = AccountId::from_bytes([3; 32]);
    let account_descriptor = SyncDocumentDescriptor::account(DocumentIdBody {
        version: WireVersion::new(),
        scope_id: derive_scope_id(&ScopeIdBody::account(account)).unwrap(),
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    });
    let relationship = |peer_account| {
        SyncDocumentDescriptor::relationship(RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: account,
            peer_account,
            generation: 1,
        })
    };
    let entry = |marker: u8, descriptor| hub_store::DocumentCatalogEntry {
        document_id: hub_core::ids::DocumentId::from_bytes([marker; 32]),
        descriptor,
        revision: 0,
        heads: Vec::new(),
    };
    let entries = vec![
        entry(1, account_descriptor),
        entry(2, relationship(live_peer)),
        entry(3, relationship(retired_peer)),
    ];
    let kept = retain_live(entries, &BTreeSet::from([retired_peer]));
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().any(|entry| entry.descriptor.account.is_some()));
    assert!(kept.iter().any(|entry| {
        entry
            .descriptor
            .relationship
            .as_ref()
            .is_some_and(|relationship| relationship.peer_account == live_peer)
    }));
    assert!(!kept.iter().any(|entry| {
        entry
            .descriptor
            .relationship
            .as_ref()
            .is_some_and(|relationship| relationship.peer_account == retired_peer)
    }));
}

#[test]
fn catalog_pages_omit_a_retired_peers_entry_and_summary() {
    use crate::friend_private_decision::lifecycle_tests::AcceptedFixture;

    let fixture = AcceptedFixture::new();
    let app = Arc::clone(&fixture.app);
    let account = fixture.local.account_id();
    let peer = fixture.peer.account_id();
    app.install_local_hub_card(&fixture.local.card(), 2_502)
        .unwrap();
    let ended = app
        .friend_private_decisions()
        .remove_friend(&fixture.local.device(0), peer, 3_000)
        .unwrap();
    assert!(!ended.is_empty());
    for removal in &ended {
        app.store()
            .outbox()
            .cancel(removal.delivery.envelope.delivery_id, 3_010)
            .unwrap();
    }
    app.friend_private_decisions()
        .retire_ended(&fixture.local.device(0), peer, 3_020)
        .unwrap()
        .unwrap();
    assert!(
        app.store()
            .relationships()
            .peer_is_retired(account, peer)
            .unwrap()
    );
    app.rebuild_account_view(account).unwrap();
    let manifest = app
        .store()
        .account_views()
        .materialize_current_checkpoint(account)
        .unwrap()
        .unwrap()
        .snapshot
        .id_body
        .manifest
        .clone();
    let device = fixture.local.device(0);
    let endpoint = active_device(&manifest, device.device_id(), device.generation())
        .unwrap()
        .iroh_endpoint_id;
    let ingress = DeviceCatalogIngress::new_with_manifest(
        Arc::clone(&app),
        Arc::clone(&device),
        manifest.clone(),
    )
    .unwrap();
    let unsigned = CatalogRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: account,
        requester_device_id: device.device_id(),
        requester_device_generation: device.generation(),
        requester_manifest_id: manifest.manifest_id,
        initiator_endpoint_id: endpoint,
        responder_endpoint_id: endpoint,
        request_nonce: CatalogRequestNonce::from_bytes([61; 32]),
        limit: 256,
    };
    let request = device.sign_catalog_request(unsigned).unwrap();
    let carrier = ManifestAuthorityCarrier {
        version: WireVersion::new(),
        binding: device
            .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                subject: ManifestAuthoritySubject::Catalog(request.request_id),
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                commitment: ManifestAuthorityCommitment {
                    version: WireVersion::new(),
                    account_id: account,
                    target_manifest_id: manifest.manifest_id,
                    target_manifest_generation: manifest.id_body.generation,
                    target_governance_heads: manifest.id_body.governance_heads.clone(),
                    evidence_set_hash: ManifestAuthorityEvidenceSetHash::from_bytes([62; 32]),
                    operation_count: 1,
                    aggregate_closure_byte_count: 1,
                },
            })
            .unwrap(),
        inline_manifest_proof: Some(
            ManifestProofBytes::new(encode_canonical_body(&fixture.local.proof).unwrap()).unwrap(),
        ),
    };
    let pages = ingress
        .pages(
            AuthenticatedTransportPeer::from_endpoint_id(endpoint),
            &request,
            &carrier,
            &[],
        )
        .unwrap();
    assert!(!pages.is_empty());
    for page in &pages {
        assert!(!page.unsigned.entries.as_slice().iter().any(|entry| {
            entry
                .descriptor
                .relationship
                .as_ref()
                .is_some_and(|relationship| relationship.peer_account == peer)
        }));
        assert!(
            !page
                .unsigned
                .peer_governance_summaries
                .as_slice()
                .iter()
                .any(|summary| summary.peer_account == peer)
        );
    }
}

fn serve_catalog(
    fixture: &crate::friend_private_decision::lifecycle_tests::AcceptedFixture,
    ingress: &DeviceCatalogIngress,
    manifest: &hub_core::manifest::DeviceManifest,
    nonce: u8,
    known_catalog_id: Option<CatalogId>,
) -> Vec<CatalogPage> {
    let account = fixture.local.account_id();
    let device = fixture.local.device(0);
    let endpoint = active_device(manifest, device.device_id(), device.generation())
        .unwrap()
        .iroh_endpoint_id;
    let unsigned = CatalogRequestUnsigned {
        ext: hub_core::device_catalog::CatalogRequestExtensions {
            known_catalog_id,
            ..Default::default()
        },
        version: WireVersion::new(),
        account_id: account,
        requester_device_id: device.device_id(),
        requester_device_generation: device.generation(),
        requester_manifest_id: manifest.manifest_id,
        initiator_endpoint_id: endpoint,
        responder_endpoint_id: endpoint,
        request_nonce: CatalogRequestNonce::from_bytes([nonce; 32]),
        limit: 256,
    };
    let request = device.sign_catalog_request(unsigned).unwrap();
    let carrier = ManifestAuthorityCarrier {
        version: WireVersion::new(),
        binding: device
            .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                subject: ManifestAuthoritySubject::Catalog(request.request_id),
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                commitment: ManifestAuthorityCommitment {
                    version: WireVersion::new(),
                    account_id: account,
                    target_manifest_id: manifest.manifest_id,
                    target_manifest_generation: manifest.id_body.generation,
                    target_governance_heads: manifest.id_body.governance_heads.clone(),
                    evidence_set_hash: ManifestAuthorityEvidenceSetHash::from_bytes([nonce; 32]),
                    operation_count: 1,
                    aggregate_closure_byte_count: 1,
                },
            })
            .unwrap(),
        inline_manifest_proof: Some(
            ManifestProofBytes::new(encode_canonical_body(&fixture.local.proof).unwrap()).unwrap(),
        ),
    };
    ingress
        .pages(
            AuthenticatedTransportPeer::from_endpoint_id(endpoint),
            &request,
            &carrier,
            &[],
        )
        .unwrap()
}

#[test]
fn a_known_catalog_id_is_answered_with_one_data_empty_page() {
    use crate::friend_private_decision::lifecycle_tests::AcceptedFixture;

    let fixture = AcceptedFixture::new();
    let app = Arc::clone(&fixture.app);
    let account = fixture.local.account_id();
    app.rebuild_account_view(account).unwrap();
    let manifest = app
        .store()
        .account_views()
        .materialize_current_checkpoint(account)
        .unwrap()
        .unwrap()
        .snapshot
        .id_body
        .manifest
        .clone();
    let device = fixture.local.device(0);
    let ingress = DeviceCatalogIngress::new_with_manifest(
        Arc::clone(&app),
        Arc::clone(&device),
        manifest.clone(),
    )
    .unwrap();
    let known = local_catalog_id(&app, account).unwrap();
    let pages = serve_catalog(&fixture, &ingress, &manifest, 71, Some(known));
    assert_eq!(pages.len(), 1);
    let page = &pages[0];
    assert!(page.unsigned.complete);
    assert_eq!(page.unsigned.catalog_id, known);
    assert!(page.unsigned.entries.is_empty());
    assert!(page.unsigned.manifests.is_empty());
    assert!(page.unsigned.hub_cards.is_empty());
    assert!(page.unsigned.peer_governance_summaries.is_empty());

    let full = serve_catalog(
        &fixture,
        &ingress,
        &manifest,
        72,
        Some(CatalogId::from_bytes([0xAB; 32])),
    );
    assert!(!full.is_empty());
    assert!(full.iter().any(|page| {
        !page.unsigned.entries.is_empty() || !page.unsigned.peer_governance_summaries.is_empty()
    }));
}

#[test]
fn local_catalog_id_is_stable_and_matches_served_pages() {
    use crate::friend_private_decision::lifecycle_tests::AcceptedFixture;

    let fixture = AcceptedFixture::new();
    let app = Arc::clone(&fixture.app);
    let account = fixture.local.account_id();
    app.rebuild_account_view(account).unwrap();
    let manifest = app
        .store()
        .account_views()
        .materialize_current_checkpoint(account)
        .unwrap()
        .unwrap()
        .snapshot
        .id_body
        .manifest
        .clone();
    let device = fixture.local.device(0);
    let ingress = DeviceCatalogIngress::new_with_manifest(
        Arc::clone(&app),
        Arc::clone(&device),
        manifest.clone(),
    )
    .unwrap();
    let first = local_catalog_id(&app, account).unwrap();
    let second = local_catalog_id(&app, account).unwrap();
    assert_eq!(
        first, second,
        "the catalog id is stable without a store change"
    );
    let pages = serve_catalog(&fixture, &ingress, &manifest, 73, None);
    assert!(pages.iter().all(|page| page.unsigned.catalog_id == first));
}
