use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    governance::{
        GovernanceRefsV1, OperationIdBodyV1, SignedOpUnsignedV1, SignedOpV1, derive_operation_id,
    },
    ids::{AccountId, DeviceId, DocumentId, ManifestId, OperationId, ScopeId},
    wire::{DeviceOperationKindV1, Ed25519SignatureV1, WireVersionV1},
};
use hub_crypto::{AccountMnemonic, RootSigningKey};
use hub_store::{GovernanceStoreError, SourceSelector, SourceStoreError, Store};

const PHRASE_A: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PHRASE_B: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

fn root(phrase: &str) -> RootSigningKey {
    AccountMnemonic::import(phrase)
        .expect("mnemonic")
        .derive_root_signing_key()
        .expect("root")
}

fn source_operation(
    selector: SourceSelector,
    sequence: u64,
    previous: Option<OperationId>,
    marker: u8,
) -> SignedOpV1 {
    let id_body = OperationIdBodyV1 {
        version: WireVersionV1::new(),
        account_id: selector.account_id,
        scope_id: ScopeId::from_bytes([2; 32]),
        document_id: DocumentId::from_bytes([3; 32]),
        author_device_id: selector.device_id,
        author_device_generation: selector.device_generation,
        author_manifest_id: ManifestId::from_bytes([5; 32]),
        source_seq: sequence,
        previous_operation_id: previous,
        created_at_ms: u64::from(marker),
        carrier_kind: DeviceOperationKindV1::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![marker]).expect("payload"),
    };
    SignedOpV1 {
        version: WireVersionV1::new(),
        unsigned: SignedOpUnsignedV1 {
            version: WireVersionV1::new(),
            operation_id: derive_operation_id(&id_body).expect("operation id"),
            id_body,
        },
        device_signature: Ed25519SignatureV1::from_bytes([marker; 64]),
    }
}

#[test]
fn governance_pages_cover_one_account_in_stable_id_order_after_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root_a = root(PHRASE_A);
    let root_b = root(PHRASE_B);
    let account_a = root_a.account_id();
    let operation_a = root_a
        .revoke_device(
            DeviceId::from_bytes([1; 32]),
            1,
            0,
            None,
            GovernanceRefsV1::new(Vec::new()).expect("parents"),
            0,
        )
        .expect("operation a");
    let operation_b = root_a
        .revoke_device(
            DeviceId::from_bytes([2; 32]),
            1,
            0,
            None,
            GovernanceRefsV1::new(Vec::new()).expect("parents"),
            0,
        )
        .expect("operation b");
    let foreign = root_b
        .revoke_device(
            DeviceId::from_bytes([3; 32]),
            1,
            0,
            None,
            GovernanceRefsV1::new(Vec::new()).expect("parents"),
            0,
        )
        .expect("foreign operation");
    let store = Store::open(Some(temp.path())).expect("store");
    store.governance().append(&operation_a, &[]).expect("a");
    let frontier = store.governance().frontier(account_a).expect("frontier");
    store
        .governance()
        .append(&operation_b, &frontier)
        .expect("b");
    store.governance().append(&foreign, &[]).expect("foreign");
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    let first = reopened
        .governance()
        .load_page(account_a, None, 1)
        .expect("first page");
    assert_eq!(first.operations.len(), 1);
    assert_eq!(first.frontier.len(), 2);
    assert_eq!(
        first.encoded_bytes,
        6 + encode_canonical_body(&first.operations[0])
            .expect("canonical first operation")
            .len()
    );
    let cursor = first.next_operation_id.expect("continuation");
    let second = reopened
        .governance()
        .load_continuation_page(account_a, cursor, &first.frontier, 1)
        .expect("second page");
    assert_eq!(second.operations.len(), 1);
    assert_eq!(second.next_operation_id, None);
    assert_eq!(second.frontier, first.frontier);
    assert_eq!(
        second.encoded_bytes,
        6 + encode_canonical_body(&second.operations[0])
            .expect("canonical second operation")
            .len()
    );
    let mut ids = [
        operation_a.unsigned.governance_op_id,
        operation_b.unsigned.governance_op_id,
    ];
    ids.sort_unstable();
    assert_eq!(first.frontier, ids);
    assert_eq!(
        [
            first.operations[0].unsigned.governance_op_id,
            second.operations[0].unsigned.governance_op_id
        ],
        [ids[0], ids[1]]
    );
    assert!(matches!(
        reopened.governance().load_page(account_a, None, 0),
        Err(GovernanceStoreError::InvalidPageRequest)
    ));
}

#[test]
fn source_catalog_pages_cover_all_account_selectors_after_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let account = AccountId::from_bytes([7; 32]);
    let selectors = [
        SourceSelector {
            account_id: account,
            device_id: DeviceId::from_bytes([2; 32]),
            device_generation: 1,
        },
        SourceSelector {
            account_id: account,
            device_id: DeviceId::from_bytes([1; 32]),
            device_generation: 2,
        },
    ];
    let foreign = SourceSelector {
        account_id: AccountId::from_bytes([8; 32]),
        device_id: DeviceId::from_bytes([0; 32]),
        device_generation: 1,
    };
    let store = Store::open(Some(temp.path())).expect("store");
    for (index, selector) in selectors.into_iter().chain([foreign]).enumerate() {
        let operation = source_operation(selector, 1, None, (index + 1) as u8);
        store.sources().append(&operation, None).expect("append");
    }
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    let first = reopened
        .sources()
        .list_page(account, None, 1)
        .expect("first page");
    assert_eq!(first.entries.len(), 1);
    let cursor = first.next_selector.expect("continuation");
    let second = reopened
        .sources()
        .list_page(account, Some(cursor), 1)
        .expect("second page");
    assert_eq!(second.entries.len(), 1);
    assert_eq!(second.next_selector, None);
    let mut expected = selectors;
    expected.sort_unstable();
    assert_eq!(
        [first.entries[0].selector, second.entries[0].selector],
        expected
    );
    assert!(matches!(
        reopened.sources().list_page(account, Some(foreign), 1),
        Err(SourceStoreError::InvalidPageRequest)
    ));
}
