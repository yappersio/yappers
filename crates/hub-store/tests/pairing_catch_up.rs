#![cfg(windows)]

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::encode_canonical_body,
    device_catalog::{
        CatalogEntry, CatalogIdBody, CatalogPageUnsigned, CatalogRequestUnsigned, derive_catalog_id,
    },
    device_sync::SyncHeads,
    document::{
        RelationshipDocumentIdBody, SyncDocumentDescriptor, derive_relationship_document_id,
    },
    governance::{
        DocumentIdBody, GovernanceEnvelope, GovernanceRefs, ScopeIdBody, derive_scope_id,
    },
    ids::{AccountId, IrohEndpointId, PairingSessionId},
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest::DeviceRouteUnsigned,
    pairing::{
        PairingApproverChallenge, PairingAuthorizationProposal, PairingDirectAddresses,
        PairingPreAuthorizationTranscript, PairingRelayUrls, PairingSessionOffer,
        PairingSessionSecret,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapDocumentHint,
        PairingBootstrapDocuments,
    },
    wire::{CatalogRequestNonce, DocumentKind, PairingMode, PairingNonce, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    OpenedPairingBootstrap, PairingExporterSecret, RootSigningKey, VaultRecord,
    create_pairing_authorization_proposal, open_pairing_bootstrap, seal_pairing_bootstrap,
};
use hub_store::{
    PairedIdentity, PairingBootstrapStage, PairingCatchUpEvidence, PairingCatchUpStoreError,
    RelationshipStoreError, Store,
};
use hub_viewbase::validate_complete_governance;
use redb::TableDefinition;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const FIRST_ENDPOINT: IrohEndpointId = IrohEndpointId::from_bytes([31; 32]);

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

struct Fixture {
    root: RootSigningKey,
    first: DeviceKeyBundle,
    second: DeviceKeyBundle,
    governance: Vec<GovernanceEnvelope>,
    bundle: PairingBootstrapBundle,
    transcript: PairingPreAuthorizationTranscript,
    proposal: PairingAuthorizationProposal,
    endpoint_secret: IrohEndpointSecret,
    first_endpoint: IrohEndpointId,
    second_endpoint: IrohEndpointId,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let first = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let second = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let endpoint_secret = IrohEndpointSecret::from_bytes([30; 32]);
        let first_endpoint = FIRST_ENDPOINT;
        let second_endpoint = endpoint_secret.endpoint_id();

