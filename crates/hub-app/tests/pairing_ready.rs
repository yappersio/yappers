#![cfg(windows)]

use hub_app::{HubApp, SyncAuthorityStateError, sync::AuthorizedPeerError};
use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::encode_canonical_body,
    device_catalog::{
        CatalogEntry, CatalogIdBody, CatalogPageUnsigned, CatalogRequestUnsigned, derive_catalog_id,
    },
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    governance::{
        DocumentIdBody, GovernanceRefs, OperationIdBody, RootGovernanceEnvelope, ScopeIdBody,
        SignedOpUnsigned, derive_document_id, derive_operation_id, derive_scope_id,
    },
    hub_card::HubCardUnsigned,
    ids::{AccountId, IrohEndpointId, MailboxInboxId, ManifestId, PairingSessionId},
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    manifest_refresh::{
        AssembledManifestRefreshClosure, ManifestRefreshClosureIdBody,
        ManifestRefreshEvidenceEntry, ManifestRefreshEvidenceSetHashBody, ManifestRefreshRequest,
        ManifestRefreshRequestUnsigned, derive_manifest_refresh_envelope_digest,
        derive_manifest_refresh_evidence_set_hash, derive_manifest_refresh_route_hash,
    },
    pairing::{
        PairingApproverChallenge, PairingAuthorizationProposal, PairingDirectAddresses,
        PairingPreAuthorizationTranscript, PairingRelayUrls, PairingSessionOffer,
        PairingSessionSecret,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapDocuments,
    },
    wire::{
        CatalogRequestNonce, DeviceOperationKind, DocumentKind, FriendSubmissionSecret,
        PairingMode, PairingNonce, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    PairingExporterSecret, RootSigningKey, VaultRecord, create_pairing_authorization_proposal,
    open_pairing_bootstrap, seal_pairing_bootstrap,
};
use hub_store::{
    OutboxStoreError, PairedIdentity, PairingBootstrapStage, PairingBootstrapStoreError,
    PairingCatchUpEvidence, PairingWriterAuthority, PairingWriterManifestOutcome, SenderSelector,
    SourceSelector, SourceStoreError, TransportBindingInstallOutcome, TransportBindingSelector,
};
use hub_viewbase::validate_complete_governance;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const FIRST_ENDPOINT: IrohEndpointId = IrohEndpointId::from_bytes([31; 32]);
const THIRD_ENDPOINT: IrohEndpointId = IrohEndpointId::from_bytes([33; 32]);

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

#[path = "pairing_ready/manifest_refresh_gate.rs"]
mod manifest_refresh_gate;
#[path = "pairing_ready/manifest_refresh_network.rs"]
mod manifest_refresh_network;

