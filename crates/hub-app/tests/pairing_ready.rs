use hub_app::HubApp;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    device_catalog::{
        CatalogEntry, CatalogIdBody, CatalogPageUnsigned, CatalogRequestUnsigned, derive_catalog_id,
    },
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    governance::{
        DocumentIdBody, GovernanceRefs, OperationIdBody, RootGovernanceEnvelope, ScopeIdBody,
        SignedOpUnsigned, derive_document_id, derive_operation_id, derive_scope_id,
    },
    ids::{AccountId, IrohEndpointId, MailboxInboxId, ManifestId, PairingSessionId},
    manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapDocuments,
    },
    wire::{
        CatalogRequestNonce, DeviceOperationKind, DocumentKind, PairingTranscriptDigest,
        WireVersion,
    },
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_store::{
    OutboxStoreError, PairingBootstrapStage, PairingBootstrapStoreError, PairingCatchUpEvidence,
    PairingWriterAuthority, SenderSelector, SourceSelector, SourceStoreError,
    TransportBindingInstallOutcome, TransportBindingSelector,
};
use hub_viewbase::validate_complete_governance;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const FIRST_ENDPOINT: IrohEndpointId = IrohEndpointId::from_bytes([31; 32]);
const SECOND_ENDPOINT: IrohEndpointId = IrohEndpointId::from_bytes([32; 32]);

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
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let first = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let second = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let mailbox = MailboxInboxId::from_bytes([30; 32]);
        let first_authorization = root
            .authorize_device(
                &first,
                binding(&root, &first, FIRST_ENDPOINT),
                mailbox,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let second_authorization = root
            .authorize_device(
                &second,
                binding(&root, &second, SECOND_ENDPOINT),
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
            session_id: PairingSessionId::from_bytes([33; 16]),
            transcript_digest: PairingTranscriptDigest::from_bytes([34; 32]),
            authorization_operation_id: second_authorization.unsigned.governance_op_id,
            authorization_operation: second_authorization,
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
        }
    }

    fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    fn empty_evidence(&self) -> PairingCatchUpEvidence {
        self.evidence(Vec::new())
    }

    fn evidence(&self, entries: Vec<CatalogEntry>) -> PairingCatchUpEvidence {
        let request = self
            .second
            .sign_catalog_request(CatalogRequestUnsigned {
                version: WireVersion::new(),
                account_id: self.account_id(),
                requester_device_id: self.second.device_id(),
                requester_device_generation: self.second.generation(),
                requester_manifest_id: self.bundle.manifest.manifest_id,
                initiator_endpoint_id: SECOND_ENDPOINT,
                responder_endpoint_id: FIRST_ENDPOINT,
                request_nonce: CatalogRequestNonce::from_bytes([41; 32]),
                peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                limit: 256,
            })
            .unwrap();
        let catalog = CatalogIdBody {
            version: WireVersion::new(),
            account_id: self.account_id(),
            entries: BoundedVec::new(entries.clone()).unwrap(),
            peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
        };
        let page = self
            .first
            .sign_catalog_page(CatalogPageUnsigned {
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                account_id: self.account_id(),
                responder_device_id: self.first.device_id(),
                responder_device_generation: self.first.generation(),
                responder_manifest_id: self.bundle.manifest.manifest_id,
                initiator_endpoint_id: SECOND_ENDPOINT,
                responder_endpoint_id: FIRST_ENDPOINT,
                catalog_id: derive_catalog_id(&catalog).unwrap(),
                page_index: 0,
                entries: BoundedVec::new(entries).unwrap(),
                peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                next_cursor: None,
                complete: true,
            })
            .unwrap();
        PairingCatchUpEvidence {
            version: WireVersion::new(),
            request,
            pages: vec![page],
        }
    }

    fn install_and_record(&self, app: &HubApp, evidence: &PairingCatchUpEvidence) {
        app.store()
            .pairing_bootstraps()
            .install(&self.bundle, &self.governance)
            .unwrap();
        let requester = app
            .store()
            .transport_bindings()
            .commit_token(
                TransportBindingSelector {
                    account_id: self.account_id(),
                    device_id: self.second.device_id(),
                    device_generation: self.second.generation(),
                },
                SECOND_ENDPOINT,
                1,
            )
            .unwrap();
        let responder = app
            .store()
            .transport_bindings()
            .commit_token(
                TransportBindingSelector {
                    account_id: self.account_id(),
                    device_id: self.first.device_id(),
                    device_generation: self.first.generation(),
                },
                FIRST_ENDPOINT,
                1,
            )
            .unwrap();
        app.store()
            .pairing_catch_up()
            .record(evidence, &requester, &responder)
            .unwrap();
    }

    fn operation(
        &self,
        device: &DeviceKeyBundle,
        manifest_id: ManifestId,
    ) -> hub_crypto::LocallyAuthoredSourceOperation {
        let scope_id = derive_scope_id(&ScopeIdBody::account(self.account_id())).unwrap();
        let document_id = derive_document_id(&DocumentIdBody {
            version: WireVersion::new(),
            scope_id,
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        })
        .unwrap();
        let id_body = OperationIdBody {
            version: WireVersion::new(),
            account_id: self.account_id(),
            scope_id,
            document_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            source_seq: 1,
            previous_operation_id: None,
            created_at_ms: 1,
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: BoundedBytes::new(vec![1]).unwrap(),
        };
        let operation = device
            .sign_operation(SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap();
        device.prove_locally_authored(&operation).unwrap()
    }
}