        let first_authorization = root
            .authorize_device(
                &first,
                first_endpoint,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let first_governance = vec![first_authorization.clone()];
        let first_manifest = validate_complete_governance(root.account_id(), &first_governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let proof = hub_core::manifest::ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(first_manifest.clone()))
                .expect("canonical manifest fixture"),
            governance_operations: hub_core::manifest::GovernanceProofOperations::new(
                first_governance,
            )
            .unwrap(),
            checkpoint: None,
        };
        let session_id = PairingSessionId::from_bytes([33; 16]);
        let transcript = PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            offer: PairingSessionOffer {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id,
                expires_at_ms: 300_000,
                initiator_endpoint_id: second_endpoint,
                initiator_device_id: second.device_id(),
                proposed_device_generation: second.generation(),
                signing_public_key: second.signing_key().public_key(),
                encryption_public_key: second.encryption_key().public_key(),
                direct_addresses: PairingDirectAddresses::new(vec![
                    BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".into())
                        .unwrap(),
                ])
                .unwrap(),
                relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
                initiator_nonce: PairingNonce::from_bytes([33; 32]),
            },
            challenge: PairingApproverChallenge {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id,
                requested_account_id: root.account_id(),
                approver_endpoint_id: first_endpoint,
                approver_device_id: first.device_id(),
                approver_device_generation: first.generation(),
                approver_manifest_id: first_manifest.manifest_id,
                approver_encryption_public_key: first.encryption_key().public_key(),
                approver_route: Some(binding(&root, &first, first_endpoint, 1)),
                approver_nonce: PairingNonce::from_bytes([34; 32]),
                manifest_authority:
                    hub_core::manifest_authority::ManifestAuthorityCarrier::inline_for_pairing(
                        hub_core::manifest::ManifestProofBytes::new(
                            encode_canonical_body(&proof).unwrap(),
                        )
                        .unwrap(),
                        session_id,
                        first.device_id(),
                        first.generation(),
                        hub_core::wire::Ed25519Signature::from_bytes([35; 64]),
                    )
                    .unwrap(),

                ext: Default::default(),
            },
        };
        let proposal = create_pairing_authorization_proposal(&second, &transcript, None).unwrap();
        let second_authorization = root
            .authorize_pending_device(
                &second,
                proposal.stable_device_proof.unsigned.iroh_endpoint_id,
                GovernanceRefs::new(vec![first_authorization.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let activation = second
            .signing_key()
            .activate_device(
                hub_core::governance::DeviceActivatedPayload {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    device_id: second.device_id(),
                    device_generation: second.generation(),
                    authorization_op_id: second_authorization.unsigned.governance_op_id,
                    bootstrap_hash: hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes(
                        [85; 32],
                    ),
                },
                GovernanceRefs::new(vec![second_authorization.unsigned.governance_op_id]).unwrap(),
                2,
            )
            .unwrap();
        let governance = vec![
            first_authorization,
            second_authorization.clone(),
            activation,
        ];
        let manifest = validate_complete_governance(root.account_id(), &governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let bundle = PairingBootstrapBundle {
            ext: Default::default(),
            version: WireVersion::new(),
            session_id,
            transcript_digest: proposal.transcript_digest,
            authorization_operation_id: second_authorization.unsigned.governance_op_id,
            authorization_operation: second_authorization,
            source_device_id: first.device_id(),
            source_device_generation: first.generation(),
            source_endpoint_id: first_endpoint,
            source_route: transcript.challenge.approver_route.clone(),
            account_route: None,
            catch_up: PairingBootstrapCatchUpPlan {
                governance_heads: manifest.id_body.governance_heads.clone(),
                governance_page_records: 512,
                document_catalog_page_records: 256,
                require_complete_governance: true,
                require_complete_document_catalog: true,
            },
            manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest))
                .expect("canonical manifest fixture"),
            document_hints: PairingBootstrapDocuments::new(Vec::new()).unwrap(),
        };
        Self {
            root,
            first,
            second,
            governance,
            bundle,
            transcript,
            proposal,
            endpoint_secret,
            first_endpoint,
            second_endpoint,
        }
    }

    fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    fn evidence(&self) -> PairingCatchUpEvidence {
        self.evidence_with_entries(Vec::new())
    }

    fn evidence_with_entries(
        &self,
        mut extra_entries: Vec<CatalogEntry>,
    ) -> PairingCatchUpEvidence {
        let scope_id = derive_scope_id(&ScopeIdBody::account(self.account_id())).unwrap();
        let descriptor = SyncDocumentDescriptor::account(DocumentIdBody {
            version: WireVersion::new(),
            scope_id,
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        });
        extra_entries.push(CatalogEntry {
            version: WireVersion::new(),
            document_id: descriptor.derive_document_id().unwrap(),
            descriptor,
            heads: SyncHeads::new(vec![[40; 32]]).unwrap(),
        });
        extra_entries.sort_by_key(|entry| entry.document_id);
        let request = self
            .second
            .sign_catalog_request(CatalogRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.account_id(),
                requester_device_id: self.second.device_id(),
                requester_device_generation: self.second.generation(),
                requester_manifest_id: self.bundle.manifest.decode().unwrap().manifest_id,
                initiator_endpoint_id: self.second_endpoint,
                responder_endpoint_id: self.first_endpoint,
                request_nonce: CatalogRequestNonce::from_bytes([41; 32]),
                limit: 256,
            })
            .unwrap();
        let catalog = CatalogIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.account_id(),
            entries: BoundedVec::new(extra_entries.clone()).unwrap(),
            manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
            hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
            peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
        };
        let catalog_id = derive_catalog_id(&catalog).unwrap();
        let page_count = extra_entries.len().div_ceil(256);
        let pages = extra_entries
            .chunks(256)
            .enumerate()
            .map(|(page_index, entries)| {
                let complete = page_index + 1 == page_count;
                self.first
                    .sign_catalog_page(CatalogPageUnsigned {
                        ext: Default::default(),
                        version: WireVersion::new(),
                        request_id: request.request_id,
                        request_nonce: request.unsigned.request_nonce,
                        account_id: self.account_id(),
                        responder_device_id: self.first.device_id(),
                        responder_device_generation: self.first.generation(),
                        responder_manifest_id: self.bundle.manifest.decode().unwrap().manifest_id,
                        initiator_endpoint_id: self.second_endpoint,
                        responder_endpoint_id: self.first_endpoint,
                        catalog_id,
                        page_index: u32::try_from(page_index).unwrap(),
                        entries: BoundedVec::new(entries.to_vec()).unwrap(),
                        manifests: BoundedVec::new(Vec::new()).unwrap(),
                        hub_cards: BoundedVec::new(Vec::new()).unwrap(),
                        peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                        next_cursor: (!complete).then(|| entries.last().unwrap().document_id),
                        next_manifest_cursor: None,
                        next_hub_card_cursor: None,
                        complete,
                    })
                    .unwrap()
            })
            .collect();
        PairingCatchUpEvidence {
            version: WireVersion::new(),
            request,
            pages,
        }
    }

    fn opened(&self) -> OpenedPairingBootstrap {
        let session = PairingSessionSecret::from_bytes([36; 32]);
        let exporter = PairingExporterSecret::try_from_bytes([37; 32]).unwrap();
        let envelope = seal_pairing_bootstrap(
            &session,
            &exporter,
            &self.transcript,
            &self.bundle,
            &mut PatternEntropy(38),
        )
        .unwrap();
        open_pairing_bootstrap(
            self.second.encryption_key(),
            &session,
            &exporter,
            &self.transcript,
            &envelope,
        )
        .unwrap()
    }

    fn install(&self, store: &Store) {
        let vault = VaultRecord::seal_device_windows(
            self.account_id(),
            &self.second,
            &self.endpoint_secret,
            &mut PatternEntropy(39),
        )
        .unwrap();
        let paired =
            PairedIdentity::new(vault, self.transcript.clone(), self.proposal.clone()).unwrap();
        store
            .begin_pairing_attempt(paired.transcript().offer.session_id)
            .unwrap();
        store.bind_pairing_attempt(&paired).unwrap();
        store.stage_paired_identity(&paired).unwrap();
        store
            .pairing_bootstraps()
            .install_opened_for_pending_identity(&self.opened(), &self.governance)
            .unwrap();
    }
}