#[test]
fn same_account_manifest_refresh_advances_paired_writer_atomically() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let evidence = fixture.empty_evidence();
    fixture.install_and_record(&app, &evidence);
    app.complete_pairing_catch_up(fixture.account_id()).unwrap();
    app.rebuild_current_account_authority(fixture.account_id())
        .unwrap();
    let old_context = app
        .authorize_sync_peer(
            fixture.account_id(),
            fixture.first.device_id(),
            fixture.first.generation(),
            FIRST_ENDPOINT,
        )
        .unwrap();

    let third = DeviceKeyBundle::generate(1, &mut PatternEntropy(60)).unwrap();
    let authorization = fixture
        .root
        .authorize_device(
            &third,
            binding(&fixture.root, &third, THIRD_ENDPOINT),
            fixture.bundle.manifest.id_body.mailbox_inbox_id,
            fixture.bundle.manifest.id_body.governance_heads.clone(),
            2,
        )
        .unwrap();
    let mut governance = fixture.governance.clone();
    governance.push(authorization);
    let (target, refresh) = fixture.refresh(governance);

    let request = fixture.same_account_manifest_refresh_request();
    let adopted = app
        .store()
        .adopt_same_account_manifest(&request, &fixture.requester_token(&app), &refresh, 1)
        .unwrap();
    assert_eq!(adopted.manifest_id, target.manifest_id);
    assert_eq!(adopted.writer, PairingWriterManifestOutcome::Advanced);
    assert!(matches!(
        app.revalidate_sync_peer(&old_context),
        Err(SyncAuthorityStateError::Authorization(
            AuthorizedPeerError::DurableGovernanceChanged
        ))
    ));
    let live = app
        .rebuild_current_account_authority(fixture.account_id())
        .unwrap();
    assert_eq!(live.manifest_id, target.manifest_id);
    assert_eq!(live.governance_frontier, adopted.governance_frontier);
    assert!(matches!(
        app.revalidate_sync_peer(&old_context),
        Err(SyncAuthorityStateError::Authorization(
            AuthorizedPeerError::CurrentManifestChanged
        ))
    ));
    app.authorize_sync_peer(
        fixture.account_id(),
        third.device_id(),
        third.generation(),
        THIRD_ENDPOINT,
    )
    .unwrap();
    assert_eq!(
        app.store()
            .adopt_same_account_manifest(&request, &fixture.requester_token(&app), &refresh, 1)
            .unwrap()
            .writer,
        PairingWriterManifestOutcome::AlreadyCurrent
    );
    assert!(
        app.store()
            .account_views()
            .load_current_checkpoint(fixture.account_id())
            .unwrap()
            .is_none()
    );
    assert!(
        app.store()
            .transport_bindings()
            .get(TransportBindingSelector {
                account_id: fixture.account_id(),
                device_id: third.device_id(),
                device_generation: third.generation(),
            })
            .unwrap()
            .is_some()
    );
    assert!(matches!(
        app.store().local_sources().append_idempotent(
            &fixture.operation(&fixture.second, fixture.bundle.manifest.manifest_id),
            None,
        ),
        Err(SourceStoreError::PairingBootstrap(
            PairingBootstrapStoreError::WriterUnauthorized
        ))
    ));
    app.store()
        .local_sources()
        .append_idempotent(
            &fixture.operation(&fixture.second, target.manifest_id),
            None,
        )
        .unwrap();
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .rebuild_current_account_authority(fixture.account_id())
            .unwrap()
            .manifest_id,
        target.manifest_id
    );
    reopened
        .authorize_sync_peer(
            fixture.account_id(),
            third.device_id(),
            third.generation(),
            THIRD_ENDPOINT,
        )
        .unwrap();
    let ready = reopened
        .store()
        .pairing_bootstraps()
        .get(fixture.account_id())
        .unwrap()
        .unwrap()
        .ready
        .unwrap();
    assert_eq!(
        ready.writer_authority,
        PairingWriterAuthority::Enabled(target.manifest_id)
    );
}

#[test]
fn invalid_manifest_refresh_commitment_leaves_ready_state_unchanged() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let evidence = fixture.empty_evidence();
    fixture.install_and_record(&app, &evidence);
    app.complete_pairing_catch_up(fixture.account_id()).unwrap();

    let third = DeviceKeyBundle::generate(1, &mut PatternEntropy(61)).unwrap();
    let authorization = fixture
        .root
        .authorize_device(
            &third,
            binding(&fixture.root, &third, THIRD_ENDPOINT),
            fixture.bundle.manifest.id_body.mailbox_inbox_id,
            fixture.bundle.manifest.id_body.governance_heads.clone(),
            2,
        )
        .unwrap();
    let mut governance = fixture.governance.clone();
    governance.push(authorization);
    let (target, mut refresh) = fixture.refresh(governance);
    refresh.closure.evidence_set_hash =
        hub_core::ids::ManifestRefreshEvidenceSetHash::from_bytes([99; 32]);

    assert!(matches!(
        app.store().adopt_same_account_manifest(
            &fixture.same_account_manifest_refresh_request(),
            &fixture.requester_token(&app),
            &refresh,
            1,
        ),
        Err(hub_store::SameAccountManifestAdoptionError::CommitmentMismatch)
    ));
    assert!(
        app.store()
            .manifests()
            .get(fixture.account_id(), target.manifest_id)
            .unwrap()
            .is_none()
    );
    let ready = app
        .store()
        .pairing_bootstraps()
        .get(fixture.account_id())
        .unwrap()
        .unwrap()
        .ready
        .unwrap();
    assert_eq!(
        ready.writer_authority,
        PairingWriterAuthority::Enabled(fixture.bundle.manifest.manifest_id)
    );
    assert!(
        app.store()
            .account_views()
            .load_current_checkpoint(fixture.account_id())
            .unwrap()
            .is_some()
    );
}

