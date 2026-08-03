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
        DocumentIdBody, GovernanceRefs, RootGovernanceEnvelope, ScopeIdBody, derive_scope_id,
    },
    ids::{AccountId, IrohEndpointId, MailboxInboxId, PairingSessionId},
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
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
    RelationshipStoreError, Store, StoreError, TransportBindingInstallOutcome,
    TransportBindingSelector, TransportBindingStoreError,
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
    governance: Vec<RootGovernanceEnvelope>,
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
        let mailbox = MailboxInboxId::from_bytes([30; 32]);
        let first_authorization = root
            .authorize_device(
                &first,
                binding(&root, &first, first_endpoint, 1),
                mailbox,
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
            version: WireVersion::new(),
            manifest: first_manifest.clone(),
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
                approver_transport_binding: first_manifest.id_body.active_devices.as_slice()[0]
                    .transport_binding
                    .clone(),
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
            },
        };
        let proposal = create_pairing_authorization_proposal(&second, &transcript, 1).unwrap();
        let second_authorization = root
            .authorize_device(
                &second,
                proposal.initial_transport_binding.clone(),
                mailbox,
                GovernanceRefs::new(vec![first_authorization.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let governance = vec![first_authorization, second_authorization.clone()];
        let manifest = validate_complete_governance(root.account_id(), &governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let bundle = PairingBootstrapBundle {
            version: WireVersion::new(),
            session_id,
            transcript_digest: proposal.transcript_digest,
            authorization_operation_id: second_authorization.unsigned.governance_op_id,
            authorization_operation: second_authorization,
            source_transport_binding: manifest.id_body.active_devices.as_slice()[0]
                .transport_binding
                .clone(),
            account_route: None,
            catch_up: PairingBootstrapCatchUpPlan {
                governance_heads: manifest.id_body.governance_heads.clone(),
                governance_page_records: 512,
                document_catalog_page_records: 256,
                require_complete_governance: true,
                require_complete_document_catalog: true,
            },
            manifest,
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
                version: WireVersion::new(),
                account_id: self.account_id(),
                requester_device_id: self.second.device_id(),
                requester_device_generation: self.second.generation(),
                requester_manifest_id: self.bundle.manifest.manifest_id,
                initiator_endpoint_id: self.second_endpoint,
                responder_endpoint_id: self.first_endpoint,
                request_nonce: CatalogRequestNonce::from_bytes([41; 32]),
                peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                limit: 256,
            })
            .unwrap();
        let catalog = CatalogIdBody {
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
                        version: WireVersion::new(),
                        request_id: request.request_id,
                        request_nonce: request.unsigned.request_nonce,
                        account_id: self.account_id(),
                        responder_device_id: self.first.device_id(),
                        responder_device_generation: self.first.generation(),
                        responder_manifest_id: self.bundle.manifest.manifest_id,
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
        store.stage_paired_identity(&paired).unwrap();
        store
            .pairing_bootstraps()
            .install_opened_for_pending_identity(&self.opened(), &self.governance)
            .unwrap();
    }

    fn tokens(
        &self,
        store: &Store,
    ) -> (
        hub_store::TransportBindingCommitToken,
        hub_store::TransportBindingCommitToken,
    ) {
        let requester = store
            .transport_bindings()
            .commit_token(
                TransportBindingSelector {
                    account_id: self.account_id(),
                    device_id: self.second.device_id(),
                    device_generation: self.second.generation(),
                },
                self.second_endpoint,
                1,
            )
            .unwrap();
        let responder = store
            .transport_bindings()
            .commit_token(
                TransportBindingSelector {
                    account_id: self.account_id(),
                    device_id: self.first.device_id(),
                    device_generation: self.first.generation(),
                },
                self.first_endpoint,
                1,
            )
            .unwrap();
        (requester, responder)
    }
}

#[test]
fn signed_complete_catalog_survives_restart_and_replay() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    let evidence = fixture.evidence();
    let (requester, responder) = fixture.tokens(&store);
    store
        .pairing_catch_up()
        .record(&evidence, &requester, &responder)
        .unwrap();
    store
        .pairing_catch_up()
        .record(&evidence, &requester, &responder)
        .unwrap();
    assert_eq!(
        store.pairing_catch_up().get(fixture.account_id()).unwrap(),
        Some(evidence.clone())
    );
    store
        .pairing_bootstraps()
        .mark_history_unavailable(fixture.account_id())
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
        .mark_catching_up(fixture.account_id())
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
    let (requester, responder) = fixture.tokens(&store);

    store
        .pairing_catch_up()
        .record(&evidence, &requester, &responder)
        .unwrap();
    store
        .pairing_catch_up()
        .record(&evidence, &requester, &responder)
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
    let (requester, responder) = fixture.tokens(&store);
    store
        .pairing_catch_up()
        .record(&evidence, &requester, &responder)
        .unwrap();

    assert!(matches!(
        store
            .pairing_catch_up()
            .record(&fixture.evidence(), &requester, &responder),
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
    let relationships = (0_u16..513)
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
    let (requester, responder) = fixture.tokens(&store);

    assert!(matches!(
        store
            .pairing_catch_up()
            .record(&evidence, &requester, &responder),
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
    let (requester, responder) = fixture.tokens(&store);
    let mut evidence = fixture.evidence();
    let mut entries = evidence.pages[0].unsigned.entries.clone().into_inner();
    entries[0].heads = SyncHeads::new(vec![[99; 32]]).unwrap();
    evidence.pages[0].unsigned.entries = BoundedVec::new(entries).unwrap();
    assert!(matches!(
        store
            .pairing_catch_up()
            .record(&evidence, &requester, &responder),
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
    let (requester, responder) = fixture.tokens(&store);
    assert!(matches!(
        store
            .pairing_catch_up()
            .record(&evidence, &requester, &responder),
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
fn stale_transport_binding_token_leaves_no_partial_row() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    let evidence = fixture.evidence();
    let (requester, responder) = fixture.tokens(&store);
    let authority = validate_complete_governance(fixture.account_id(), &fixture.governance)
        .unwrap()
        .authority_snapshot()
        .unwrap();
    let updated = binding(
        &fixture.root,
        &fixture.first,
        IrohEndpointId::from_bytes([50; 32]),
        2,
    );
    assert_eq!(
        store
            .transport_bindings()
            .install_update(&authority, &updated)
            .unwrap(),
        TransportBindingInstallOutcome::Updated
    );
    assert!(matches!(
        store
            .pairing_catch_up()
            .record(&evidence, &requester, &responder),
        Err(PairingCatchUpStoreError::TransportBinding(
            TransportBindingStoreError::AuthorizationBindingChanged
        ))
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
    let (requester, responder) = fixture.tokens(&store);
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
                    .id_body
                    .governance_heads
                    .as_slice()
                    .to_vec(),
            )
            .unwrap(),
            2,
        )
        .unwrap();
    store
        .governance()
        .append(
            &revoke,
            fixture.bundle.manifest.id_body.governance_heads.as_slice(),
        )
        .unwrap();
    assert!(matches!(
        store
            .pairing_catch_up()
            .record(&evidence, &requester, &responder),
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
    let (requester, responder) = fixture.tokens(&store);
    store
        .pairing_catch_up()
        .record(&evidence, &requester, &responder)
        .unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("pairing_catch_up"))
        .unwrap()
        .insert(fixture.account_id().as_bytes().as_slice(), &[1, 2, 3][..])
        .unwrap();
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::Corrupt("pairing catch-up startup audit failed"))
    ));
}

fn binding(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint: IrohEndpointId,
    addressing_generation: u32,
) -> hub_core::manifest::TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: endpoint,
            addressing_generation,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}