#[test]
fn signed_complete_catalog_survives_restart_and_replay() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    let evidence = fixture.evidence();
    store
        .pairing_catch_up()
        .record(fixture.transcript.offer.session_id, &evidence)
        .unwrap();
    store
        .pairing_catch_up()
        .record(fixture.transcript.offer.session_id, &evidence)
        .unwrap();
    assert_eq!(
        store.pairing_catch_up().get(fixture.account_id()).unwrap(),
        Some(evidence.clone())
    );
    store
        .pairing_bootstraps()
        .mark_history_unavailable(fixture.transcript.offer.session_id, fixture.account_id())
        .unwrap();
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .pairing_catch_up()
            .get(fixture.account_id())
            .unwrap(),
        Some(evidence)
    );
    assert_eq!(
        reopened
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .unwrap()
            .stage,
        PairingBootstrapStage::HistoryUnavailable
    );
    reopened
        .pairing_bootstraps()
        .mark_catching_up(fixture.transcript.offer.session_id, fixture.account_id())
        .unwrap();
    assert_eq!(
        reopened
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .unwrap()
            .stage,
        PairingBootstrapStage::CatchingUp
    );
}

#[test]
fn signed_summary_prefix_catalog_survives_restart_and_rejects_interleaving() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    let mut evidence = fixture.evidence();
    let template = evidence.pages[0].unsigned.clone();
    let summaries: Vec<_> = [0x90, 0x91]
        .into_iter()
        .map(|marker| hub_core::device_catalog::PeerGovernanceSummary {
            version: WireVersion::new(),
            peer_account: AccountId::from_bytes([marker; 32]),
            target_manifest_id: None,
            target_governance_op_ids: hub_core::governance::GovernanceRefs::new(vec![]).unwrap(),
            evidence_set_hash: hub_core::ids::PeerGovernanceEvidenceSetHash::from_bytes(
                [marker; 32],
            ),
            record_count: 0,
            canonical_bytes: 0,
        })
        .collect();
    let catalog_id = derive_catalog_id(&CatalogIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: fixture.account_id(),
        entries: BoundedVec::new(template.entries.as_slice().to_vec()).unwrap(),
        manifest_refs: BoundedVec::new(vec![]).unwrap(),
        hub_card_refs: BoundedVec::new(vec![]).unwrap(),
        peer_governance_summaries: BoundedVec::new(summaries.clone()).unwrap(),
    })
    .unwrap();
    let mut pages = Vec::new();
    for (index, summary) in summaries.into_iter().enumerate() {
        let mut unsigned = template.clone();
        unsigned.catalog_id = catalog_id;
        unsigned.page_index = index as u32;
        unsigned.entries = BoundedVec::new(vec![]).unwrap();
        unsigned.peer_governance_summaries = BoundedVec::new(vec![summary]).unwrap();
        unsigned.complete = false;
        unsigned.next_cursor = None;
        pages.push(fixture.first.sign_catalog_page(unsigned).unwrap());
    }
    let mut last = template;
    last.catalog_id = catalog_id;
    last.page_index = 2;
    pages.push(fixture.first.sign_catalog_page(last).unwrap());
    evidence.pages = pages;
    store
        .pairing_catch_up()
        .record(fixture.transcript.offer.session_id, &evidence)
        .unwrap();
    assert_eq!(
        store.pairing_catch_up().get(fixture.account_id()).unwrap(),
        Some(evidence.clone())
    );
    let mut duplicate = evidence.clone();
    let mut unsigned = duplicate.pages[1].unsigned.clone();
    unsigned.peer_governance_summaries = duplicate.pages[0]
        .unsigned
        .peer_governance_summaries
        .clone();
    duplicate.pages[1] = fixture.first.sign_catalog_page(unsigned).unwrap();
    assert!(
        store
            .pairing_catch_up()
            .record(fixture.transcript.offer.session_id, &duplicate)
            .is_err()
    );
    let mut interleaved = evidence.clone();
    interleaved.pages.swap(0, 2);
    for (index, page) in interleaved.pages.iter_mut().enumerate() {
        let mut unsigned = page.unsigned.clone();
        unsigned.page_index = index as u32;
        unsigned.complete = index == 2;
        unsigned.next_cursor = if index == 0 {
            unsigned
                .entries
                .as_slice()
                .last()
                .map(|entry| entry.document_id)
        } else {
            None
        };
        *page = fixture.first.sign_catalog_page(unsigned).unwrap();
    }
    assert!(
        store
            .pairing_catch_up()
            .record(fixture.transcript.offer.session_id, &interleaved)
            .is_err()
    );
    assert_eq!(
        store.pairing_catch_up().get(fixture.account_id()).unwrap(),
        Some(evidence.clone())
    );
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .pairing_catch_up()
            .get(fixture.account_id())
            .unwrap(),
        Some(evidence)
    );
}

