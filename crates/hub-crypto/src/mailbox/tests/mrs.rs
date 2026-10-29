//! Independent allocation-bound MRS vectors retain every purpose and revision input.

use super::*;

#[test]
fn mrs_goldens_cover_revision_and_all_context_families() {
    let secret = MailboxSecret::from_bytes(Zeroizing::new([0x55; 32]));
    let contact = AccountId::from_bytes([0x22; 32]);
    assert_eq!(
        HEXLOWER.encode(
            secret
                .grant_id(
                    store(),
                    hub_core::mailbox::ids::AllocationId::from_bytes([0x44; 32]),
                    contact
                )
                .unwrap()
                .as_bytes()
        ),
        "4c13bb47689fc9b5a84ca43b95c792a9"
    );
    let vectors = [
        (
            secret
                .grant_write_key(store(), contact, 300)
                .unwrap()
                .export_seed(),
            "6ea24a516cf62d293f43505fe835a6b7f2c15e09323c3fd7c8935a036e235bba",
        ),
        (
            secret.copy_key(store(), contact).unwrap(),
            "20e8eca98cbc46d9ae683543cc772da22a473060a7363b59b98055715bd30979",
        ),
        (
            secret.own_copy_key(store()).unwrap(),
            "cd0dc283f97bc61f601995c16ee17958158faf3757c9c39e9e0b65b64bcbd5d2",
        ),
        (
            secret.request_copy_key(300).unwrap(),
            "b4f3dcb3d35f23c1451f4cd39551b4a1f0c267c133761986771101b561abf273",
        ),
        (
            secret.invitation(300).unwrap(),
            "ad61ea5a9c9c252d8a5a5575d250b651bd038ced52a94e8189e2fac92c87c9e6",
        ),
        (
            secret
                .authority_read_key(store(), 300)
                .unwrap()
                .export_seed(),
            "3fa1286f8affa5a18ac7a0bfb42f74268a61ae9945798175531f4416fae31fe5",
        ),
        (
            secret.authority_seal_key(300).unwrap(),
            "7539e3ff19a042dfda0cfaa0e4f91023d2b96b7d2e2429b82bafee4d4ca8f950",
        ),
    ];
    for (actual, expected) in vectors {
        assert_eq!(HEXLOWER.encode(actual.as_ref()), expected);
    }
    assert_eq!(
        HEXLOWER.encode(
            &secret
                .request_entry(
                    store(),
                    hub_core::mailbox::ids::AllocationId::from_bytes([0x44; 32]),
                    300
                )
                .unwrap()
        ),
        "021f800dfcf36fb5c8f9ef8d4f82657a"
    );
    for (actual, expected) in [
        (
            secret.outer_key(store(), 300).unwrap(),
            "05cc70255d3f9477c8b7be7ae98d25abe226b331b642bf526c84cd04a1da288f",
        ),
        (
            secret.request_key(300).unwrap(),
            "654ad0580363b944a52d70d834b48e92de0f59185a50772d8f66ae37608ff7f8",
        ),
    ] {
        let ikm = HEXLOWER
            .decode(expected.as_bytes())
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(
            actual.public_key(),
            MailboxRecipientKey::from_ikm(Zeroizing::new(ikm)).public_key()
        );
    }
    assert_ne!(
        secret
            .grant_write_key(store(), contact, 300)
            .unwrap()
            .public_key(),
        secret
            .grant_write_key(store(), contact, 301)
            .unwrap()
            .public_key()
    );
}