#[test]
fn stale_same_account_requester_token_leaves_durable_state_unchanged() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let evidence = fixture.empty_evidence();
    fixture.install_and_record(&app, &evidence);
    app.complete_pairing_catch_up(fixture.account_id()).unwrap();

    let third = DeviceKeyBundle::generate(1, &mut PatternEntropy(64)).unwrap();
    let authorization = fixture
        .root
        .authorize_device(
            &third,
            binding(&fixture.root, &third, THIRD_ENDPOINT),
            fixture.bundle.manifest.id_body.mailbox_inbox_id,
            fixture.bundle.manifest.id_body.governance_heads.clone(),
            2,
        )
        .unwrap();
    let mut governance = fixture.governance.clone();
    governance.push(authorization);
    let (target, refresh) = fixture.refresh(governance);
    let request = fixture.same_account_manifest_refresh_request();
    let stale_token = fixture.requester_token(&app);
    let authority = validate_complete_governance(fixture.account_id(), &fixture.governance)
        .unwrap()
        .authority_snapshot()
        .unwrap();
    let rotated = fixture
        .second
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: fixture.account_id(),
            device_id: fixture.second.device_id(),
            device_generation: fixture.second.generation(),
            iroh_endpoint_id: fixture.second_endpoint,
            addressing_generation: 2,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    app.store()
        .transport_bindings()
        .install_update(&authority, &rotated)
        .unwrap();

    assert!(matches!(
        app.store()
            .adopt_same_account_manifest(&request, &stale_token, &refresh, 1),
        Err(
            hub_store::SameAccountManifestAdoptionError::TransportBinding(
                hub_store::TransportBindingStoreError::AuthorizationBindingChanged
            )
        )
    ));
    assert!(
        app.store()
            .manifests()
            .get(fixture.account_id(), target.manifest_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        app.store()
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .unwrap()
            .ready
            .unwrap()
            .writer_authority,
        PairingWriterAuthority::Enabled(fixture.bundle.manifest.manifest_id)
    );
}

#[test]
fn revoke_manifest_disables_paired_writer_across_restart() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let evidence = fixture.empty_evidence();
    fixture.install_and_record(&app, &evidence);
    app.complete_pairing_catch_up(fixture.account_id()).unwrap();

    let revoke = fixture
        .root
        .revoke_device(
            fixture.second.device_id(),
            fixture.second.generation(),
            0,
            None,
            fixture.bundle.manifest.id_body.governance_heads.clone(),
            2,
        )
        .unwrap();
    let mut governance = fixture.governance.clone();
    governance.push(revoke);
    let (target, refresh) = fixture.refresh(governance);
    assert!(
        !target
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.device_id == fixture.second.device_id())
    );

    let revoked_request = fixture.same_account_manifest_refresh_request();
    let revoked_token = fixture.requester_token(&app);
    let adopted = app
        .store()
        .adopt_same_account_manifest(&revoked_request, &revoked_token, &refresh, 1)
        .unwrap();
    assert_eq!(adopted.writer, PairingWriterManifestOutcome::Disabled);
    app.rebuild_current_account_authority(fixture.account_id())
        .unwrap();
    assert!(matches!(
        app.authorize_sync_peer(
            fixture.account_id(),
            fixture.second.device_id(),
            fixture.second.generation(),
            fixture.second_endpoint,
        ),
        Err(SyncAuthorityStateError::Authorization(
            AuthorizedPeerError::PeerNotActive
        ))
    ));
    let revoked_selector = TransportBindingSelector {
        account_id: fixture.account_id(),
        device_id: fixture.second.device_id(),
        device_generation: fixture.second.generation(),
    };
    assert!(matches!(
        app.store().transport_bindings().selected_with_token(
            revoked_selector,
            fixture.second_endpoint,
            1
        ),
        Err(hub_store::TransportBindingStoreError::MissingBaseline)
    ));
    let checkpoint_before_denied_replay = app
        .store()
        .account_views()
        .load_current_checkpoint(fixture.account_id())
        .unwrap();
    let writer_before_denied_replay = app
        .store()
        .pairing_bootstraps()
        .get(fixture.account_id())
        .unwrap()
        .unwrap()
        .ready
        .unwrap()
        .writer_authority;
    assert!(
        app.store()
            .adopt_same_account_manifest(&revoked_request, &revoked_token, &refresh, 1)
            .is_err()
    );
    assert_eq!(
        app.store()
            .account_views()
            .load_current_checkpoint(fixture.account_id())
            .unwrap(),
        checkpoint_before_denied_replay
    );
    assert_eq!(
        app.store()
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .unwrap()
            .ready
            .unwrap()
            .writer_authority,
        writer_before_denied_replay
    );

    assert!(matches!(
        app.store().local_sources().append_idempotent(
            &fixture.operation(&fixture.second, target.manifest_id),
            None,
        ),
        Err(SourceStoreError::PairingBootstrap(
            PairingBootstrapStoreError::WriterUnauthorized
        ))
    ));
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let ready = reopened
        .store()
        .pairing_bootstraps()
        .get(fixture.account_id())
        .unwrap()
        .unwrap()
        .ready
        .unwrap();
    assert_eq!(ready.writer_authority, PairingWriterAuthority::Disabled);
}