#[test]
fn relationship_catalog_reservation_is_atomic_idempotent_and_survives_restart() {
    let fixture = Fixture::new();
    let descriptor = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: fixture.account_id(),
        peer_account: AccountId::from_bytes([60; 32]),
        generation: 1,
    };
    let document_id = derive_relationship_document_id(&descriptor).unwrap();
    let relationship_entry = CatalogEntry {
        version: WireVersion::new(),
        document_id,
        descriptor: SyncDocumentDescriptor::relationship(descriptor.clone()),
        heads: SyncHeads::new(vec![[61; 32]]).unwrap(),
    };
    let evidence = fixture.evidence_with_entries(vec![relationship_entry]);
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);

    store
        .pairing_catch_up()
        .record(fixture.transcript.offer.session_id, &evidence)
        .unwrap();
    store
        .pairing_catch_up()
        .record(fixture.transcript.offer.session_id, &evidence)
        .unwrap();
    let candidate = store
        .account_views()
        .load_checkpoint_candidate(fixture.account_id())
        .unwrap();
    assert_eq!(candidate.reservations().len(), 1);
    assert_eq!(candidate.reservations()[0].document_id, document_id);
    assert_eq!(candidate.reservations()[0].descriptor, descriptor);
    assert!(!candidate.reservations()[0].materialized);
    assert_eq!(
        store
            .relationships()
            .usage(fixture.account_id())
            .unwrap()
            .peer_reservation_count,
        1
    );
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    let candidate = reopened
        .account_views()
        .load_checkpoint_candidate(fixture.account_id())
        .unwrap();
    assert_eq!(candidate.reservations().len(), 1);
    assert_eq!(candidate.reservations()[0].document_id, document_id);
    assert_eq!(
        reopened
            .pairing_catch_up()
            .get(fixture.account_id())
            .unwrap(),
        Some(evidence)
    );
}

