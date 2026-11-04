//! Current discovery-code framing, tamper detection and forward-field vectors.
//!
//! Signatures are deterministic fixture bytes; these tests prove byte retention,
//! while cryptographic authority verification remains in hub-crypto.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{UnknownPart, encode_canonical_body},
    ids::AccountId,
    mailbox::{
        authority::{AuthorityLocator, AuthorityRoute},
        ids::{GrantId, StoreId},
        request::{RequestBootstrap, RequestEntry},
        service::StoreIntroduction,
    },
    wire::Ed25519Signature,
};

#[test]
fn debug_redacts_discovery_and_invitation_material() {
    let invite = FriendInvite::new(&discovery()).unwrap();
    assert_eq!(format!("{invite:?}"), "FriendInvite([REDACTED])");
}

fn discovery() -> FriendDiscovery {
    let store_id = StoreId::from_bytes([2; 16]);
    let store = StoreIntroduction {
        store_id,
        endpoint: [3; 32],
        service_key: [4; 32],
        relay_hint: BoundedBytes::new(Vec::new()).unwrap(),
        expires_at: 100,
        signature: Ed25519Signature::from_bytes([5; 64]),
        ext: Default::default(),
    };
    let authority_route = AuthorityRoute {
        store: CanonicalBytes::from_value(&store).unwrap(),
        record_id: [0; 32],
        read_grant: GrantId::from_bytes([6; 16]),
        read_seed: [7; 32],
        ext: Default::default(),
    };
    let authority = AuthorityLocator {
        manifest_id: [0; 32],
        revision: 0,
        plaintext_hash: [0; 32],
        seal_key: [8; 32],
        routes: BoundedVec::new(vec![CanonicalBytes::from_value(&authority_route).unwrap()])
            .unwrap(),
        ext: Default::default(),
    };
    let entry = RequestEntry {
        store_id,
        entry_id: [9; 16],
        ext: Default::default(),
    };
    let bootstrap = RequestBootstrap {
        epoch: 1,
        request_key: [10; 32],
        copy_key: [11; 32],
        entries: BoundedVec::new(vec![CanonicalBytes::from_value(&entry).unwrap()]).unwrap(),
        invitation_token: [12; 32],
        authority_access_hash: [13; 32],
        root_signature: Ed25519Signature::from_bytes([14; 64]),
        ext: Default::default(),
    };
    FriendDiscovery {
        account_id: AccountId::from_bytes([1; 32]),
        name: BoundedBytes::new(b"Ada".to_vec()).unwrap(),
        ext: crate::mailbox::request::FriendDiscoveryExtensions {
            mailbox: Some(crate::mailbox::request::MailboxDiscovery {
                bootstrap: CanonicalBytes::from_value(&bootstrap).unwrap(),
                authority: CanonicalBytes::from_value(&authority).unwrap(),
                ext: Default::default(),
            }),
            ..Default::default()
        },
    }
}

fn text_for_payload(payload: &[u8]) -> String {
    let mut binary = vec![1];
    binary.extend_from_slice(payload);
    binary.extend_from_slice(&checksum(&binary));
    format!("{FRIEND_INVITE_PREFIX}{}", BASE64URL_NOPAD.encode(&binary))
}

#[test]
fn current_discovery_roundtrips_and_preserves_nested_signature_bytes() {
    let mut discovery = discovery();
    let mut bootstrap = discovery.mailbox().unwrap().bootstrap.decode().unwrap();
    bootstrap.ext.unknown.push(2, vec![15; 32]);
    discovery.ext.mailbox.as_mut().unwrap().bootstrap =
        CanonicalBytes::from_value(&bootstrap).unwrap();
    discovery.ext.unknown.push(4, vec![16; 32]);
    let invite = FriendInvite::new(&discovery).unwrap();
    let text = invite.encode();
    assert!(text.starts_with("hubfriend1:"));
    let decoded = FriendInvite::parse(&text).unwrap();
    assert!(decoded == invite);
    assert_eq!(
        decoded.discovery_bytes(),
        encode_canonical_body(&discovery).unwrap()
    );
    assert_eq!(decoded.encode(), text);
    let result = decoded.discovery().unwrap();
    assert_eq!(
        result.mailbox().unwrap().bootstrap.as_bytes(),
        discovery.mailbox().unwrap().bootstrap.as_bytes()
    );
    assert_eq!(
        result
            .mailbox()
            .unwrap()
            .bootstrap
            .decode()
            .unwrap()
            .root_signature,
        bootstrap.root_signature
    );
    assert_eq!(result.ext, discovery.ext);
}

#[test]
fn checksum_domain_retains_its_independent_known_value() {
    // Generated independently using Python blake3's derive_key_context mode.
    assert_eq!(checksum(&[1, 2, 3, 4]), [0xce, 0xf0, 0xf8, 0xfe]);
}

