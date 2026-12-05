//! Root/service checks and frozen lookup discriminators stay independent of retired text readers.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_store::mailbox::test_support::{Entropy, Fixture, owner_image, owner_service};
fn friend_code(
    publisher: &ShortCodePublisher,
    secret: ShortCodeSecret,
    account: AccountId,
) -> FriendCode {
    FriendCode::new(
        *PermanentCode::bind(
            &publisher.public_key(),
            &secret,
            CodeSubject::Account(account),
        )
        .fingerprint(),
    )
}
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
    let code = friend_code(&publisher, [19; 16], f.local.account());
    let chunks = seal_permanent(
        &code,
        &[19; 16],
        &publisher,
        &discovery,
        1000,
        &mut Entropy(20),
    )
    .unwrap();
    let opened = open_permanent(f.peer.account(), &code.encode(), &chunks, 1000, |_| {
        Some(owner_service().public_key())
    })
    .unwrap();
    assert_eq!(opened.exact().as_bytes(), verified.exact().as_bytes());
    // The link spelling and a lowercase paste open the same records.
    for spelled in [code.link(), code.encode().to_ascii_lowercase()] {
        assert!(
            open_permanent(f.peer.account(), &spelled, &chunks, 1000, |_| Some(
                owner_service().public_key()
            ))
            .is_ok()
        );
    }
    // Another code's fingerprint names other records; and a code its secret
    // does not make cannot be sealed.
    let other = friend_code(&publisher, [20; 16], f.local.account());
    assert!(
        open_permanent(f.peer.account(), &other.encode(), &chunks, 1000, |_| Some(
            owner_service().public_key()
        ))
        .is_err()
    );
    assert!(
        seal_permanent(
            &code,
            &[20; 16],
            &publisher,
            &discovery,
            1000,
            &mut Entropy(21)
        )
        .is_err()
    );
    assert!(open_permanent(f.peer.account(), &code.encode(), &chunks, 1000, |_| None).is_ok());
}

#[test]
fn a_publisher_seed_cannot_rebind_an_opened_friend_code_to_another_account() {
    let victim = Fixture::new();
    let attacker = Fixture::with_accounts(31, 32, true);
    let survivor = discovery(&attacker);
    assert_ne!(survivor.account_id, victim.local.account());
    let publisher = ShortCodePublisher::from_seed([28; 32].into());
    let secret = [29; 16];
    let code = friend_code(&publisher, secret, victim.local.account());
    let exact = CanonicalBytes::<FriendDiscovery, 2302>::from_value(&survivor).unwrap();
    // The victim's publisher key and secret seal the code, but the ticket is
    // the attacker's own discovery: the code's subject must catch it.
    let chunks = hub_crypto::seal_permanent_ticket(
        &lookup(&code),
        &secret,
        &publisher,
        CodeSubject::Account(victim.local.account()),
        &ShortTicket {
            kind: ShortTicketKind::FriendInvite,
            ticket: exact.as_bytes(),
            label: Some("Victim"),
            expires_at_ms: Some(1000 + hub_crypto::LOOKUP_TICKET_LIFETIME_MS),
            friend_request_work_bits: 0,
        },
        1000,
        &mut Entropy(30),
    )
    .unwrap();
    assert!(
        open_permanent(victim.peer.account(), &code.encode(), &chunks, 1000, |_| {
            Some(owner_service().public_key())
        })
        .is_err(),
        "a code bound to one account cannot open another account's discovery"
    );
}

#[test]
fn retained_lookup_work_metadata_does_not_replace_canonical_discovery_or_root_checks() {
    let f = Fixture::new();
    let value = discovery(&f);
    let exact = CanonicalBytes::<FriendDiscovery, 2302>::from_value(&value).unwrap();
    let publisher = ShortCodePublisher::from_seed([45; 32].into());
    let code = friend_code(&publisher, [46; 16], f.local.account());
    let chunks = hub_crypto::seal_permanent_ticket(
        &lookup(&code),
        &[46; 16],
        &publisher,
        CodeSubject::Account(f.local.account()),
        &ShortTicket {
            kind: ShortTicketKind::FriendInvite,
            ticket: exact.as_bytes(),
            label: Some("unchanged lookup name"),
            expires_at_ms: Some(1000 + hub_crypto::LOOKUP_TICKET_LIFETIME_MS),
            friend_request_work_bits: 9,
        },
        1000,
        &mut Entropy(47),
    )
    .unwrap();
    let verified = open_permanent(f.peer.account(), &code.encode(), &chunks, 1000, |_| {
        Some(owner_service().public_key())
    })
    .unwrap();
    assert_eq!(verified.request_work_bits(), 9);
    assert_eq!(verified.exact().as_bytes(), exact.as_bytes());
    assert!(open_permanent(f.peer.account(), &code.encode(), &chunks, 1000, |_| None).is_ok());
}
#[test]
fn short_friend_lookup_expiry_is_one_day_and_uses_existing_bound_sealing() {
    let f = Fixture::new();
    let discovery = discovery(&f);
    let publisher = ShortCodePublisher::from_seed([21; 32].into());
    let secret = [22; 16];
    let now = 1000;
    let expiry = now + FRIEND_LOOKUP_LIFETIME_MS;
    let code = hub_crypto::ShortCode::bind(
        &publisher.public_key(),
        &secret,
        expiry,
        CodeSubject::Account(f.local.account()),
    )
    .unwrap()
    .records(hub_crypto::short_code_record_day(now))
    .unwrap();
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