#[test]
fn replacement_catalog_cannot_remove_reserved_relationship() {
    let fixture = Fixture::new();
    let descriptor = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: fixture.account_id(),
        peer_account: AccountId::from_bytes([62; 32]),
        generation: 1,
    };
    let evidence = fixture.evidence_with_entries(vec![CatalogEntry {
        version: WireVersion::new(),
        document_id: derive_relationship_document_id(&descriptor).unwrap(),
        descriptor: SyncDocumentDescriptor::relationship(descriptor),
        heads: SyncHeads::new(vec![[63; 32]]).unwrap(),
    }]);
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    store
        .pairing_catch_up()
        .record(fixture.transcript.offer.session_id, &evidence)
        .unwrap();

    assert!(matches!(
        store
            .pairing_catch_up()
            .record(fixture.transcript.offer.session_id, &fixture.evidence()),
        Err(PairingCatchUpStoreError::Relationship(
            RelationshipStoreError::PairingCatalogMismatch
        ))
    ));
    assert_eq!(
        store.pairing_catch_up().get(fixture.account_id()).unwrap(),
        Some(evidence)
    );
    assert_eq!(
        store
            .relationships()
            .usage(fixture.account_id())
            .unwrap()
            .peer_reservation_count,
        1
    );
}

#[test]
fn relationship_catalog_quota_failure_rolls_back_every_row() {
    let fixture = Fixture::new();
    // One relationship row past the account's live rows bound: the friend slots plus the
    // strangers' request window (8bc813ff2). A synced catalog may carry pending pairs beside the
    // friends, so the store refuses only past both.
    let over_cap = u16::try_from(hub_core::limits::MAX_RELATIONSHIP_ROWS + 1).unwrap();
    let relationships = (0_u16..over_cap)
        .map(|index| {
            let mut peer = [70; 32];
            peer[..2].copy_from_slice(&index.to_le_bytes());
            let descriptor = RelationshipDocumentIdBody {
                version: WireVersion::new(),
                owner_account: fixture.account_id(),
                peer_account: AccountId::from_bytes(peer),
                generation: 1,
            };
            CatalogEntry {
                version: WireVersion::new(),
                document_id: derive_relationship_document_id(&descriptor).unwrap(),
                descriptor: SyncDocumentDescriptor::relationship(descriptor),
                heads: SyncHeads::new(vec![[71; 32]]).unwrap(),
            }
        })
        .collect();
    let evidence = fixture.evidence_with_entries(relationships);
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);

    assert!(matches!(
        store
            .pairing_catch_up()
            .record(fixture.transcript.offer.session_id, &evidence),
        Err(PairingCatchUpStoreError::Relationship(
            RelationshipStoreError::PeerQuotaExceeded
        ))
    ));
    assert!(
        store
            .pairing_catch_up()
            .get(fixture.account_id())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .relationships()
            .usage(fixture.account_id())
            .unwrap()
            .peer_reservation_count,
        0
    );
    assert!(
        store
            .account_views()
            .load_checkpoint_candidate(fixture.account_id())
            .unwrap()
            .reservations()
            .is_empty()
    );
    drop(store);
    Store::open(Some(directory.path())).unwrap();
}

#[test]
fn catalog_head_tamper_leaves_no_partial_row() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    let mut evidence = fixture.evidence();
    let mut entries = evidence.pages[0].unsigned.entries.clone().into_inner();
    entries[0].heads = SyncHeads::new(vec![[99; 32]]).unwrap();
    evidence.pages[0].unsigned.entries = BoundedVec::new(entries).unwrap();
    assert!(matches!(
        store
            .pairing_catch_up()
            .record(fixture.transcript.offer.session_id, &evidence),
        Err(PairingCatchUpStoreError::Crypto(_))
    ));
    assert!(
        store
            .pairing_catch_up()
            .get(fixture.account_id())
            .unwrap()
            .is_none()
    );
}