#[test]
fn tampered_discovery_and_nonstandard_text_are_rejected() {
    let invite = FriendInvite::new(&discovery()).unwrap();
    let text = invite.encode();
    let body = text.strip_prefix(FRIEND_INVITE_PREFIX).unwrap();
    let mut binary = BASE64URL_NOPAD.decode(body.as_bytes()).unwrap();
    binary[1] ^= 1;
    let tampered = format!("{FRIEND_INVITE_PREFIX}{}", BASE64URL_NOPAD.encode(&binary));
    assert!(matches!(
        FriendInvite::parse(&tampered),
        Err(FriendInviteError::ChecksumMismatch)
    ));
    assert!(matches!(
        FriendInvite::parse(&text.replace("hubfriend1:", "hubfriend2:")),
        Err(FriendInviteError::InvalidPrefix)
    ));
    assert!(matches!(
        FriendInvite::parse(&(text + "=")),
        Err(FriendInviteError::InvalidEncoding)
    ));
    assert!(matches!(
        FriendInvite::parse("hubfriend1:ş"),
        Err(FriendInviteError::NonAscii)
    ));
    binary[0] = 2;
    let family = format!("{FRIEND_INVITE_PREFIX}{}", BASE64URL_NOPAD.encode(&binary));
    assert!(matches!(
        FriendInvite::parse(&family),
        Err(FriendInviteError::UnsupportedFamily(2))
    ));
}

#[test]
fn critical_current_family_data_remains_typed_unknown() {
    let mut future = discovery();
    future.ext.unknown.push(5, vec![17; 32]);
    let raw = encode_canonical_body(&future).unwrap();
    let text = text_for_payload(&raw);
    assert!(matches!(
        FriendInvite::parse(&text),
        Err(FriendInviteError::Canonical(CanonicalWireError::Unknown(
            UnknownPart::CriticalField(5)
        )))
    ));
    assert!(matches!(
        FriendInvite::new(&future),
        Err(FriendInviteError::Canonical(CanonicalWireError::Unknown(
            UnknownPart::CriticalField(5)
        )))
    ));
}

#[test]
fn malformed_payload_with_a_valid_checksum_is_a_canonical_error() {
    let valid = encode_canonical_body(&discovery()).unwrap();
    let text = text_for_payload(&valid[..valid.len() / 2]);
    assert!(
        matches!(FriendInvite::parse(&text), Err(FriendInviteError::Canonical(error))
        if !matches!(error, CanonicalWireError::Unknown(_)))
    );
}

#[test]
fn full_payload_reservation_is_independent_of_the_old_qr_limit() {
    assert_eq!(FRIEND_INVITE_PAYLOAD_BYTES, 2302);
    let excessive = text_for_payload(&vec![0; FRIEND_INVITE_PAYLOAD_BYTES + 1]);
    assert!(matches!(
        FriendInvite::parse(&excessive),
        Err(FriendInviteError::InputTooLong)
    ));
    let long = "x".repeat(FRIEND_INVITE_VISIBLE_CHARS + 1);
    assert!(matches!(
        FriendInvite::parse(&long),
        Err(FriendInviteError::InputTooLong)
    ));
}

#[test]
fn maximum_latest_discovery_above_two_kib_roundtrips() {
    let mut value = discovery();
    value.name = BoundedBytes::new(vec![b'x'; 128]).unwrap();
    value.ext.unknown.push(2, vec![1; 61]);
    let mut bootstrap = value.mailbox().unwrap().bootstrap.decode().unwrap();
    bootstrap.epoch = u32::MAX;
    bootstrap.ext.unknown.push(2, vec![2; 61]);
    bootstrap.entries = BoundedVec::new(
        (2..=3)
            .map(|store| {
                let mut entry = RequestEntry {
                    store_id: StoreId::from_bytes([store; 16]),
                    entry_id: [store; 16],
                    ext: Default::default(),
                };
                entry.ext.unknown.push(2, vec![3; 61]);
                CanonicalBytes::from_value(&entry).unwrap()
            })
            .collect(),
    )
    .unwrap();
    value.ext.mailbox.as_mut().unwrap().bootstrap = CanonicalBytes::from_value(&bootstrap).unwrap();
    let mut authority = value.mailbox().unwrap().authority.decode().unwrap();
    authority.ext.unknown.push(2, vec![4; 61]);
    authority.routes = BoundedVec::new(
        (2..=3)
            .map(|store| {
                let mut introduction = StoreIntroduction {
                    store_id: StoreId::from_bytes([store; 16]),
                    endpoint: [3; 32],
                    service_key: [4; 32],
                    relay_hint: BoundedBytes::new(vec![b'x'; 256]).unwrap(),
                    expires_at: u64::MAX,
                    signature: Ed25519Signature::from_bytes([5; 64]),
                    ext: Default::default(),
                };
                introduction.ext.unknown.push(2, vec![5; 61]);
                let mut route = AuthorityRoute {
                    store: CanonicalBytes::from_value(&introduction).unwrap(),
                    record_id: [0; 32],
                    read_grant: GrantId::from_bytes([6; 16]),
                    read_seed: [7; 32],
                    ext: Default::default(),
                };
                route.ext.unknown.push(2, vec![6; 61]);
                CanonicalBytes::from_value(&route).unwrap()
            })
            .collect(),
    )
    .unwrap();
    value.ext.mailbox.as_mut().unwrap().authority = CanonicalBytes::from_value(&authority).unwrap();
    let invite = FriendInvite::new(&value).unwrap();
    assert_eq!(invite.discovery_bytes().len(), 2101);
    assert!(invite.discovery_bytes().len() > 2048);
    assert!(FriendInvite::parse(&invite.encode()).unwrap() == invite);
}