struct Fixture {
    root: RootSigningKey,
    first: DeviceKeyBundle,
    second: DeviceKeyBundle,
    governance: Vec<RootGovernanceEnvelope>,
    bundle: PairingBootstrapBundle,
    first_endpoint: IrohEndpointId,
    second_endpoint: IrohEndpointId,
    transcript: PairingPreAuthorizationTranscript,
    proposal: PairingAuthorizationProposal,
    endpoint_secret: IrohEndpointSecret,
}

impl Fixture {
    fn new() -> Self {
        let endpoint_secret = IrohEndpointSecret::from_bytes([30; 32]);
        Self::new_at(
            FIRST_ENDPOINT,
            endpoint_secret.endpoint_id(),
            endpoint_secret,
        )
    }

    fn new_at(
        first_endpoint: IrohEndpointId,
        second_endpoint: IrohEndpointId,
        endpoint_secret: IrohEndpointSecret,
    ) -> Self {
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
                binding(&root, &first, first_endpoint),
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
            first_endpoint,
            second_endpoint,
            transcript,
            proposal,
            endpoint_secret,
        }
    }

    fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    fn requester_token(&self, app: &HubApp) -> hub_store::TransportBindingCommitToken {
        app.store()
            .transport_bindings()
            .selected_with_token(
                TransportBindingSelector {
                    account_id: self.account_id(),
                    device_id: self.second.device_id(),
                    device_generation: self.second.generation(),
                },
                self.second_endpoint,
                1,
            )
            .unwrap()
            .1
    }

    fn same_account_manifest_refresh_request(&self) -> ManifestRefreshRequest {
        self.second
            .sign_manifest_refresh_request(ManifestRefreshRequestUnsigned {
                version: WireVersion::new(),
                requester_account: self.account_id(),
                requester_device_id: self.second.device_id(),
                requester_device_generation: self.second.generation(),
                requester_manifest_id: self.bundle.manifest.manifest_id,
                initiator_endpoint_id: self.second_endpoint,
                responder_account: self.account_id(),
                responder_device_id: self.first.device_id(),
                responder_device_generation: self.first.generation(),
                responder_endpoint_id: self.first_endpoint,
                request_nonce: hub_core::wire::ManifestRefreshRequestNonce::from_bytes([92; 32]),
                limit: 512,
            })
            .unwrap()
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
            entries: BoundedVec::new(entries.clone()).unwrap(),
            manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
            hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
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
                initiator_endpoint_id: self.second_endpoint,
                responder_endpoint_id: self.first_endpoint,
                catalog_id: derive_catalog_id(&catalog).unwrap(),
                page_index: 0,
                entries: BoundedVec::new(entries).unwrap(),
                manifests: BoundedVec::new(Vec::new()).unwrap(),
                hub_cards: BoundedVec::new(Vec::new()).unwrap(),
                peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                next_cursor: None,
                next_manifest_cursor: None,
                next_hub_card_cursor: None,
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
        let vault = VaultRecord::seal_device_windows(
            self.account_id(),
            &self.second,
            &self.endpoint_secret,
            &mut PatternEntropy(39),
        )
        .unwrap();
        let paired =
            PairedIdentity::new(vault, self.transcript.clone(), self.proposal.clone()).unwrap();
        app.store().stage_paired_identity(&paired).unwrap();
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
        let opened = open_pairing_bootstrap(
            self.second.encryption_key(),
            &session,
            &exporter,
            &self.transcript,
            &envelope,
        )
        .unwrap();
        app.store()
            .pairing_bootstraps()
            .install_opened_for_pending_identity(&opened, &self.governance)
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
                self.second_endpoint,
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
                self.first_endpoint,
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

    fn refresh(
        &self,
        mut governance: Vec<RootGovernanceEnvelope>,
    ) -> (
        hub_core::manifest::DeviceManifest,
        AssembledManifestRefreshClosure,
    ) {
        let target = validate_complete_governance(self.account_id(), &governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let signer = target
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == self.first.device_id())
            .unwrap();
        let route_card = self
            .first
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: self.account_id(),
                rotation_epoch: 1,
                signer_device_id: self.first.device_id(),
                signer_device_generation: self.first.generation(),
                signer_public_key: self.first.signing_key().public_key(),
                transport_binding: signer.transport_binding.clone(),
                manifest_id: target.manifest_id,
                manifest_generation: target.id_body.generation,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([90; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: target.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([91; 16]),
            })
            .unwrap();
        governance.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let evidence = ManifestRefreshEvidenceSetHashBody::new(
            self.account_id(),
            governance
                .iter()
                .map(|envelope| ManifestRefreshEvidenceEntry {
                    governance_op_id: envelope.unsigned.governance_op_id,
                    envelope_digest: derive_manifest_refresh_envelope_digest(envelope).unwrap(),
                })
                .collect(),
        )
        .unwrap();
        let refresh = AssembledManifestRefreshClosure {
            closure: ManifestRefreshClosureIdBody {
                version: WireVersion::new(),
                responder_account: self.account_id(),
                target_manifest_id: target.manifest_id,
                target_governance_heads: target.id_body.governance_heads.clone(),
                evidence_set_hash: derive_manifest_refresh_evidence_set_hash(&evidence).unwrap(),
                route_hash: derive_manifest_refresh_route_hash(&route_card).unwrap(),
                record_count: governance.len() as u64,
            },
            envelopes: governance,
            route_card,
        };
        (target, refresh)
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

#[test]
fn pairing_ready_restart_preserves_transport_conflict_as_fail_closed_state() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let evidence = fixture.empty_evidence();
    fixture.install_and_record(&app, &evidence);
    app.complete_pairing_catch_up(fixture.account_id()).unwrap();
    let authority = validate_complete_governance(fixture.account_id(), &fixture.governance)
        .unwrap()
        .authority_snapshot()
        .unwrap();
    let conflicting = fixture
        .first
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: fixture.account_id(),
            device_id: fixture.first.device_id(),
            device_generation: fixture.first.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([71; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    assert!(matches!(
        app.store()
            .transport_bindings()
            .install_update(&authority, &conflicting),
        Err(
            hub_store::TransportBindingStoreError::AddressingGenerationConflicted { generation: 1 }
        )
    ));
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert!(matches!(
        reopened
            .store()
            .transport_bindings()
            .get(TransportBindingSelector {
                account_id: fixture.account_id(),
                device_id: fixture.first.device_id(),
                device_generation: fixture.first.generation(),
            }),
        Err(
            hub_store::TransportBindingStoreError::AddressingGenerationConflicted { generation: 1 }
        )
    ));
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
