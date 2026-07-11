#[path = "support/source.rs"]
mod source_support;

use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceRefsV1,
    ids::{AccountId, DeviceId},
};
use hub_crypto::{AccountMnemonic, RootSigningKey};
use hub_store::{GovernanceStoreError, SourceStoreError, Store};
use source_support::LocalSourceAuthor;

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
    let authors = [
        LocalSourceAuthor::with_account(2, account),
        LocalSourceAuthor::with_account(1, account),
    ];
    let foreign_author = LocalSourceAuthor::with_account(9, AccountId::from_bytes([8; 32]));
    let selectors = [authors[0].selector(), authors[1].selector()];
    let foreign = foreign_author.selector();
    let store = Store::open(Some(temp.path())).expect("store");
    for (index, author) in authors.iter().chain([&foreign_author]).enumerate() {
        let operation = author.operation(1, None, (index + 1) as u8);
        store
            .local_sources()
            .append(&operation, None)
            .expect("append");
    }
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    let first = reopened
        .local_sources()
        .list_page(account, None, 1)
        .expect("first page");
    assert_eq!(first.entries.len(), 1);
    let cursor = first.next_selector.expect("continuation");
    let second = reopened
        .local_sources()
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
        reopened
            .local_sources()
            .list_page(account, Some(foreign), 1),
        Err(SourceStoreError::InvalidPageRequest)
    ));
}
