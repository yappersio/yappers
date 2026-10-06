use hub_app::{
    HubApp,
    sync::{
        AccountDocumentDescriptor, AuthorizedDocumentSyncOffer, DocumentActor, DocumentLimits,
        DocumentRegistry, DocumentSyncSession,
    },
};
use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    device_sync::SyncBudget,
    domain::{
        AccountContactBlocked, AccountOperationBody, AccountOperationPayload,
        OperationCausalParents, ProfileSet,
    },
    governance::{
        DocumentIdBody, DomainOperationPayload, GovernanceRefs, OperationIdBody,
        RootGovernanceEnvelope, ScopeIdBody, SignedOp, SignedOpUnsigned, derive_operation_id,
        derive_scope_id,
    },
    ids::{AccountId, IrohEndpointId, MailboxInboxId, ManifestId, OperationId},
    wire::{
        AccountOperationKind, DeviceOperationKind, DocumentKind, ReducedContactState, WireVersion,
    },
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_store::PeerSyncKey;
use hub_viewbase::{
    AccountReducerInput, DocumentCatalog, ExternalContactEvidenceCatalog, ManifestCatalog,
    reduce_account, reduce_source_generation, validate_complete_governance,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const MAX_EXCHANGE_ROUNDS: usize = 16;

#[test]
fn three_devices_converge_profile_and_block_after_empty_multi_peer_catch_up() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let dir_c = tempfile::tempdir().unwrap();
    let app_a = HubApp::open(Some(dir_a.path())).unwrap();
    let app_b = HubApp::open(Some(dir_b.path())).unwrap();
    let app_c = HubApp::open(Some(dir_c.path())).unwrap();

    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let account_id = root.account_id();
    let device_a = device(1);
    let device_b = device(2);
    let device_c = device(3);
    let mailbox = MailboxInboxId::from_bytes([9; 32]);
    let authorize_a = root
        .authorize_device(
            &device_a,
            stable_endpoint(account_id, &device_a, 11),
            mailbox,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let authorize_b = root
        .authorize_device(
            &device_b,
            stable_endpoint(account_id, &device_b, 12),
            mailbox,
            GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let authorize_c = root
        .authorize_device(
            &device_c,
            stable_endpoint(account_id, &device_c, 13),
            mailbox,
            GovernanceRefs::new(vec![authorize_b.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let governance_operations = vec![authorize_a, authorize_b, authorize_c];
    let governance = validate_complete_governance(account_id, &governance_operations).unwrap();
    let manifest = governance.reduction().manifest.clone().unwrap();
    let descriptor = account_core_descriptor(account_id);

    for app in [&app_a, &app_b, &app_c] {
        install_governance(app, &governance_operations);
        app.rebuild_account(
            account_id,
            std::slice::from_ref(&descriptor.body),
            &ExternalContactEvidenceCatalog::empty(),
        )
        .unwrap();
    }

    let operation_a = profile_operation(
        &device_a,
        &descriptor,
        manifest.manifest_id,
        "profile-a",
        1,
        None,
    );
    let blocked_peer = AccountId::from_bytes([77; 32]);
    let operation_b = contact_blocked_operation(
        &device_b,
        &descriptor,
        manifest.manifest_id,
        blocked_peer,
        2,
    );
    publish(&app_a, &device_a, &descriptor, &operation_a);
    publish(&app_b, &device_b, &descriptor, &operation_b);
    assert!(
        app_c
            .store()
            .documents()
            .get(account_id, descriptor.document_id)
            .unwrap()
            .is_none(),
        "device C must begin with no account-core document"
    );
    let initial_plan = app_c
        .plan_document_catch_up(
            &descriptor,
            vec![
                sync_offer(&app_c, &app_b, &device_b, &descriptor),
                sync_offer(&app_c, &app_a, &device_a, &descriptor),
            ],
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let planned_ids = initial_plan
        .targets()
        .iter()
        .map(AuthorizedDocumentSyncOffer::peer_device_id)
        .collect::<Vec<_>>();
    assert_eq!(planned_ids.len(), 2);
    assert!(planned_ids.windows(2).all(|pair| pair[0] < pair[1]));

    exchange(
        "C catches A",
        &app_c,
        &device_c,
        &app_a,
        &device_a,
        &descriptor,
        manifest.manifest_id,
    );
    assert_eq!(
        document_operation_ids(&app_c, &device_c, &descriptor),
        vec![operation_a.unsigned.operation_id]
    );

    exchange(
        "C catches B after A",
        &app_c,
        &device_c,
        &app_b,
        &device_b,
        &descriptor,
        manifest.manifest_id,
    );
    assert_operation_set(
        &app_c,
        &device_c,
        &descriptor,
        &[&operation_a, &operation_b],
    );
    for peer in [&device_a, &device_b] {
        assert!(
            app_c
                .store()
                .documents()
                .peer_sync_state(
                    PeerSyncKey::new(
                        account_id,
                        descriptor.document_id,
                        peer.device_id(),
                        peer.generation(),
                    )
                    .unwrap(),
                )
                .unwrap()
                .is_some(),
            "device C must retain separate durable state for each catch-up peer"
        );
    }

    // C edits the profile it caught up from A, so its edit supersedes A's rather than racing it.
    let operation_c = profile_operation(
        &device_c,
        &descriptor,
        manifest.manifest_id,
        "profile-c",
        3,
        Some(&operation_a),
    );
    publish(&app_c, &device_c, &descriptor, &operation_c);

    exchange(
        "A catches multi-peer C",
        &app_a,
        &device_a,
        &app_c,
        &device_c,
        &descriptor,
        manifest.manifest_id,
    );
    exchange(
        "B catches A last",
        &app_b,
        &device_b,
        &app_a,
        &device_a,
        &descriptor,
        manifest.manifest_id,
    );

    for (app, device) in [
        (&app_a, &device_a),
        (&app_b, &device_b),
        (&app_c, &device_c),
    ] {
        assert_operation_set(
            app,
            device,
            &descriptor,
            &[&operation_a, &operation_b, &operation_c],
        );
    }
    let heads_a = document_heads(&app_a, &descriptor);
    assert_eq!(document_heads(&app_b, &descriptor), heads_a);
    assert_eq!(document_heads(&app_c, &descriptor), heads_a);

    let rebuilt_a = app_a
        .rebuild_account(
            account_id,
            std::slice::from_ref(&descriptor.body),
            &ExternalContactEvidenceCatalog::empty(),
        )
        .unwrap();
    let rebuilt_b = app_b
        .rebuild_account(
            account_id,
            std::slice::from_ref(&descriptor.body),
            &ExternalContactEvidenceCatalog::empty(),
        )
        .unwrap();
    let rebuilt_c = app_c
        .rebuild_account(
            account_id,
            std::slice::from_ref(&descriptor.body),
            &ExternalContactEvidenceCatalog::empty(),
        )
        .unwrap();
    assert_eq!(rebuilt_b.account.snapshot(), rebuilt_a.account.snapshot());
    assert_eq!(rebuilt_c.account.snapshot(), rebuilt_a.account.snapshot());
    let snapshot = rebuilt_a.account.snapshot();
    assert_eq!(
        snapshot
            .id_body
            .profile
            .as_ref()
            .unwrap()
            .display_name
            .as_str(),
        "profile-c"
    );
    let blocked = snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == blocked_peer)
        .unwrap();
    assert_eq!(blocked.state, ReducedContactState::BLOCKED);

    let mut manifests = ManifestCatalog::new();
    manifests
        .validate_and_insert(&manifest, &governance_operations)
        .unwrap();
    let sources = [
        reduce_source_generation(
            account_id,
            device_a.device_id(),
            device_a.generation(),
            &governance,
            std::slice::from_ref(&operation_a),
            &manifests,
        )
        .unwrap(),
        reduce_source_generation(
            account_id,
            device_b.device_id(),
            device_b.generation(),
            &governance,
            std::slice::from_ref(&operation_b),
            &manifests,
        )
        .unwrap(),
        reduce_source_generation(
            account_id,
            device_c.device_id(),
            device_c.generation(),
            &governance,
            std::slice::from_ref(&operation_c),
            &manifests,
        )
        .unwrap(),
    ];
    let documents =
        DocumentCatalog::new(account_id, std::slice::from_ref(&descriptor.body)).unwrap();
    let direct = reduce_account(AccountReducerInput {
        account_id,
        governance: &governance,
        sources: &sources,
        documents: &documents,
        external_contacts: &ExternalContactEvidenceCatalog::empty(),
    })
    .unwrap();
    assert_eq!(rebuilt_a.account.snapshot(), direct.snapshot());
}

fn install_governance(app: &HubApp, operations: &[RootGovernanceEnvelope]) {
    let mut frontier = Vec::new();
    for operation in operations {
        frontier = app
            .store()
            .governance()
            .append(operation, &frontier)
            .unwrap();
    }
}

fn publish(
    app: &HubApp,
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    operation: &SignedOp,
) {
    let local = device.prove_locally_authored(operation).unwrap();
    app.local_documents()
        .publish(
            &local,
            None,
            descriptor.clone(),
            actor(device),
            DocumentLimits::production(),
        )
        .unwrap();
}

#[allow(clippy::too_many_arguments)]
fn exchange(
    label: &str,
    left_app: &HubApp,
    left_device: &DeviceKeyBundle,
    right_app: &HubApp,
    right_device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
) {
    let mut left = open_session(
        left_app,
        left_device,
        right_app,
        right_device,
        descriptor,
        manifest_id,
    );
    let mut right = open_session(
        right_app,
        right_device,
        left_app,
        left_device,
        descriptor,
        manifest_id,
    );
    let mut converged = false;
    for _ in 0..MAX_EXCHANGE_ROUNDS {
        let left_to_right = left.next_message().unwrap();
        if let Some(message) = &left_to_right {
            right.receive_message(message).unwrap();
        }
        let right_to_left = right.next_message().unwrap();
        if let Some(message) = &right_to_left {
            left.receive_message(message).unwrap();
        }
        if left_to_right.is_none() && right_to_left.is_none() {
            converged = true;
            break;
        }
    }
    assert!(
        converged,
        "{label} did not converge within {MAX_EXCHANGE_ROUNDS} rounds"
    );
}

fn open_session<'a>(
    app: &'a HubApp,
    local_device: &DeviceKeyBundle,
    peer_app: &HubApp,
    peer_device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
) -> DocumentSyncSession<'a> {
    let offer = sync_offer(app, peer_app, peer_device, descriptor);
    let mut targets = app
        .plan_document_catch_up(descriptor, vec![offer], SyncBudget::profile_maximum())
        .unwrap()
        .into_targets();
    assert_eq!(targets.len(), 1);
    let (context, open) = targets.pop().unwrap().into_parts();
    assert_eq!(open.manifest_id, manifest_id);
    app.open_document_sync_session(
        context,
        &open,
        descriptor.clone(),
        actor(local_device),
        DocumentLimits::production(),
        SyncBudget::profile_maximum(),
    )
    .unwrap()
}

fn sync_offer(
    app: &HubApp,
    peer_app: &HubApp,
    peer_device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
) -> AuthorizedDocumentSyncOffer {
    let context = app
        .authorize_sync_peer(
            descriptor.account_id,
            peer_device.device_id(),
            peer_device.generation(),
            endpoint_id(peer_device),
        )
        .unwrap();
    let open = peer_app
        .build_document_sync_open(descriptor, peer_device, SyncBudget::profile_maximum())
        .unwrap();
    AuthorizedDocumentSyncOffer::new(context, open)
}

fn document_heads(app: &HubApp, descriptor: &AccountDocumentDescriptor) -> Vec<[u8; 32]> {
    app.store()
        .documents()
        .get(descriptor.account_id, descriptor.document_id)
        .unwrap()
        .unwrap()
        .heads
}

fn document_operation_ids(
    app: &HubApp,
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
) -> Vec<OperationId> {
    let mut persisted = DocumentRegistry::new(app.store())
        .load_or_create(
            descriptor.clone(),
            actor(device),
            DocumentLimits::production(),
        )
        .unwrap();
    let mut ids = persisted
        .document_mut()
        .extract()
        .unwrap()
        .operations
        .into_iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect::<Vec<_>>();
    ids.sort_unstable();
    ids
}

fn assert_operation_set(
    app: &HubApp,
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    expected: &[&SignedOp],
) {
    let mut expected = expected
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect::<Vec<_>>();
    expected.sort_unstable();
    assert_eq!(document_operation_ids(app, device, descriptor), expected);
}

/// A profile set supersedes `parent` by naming it as both profile and causal parent at the
/// next revision; without a parent it starts the profile at revision 1.
fn profile_operation(
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
    display_name: &str,
    created_at_ms: u64,
    parent: Option<&SignedOp>,
) -> SignedOp {
    let parents = parent
        .map(|parent| vec![parent.unsigned.operation_id])
        .unwrap_or_default();
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision: if parent.is_some() { 2 } else { 1 },
        profile_parents: OperationCausalParents::new(parents.clone()).unwrap(),
        display_name: BoundedString::new(display_name.to_owned()).unwrap(),
        about: None,
        status: None,
        small_avatar: None,
        banner: None,
        ext: Default::default(),
    };
    account_operation(
        device,
        descriptor,
        manifest_id,
        AccountOperationKind::PROFILE_SET,
        encode_canonical_body(&profile).unwrap(),
        &parents,
        created_at_ms,
    )
}

fn contact_blocked_operation(
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
    peer_account: AccountId,
    created_at_ms: u64,
) -> SignedOp {
    let blocked = AccountContactBlocked {
        version: WireVersion::new(),
        peer_account,
        request_id: None,
        ext: Default::default(),
    };
    account_operation(
        device,
        descriptor,
        manifest_id,
        AccountOperationKind::CONTACT_BLOCKED,
        encode_canonical_body(&blocked).unwrap(),
        &[],
        created_at_ms,
    )
}

fn account_operation(
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
    operation_kind: AccountOperationKind,
    operation_body: Vec<u8>,
    causal_parents: &[OperationId],
    created_at_ms: u64,
) -> SignedOp {
    let payload = AccountOperationPayload {
        version: WireVersion::new(),
        operation_kind,
        causal_parents: OperationCausalParents::new(causal_parents.to_vec()).unwrap(),
        operation_body: AccountOperationBody::new(operation_body).unwrap(),
    };
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap()
}

fn account_core_descriptor(account_id: AccountId) -> AccountDocumentDescriptor {
    AccountDocumentDescriptor::new(
        account_id,
        DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        },
    )
    .unwrap()
}

fn actor(device: &DeviceKeyBundle) -> DocumentActor {
    DocumentActor::new(device.device_id(), device.generation()).unwrap()
}

fn stable_endpoint(
    _account_id: AccountId,
    _device: &DeviceKeyBundle,
    endpoint_byte: u8,
) -> IrohEndpointId {
    IrohEndpointId::from_bytes([endpoint_byte; 32])
}

fn endpoint_id(device: &DeviceKeyBundle) -> IrohEndpointId {
    if device.device_id() == device_id(1) {
        IrohEndpointId::from_bytes([11; 32])
    } else if device.device_id() == device_id(2) {
        IrohEndpointId::from_bytes([12; 32])
    } else if device.device_id() == device_id(3) {
        IrohEndpointId::from_bytes([13; 32])
    } else {
        panic!("unknown fixture device")
    }
}

fn device_id(seed: u8) -> hub_core::ids::DeviceId {
    device(seed).device_id()
}

fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[seed; 32], [seed + 50; 32], [seed + 100; 32]],
            index: 0,
        },
    )
    .unwrap()
}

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
