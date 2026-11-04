//! Root/service checks and frozen lookup discriminators stay independent of retired text readers.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_store::mailbox::test_support::{Entropy, Fixture, owner_image, owner_service};
fn discovery(f: &Fixture) -> FriendDiscovery {
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), owner_image(f, 1, 1, 1), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    own_discovery(&f.store, f.local.account(), "Friend", |_| {
        Some(owner_service().public_key())
    })
    .unwrap()
}
#[test]
fn current_direct_and_permanent_codes_roundtrip_exact_signed_discovery() {
    let f = Fixture::new();
    let discovery = discovery(&f);
    let invite = FriendInvite::new(&discovery).unwrap();
    let verified = parse_invite(f.peer.account(), &invite.encode(), |_| {
        Some(owner_service().public_key())
    })
    .unwrap();
    assert_eq!(verified.exact().as_bytes(), invite.discovery_bytes());
    let publisher = ShortCodePublisher::from_seed([18; 32].into());
    let code = FriendCode::new(publisher.public_key().into_bytes(), [19; 16]);
    let chunks = seal_permanent(&code, &publisher, &discovery, &mut Entropy(20)).unwrap();
    let opened = open_permanent(f.peer.account(), &code.encode(), &chunks, 1000, |_| {
        Some(owner_service().public_key())
    })
    .unwrap();
    assert_eq!(opened.exact().as_bytes(), verified.exact().as_bytes());
    let mut retired = publisher.public_key().into_bytes().to_vec();
    retired.extend_from_slice(&[19; 16]);
    let checksum = blake3::derive_key("hub.permanent-code.v1.checksum", &retired);
    retired.extend(checksum.iter().take(4));
    let retired = format!(
        "yapcode1:{}",
        data_encoding::BASE64URL_NOPAD.encode(&retired)
    );
    assert!(
        open_permanent(f.peer.account(), &retired, &chunks, 1000, |_| Some(
            owner_service().public_key()
        ))
        .is_err()
    );
    assert!(open_permanent(f.peer.account(), &code.encode(), &chunks, 1000, |_| None).is_err());
}

#[test]
fn retained_lookup_work_metadata_does_not_replace_canonical_discovery_or_root_checks() {
    let f = Fixture::new();
    let value = discovery(&f);
    let exact = CanonicalBytes::<FriendDiscovery, 2302>::from_value(&value).unwrap();
    let publisher = ShortCodePublisher::from_seed([45; 32].into());
    let code = FriendCode::new(publisher.public_key().into_bytes(), [46; 16]);
    let chunks = hub_crypto::seal_permanent_ticket(
        &lookup(&code),
        &publisher,
        &ShortTicket {
            kind: ShortTicketKind::FriendInvite,
            ticket: exact.as_bytes(),
            label: Some("unchanged lookup name"),
            expires_at_ms: None,
            friend_request_work_bits: 9,
        },
        &mut Entropy(47),
    )
    .unwrap();
    let verified = open_permanent(f.peer.account(), &code.encode(), &chunks, 1000, |_| {
        Some(owner_service().public_key())
    })
    .unwrap();
    assert_eq!(verified.request_work_bits(), 9);
    assert_eq!(verified.exact().as_bytes(), exact.as_bytes());
    assert!(open_permanent(f.peer.account(), &code.encode(), &chunks, 1000, |_| None).is_err());
}
#[test]
fn short_friend_lookup_expiry_is_one_day_and_uses_existing_bound_sealing() {
    let f = Fixture::new();
    let discovery = discovery(&f);
    let publisher = ShortCodePublisher::from_seed([21; 32].into());
    let secret = [22; 16];
    let now = 1000;
    let expiry = now + FRIEND_LOOKUP_LIFETIME_MS;
    let code = ShortCode::bind(&publisher.public_key(), &secret, expiry).unwrap();
    let chunks = seal_short(
        &code,
        &secret,
        &publisher,
        &discovery,
        now,
        expiry,
        &mut Entropy(23),
    )
    .unwrap();
    assert!(
        open_short(f.peer.account(), &code, &chunks, now, |_| Some(
            owner_service().public_key()
        ))
        .is_ok()
    );
    assert!(
        seal_short(
            &code,
            &secret,
            &publisher,
            &discovery,
            now,
            expiry + 1,
            &mut Entropy(24)
        )
        .is_err()
    );
    assert!(
        open_short(f.peer.account(), &code, &chunks, expiry, |_| Some(
            owner_service().public_key()
        ))
        .is_err()
    );
}
#[test]
fn incomparable_root_access_components_cannot_be_published_as_new_discovery() {
    let f = Fixture::new();
    for image in [owner_image(&f, 3, 3, 1), owner_image(&f, 2, 2, 2)] {
        let prepared = f
            .store
            .mailbox()
            .prepare_control_image(f.local.account(), image, |_| {
                Some(owner_service().public_key())
            })
            .unwrap();
        f.store.mailbox().install_control_image(prepared).unwrap();
    }
    assert!(matches!(
        own_discovery(&f.store, f.local.account(), "Friend", |_| Some(
            owner_service().public_key()
        )),
        Err(CodeError::Repository(
            hub_store::mailbox::MailboxError::PendingAuthority
        ))
    ));
}