#[test]
fn exact_catalog_publishes_ready_and_only_enables_paired_writer() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let evidence = fixture.empty_evidence();
    fixture.install_and_record(&app, &evidence);

    let checkpoint = app.complete_pairing_catch_up(fixture.account_id()).unwrap();
    assert_eq!(
        app.complete_pairing_catch_up(fixture.account_id()).unwrap(),
        checkpoint
    );
    let snapshot = app
        .store()
        .pairing_bootstraps()
        .get(fixture.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.stage, PairingBootstrapStage::Ready);
    let ready = snapshot.ready.unwrap();
    assert_eq!(ready.writer_device_id, fixture.second.device_id());
    assert_eq!(ready.ready_manifest_id, fixture.bundle.manifest.manifest_id);
    assert_eq!(
        ready.writer_authority,
        PairingWriterAuthority::Enabled(fixture.bundle.manifest.manifest_id)
    );
    assert_eq!(ready.checkpoint_id, checkpoint.snapshot.view_id);
    drop(app);

    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(
        app.store()
            .account_views()
            .load_current_checkpoint(fixture.account_id())
            .unwrap()
            .is_some()
    );

    let wrong_device = fixture.operation(&fixture.first, fixture.bundle.manifest.manifest_id);
    assert!(matches!(
        app.store()
            .local_sources()
            .append_idempotent(&wrong_device, None),
        Err(SourceStoreError::PairingBootstrap(
            PairingBootstrapStoreError::WriterUnauthorized
        ))
    ));
    let wrong_manifest = fixture.operation(&fixture.second, ManifestId::from_bytes([90; 32]));
    assert!(matches!(
        app.store()
            .local_sources()
            .append_idempotent(&wrong_manifest, None),
        Err(SourceStoreError::PairingBootstrap(
            PairingBootstrapStoreError::WriterUnauthorized
        ))
    ));
    assert!(matches!(
        app.store().outbox().enqueue_new(
            SenderSelector {
                account_id: fixture.account_id(),
                device_id: fixture.first.device_id(),
                device_generation: fixture.first.generation(),
            },
            AccountId::from_bytes([80; 32]),
            &mut PatternEntropy(81),
            |_, _| -> Result<hub_core::packet::PacketEnvelope, hub_crypto::CryptoError> {
                panic!("wrong writer must fail before allocation")
            },
        ),
        Err(OutboxStoreError::PairingBootstrap(
            PairingBootstrapStoreError::WriterUnauthorized
        ))
    ));

    let accepted = fixture.operation(&fixture.second, fixture.bundle.manifest.manifest_id);
    app.store()
        .local_sources()
        .append_idempotent(&accepted, None)
        .unwrap();
    let selector = SourceSelector {
        account_id: fixture.account_id(),
        device_id: fixture.second.device_id(),
        device_generation: fixture.second.generation(),
    };
    assert_eq!(
        app.store()
            .local_sources()
            .load_chain(selector)
            .unwrap()
            .len(),
        1
    );
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert!(
        reopened
            .store()
            .account_views()
            .load_current_checkpoint(fixture.account_id())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        reopened
            .store()
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .unwrap()
            .stage,
        PairingBootstrapStage::Ready
    );
}

#[test]
fn missing_document_head_keeps_writer_catching_up_without_checkpoint() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let scope_id = derive_scope_id(&ScopeIdBody::account(fixture.account_id())).unwrap();
    let descriptor = SyncDocumentDescriptor::account(DocumentIdBody {
        version: WireVersion::new(),
        scope_id,
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    });
    let evidence = fixture.evidence(vec![CatalogEntry {
        version: WireVersion::new(),
        document_id: descriptor.derive_document_id().unwrap(),
        descriptor,
        heads: SyncHeads::new(vec![[40; 32]]).unwrap(),
    }]);
    fixture.install_and_record(&app, &evidence);

    assert!(app.complete_pairing_catch_up(fixture.account_id()).is_err());
    assert_eq!(
        app.store()
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .unwrap()
            .stage,
        PairingBootstrapStage::CatchingUp
    );
    assert!(
        app.store()
            .account_views()
            .load_current_checkpoint(fixture.account_id())
            .unwrap()
            .is_none()
    );
}

#[test]
fn changed_responder_binding_keeps_writer_catching_up() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let evidence = fixture.empty_evidence();
    fixture.install_and_record(&app, &evidence);
    let authority = validate_complete_governance(fixture.account_id(), &fixture.governance)
        .unwrap()
        .authority_snapshot()
        .unwrap();
    let changed = fixture
        .first
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: fixture.account_id(),
            device_id: fixture.first.device_id(),
            device_generation: fixture.first.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([70; 32]),
            addressing_generation: 2,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    assert_eq!(
        app.store()
            .transport_bindings()
            .install_update(&authority, &changed)
            .unwrap(),
        TransportBindingInstallOutcome::Updated
    );

    assert!(app.complete_pairing_catch_up(fixture.account_id()).is_err());
    assert_eq!(
        app.store()
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .unwrap()
            .stage,
        PairingBootstrapStage::CatchingUp
    );
    assert!(
        app.store()
            .account_views()
            .load_current_checkpoint(fixture.account_id())
            .unwrap()
            .is_none()
    );
}

fn binding(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint: IrohEndpointId,
) -> hub_core::manifest::TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: endpoint,
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}