#[test]
fn catalog_cannot_omit_bootstrap_document_hint() {
    let mut fixture = Fixture::new();
    let scope_id = derive_scope_id(&ScopeIdBody::account(fixture.account_id())).unwrap();
    let descriptor = SyncDocumentDescriptor::account(DocumentIdBody {
        version: WireVersion::new(),
        scope_id,
        document_kind: DocumentKind::NOTE,
        partition: 7,
        generation: 1,
    });
    fixture.bundle.document_hints =
        PairingBootstrapDocuments::new(vec![PairingBootstrapDocumentHint {
            document_id: descriptor.derive_document_id().unwrap(),
            document: descriptor,
            heads: SyncHeads::new(vec![[70; 32]]).unwrap(),
        }])
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    let evidence = fixture.evidence();
    assert!(matches!(
        store
            .pairing_catch_up()
            .record(fixture.transcript.offer.session_id, &evidence),
        Err(PairingCatchUpStoreError::IncompleteDocumentCatalog)
    ));
    assert!(
        store
            .pairing_catch_up()
            .get(fixture.account_id())
            .unwrap()
            .is_none()
    );
}

#[test]
fn invalid_catalog_evidence_leaves_no_partial_row() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    let mut evidence = fixture.evidence();
    evidence.pages.clear();
    assert!(matches!(
        store
            .pairing_catch_up()
            .record(fixture.transcript.offer.session_id, &evidence),
        Err(PairingCatchUpStoreError::InvalidEvidence)
    ));
    assert!(
        store
            .pairing_catch_up()
            .get(fixture.account_id())
            .unwrap()
            .is_none()
    );
}

#[test]
fn historical_manifest_cannot_record_catalog_after_revoke() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    let evidence = fixture.evidence();
    let revoke = fixture
        .root
        .revoke_device(
            fixture.second.device_id(),
            fixture.second.generation(),
            0,
            None,
            GovernanceRefs::new(
                fixture
                    .bundle
                    .manifest
                    .decode()
                    .unwrap()
                    .id_body
                    .governance_heads
                    .as_slice()
                    .to_vec(),
            )
            .unwrap(),
            fixture
                .governance
                .iter()
                .map(|operation| operation.unsigned.id_body.logical_height)
                .max()
                .unwrap()
                .checked_add(1)
                .unwrap(),
        )
        .unwrap();
    store
        .governance()
        .append(
            &revoke,
            fixture
                .bundle
                .manifest
                .decode()
                .unwrap()
                .id_body
                .governance_heads
                .as_slice(),
        )
        .unwrap();
    assert!(matches!(
        store
            .pairing_catch_up()
            .record(fixture.transcript.offer.session_id, &evidence),
        Err(PairingCatchUpStoreError::AuthorityMismatch)
    ));
    assert!(
        store
            .pairing_catch_up()
            .get(fixture.account_id())
            .unwrap()
            .is_none()
    );
}

#[test]
fn corrupt_catalog_evidence_fails_startup_audit() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    let evidence = fixture.evidence();
    store
        .pairing_catch_up()
        .record(fixture.transcript.offer.session_id, &evidence)
        .unwrap();
    let path = store.database_path();
    drop(store);

    let database = hub_store::open_database_file(path, false).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("pairing_catch_up"))
        .unwrap()
        .insert(fixture.account_id().as_bytes().as_slice(), &[1, 2, 3][..])
        .unwrap();
    write.commit().unwrap();
    drop(database);

    assert!(
        Store::open(Some(directory.path()))
            .unwrap()
            .run_deferred_audits()
            .iter()
            .any(|finding| finding.state == hub_store::StoreTableState::Degraded)
    );
}

fn binding(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    _endpoint: IrohEndpointId,
    route_generation: u64,
) -> hub_core::manifest::DeviceRouteEnvelope {
    device
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            route_generation,
            issued_at_ms: 1,
            expires_at_ms: 600_001,
            hint_mode: hub_core::manifest::DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: hub_core::manifest::DeviceRouteDirectAddresses::new(Vec::new())
                .unwrap(),
            relay_urls: hub_core::manifest::RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}
