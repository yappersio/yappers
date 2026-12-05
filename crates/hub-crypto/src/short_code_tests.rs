use super::*;
use crate::EntropyError;

const NOW_MS: u64 = 1_800_000_000_000;
const HOUR_MS: u64 = 60 * 60 * 1_000;
const SUBJECT: CodeSubject = CodeSubject::Account(AccountId::from_bytes([0x5a; 32]));

struct Fixed(u8);

impl EntropySource for Fixed {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        Ok(())
    }
}

/// A publisher, a secret and the short code they make for a ticket
/// expiring at `expires_at_ms`.
fn bound(seed: u8, expires_at_ms: u64) -> (ShortCodePublisher, ShortCodeSecret, ShortCode) {
    let publisher = ShortCodePublisher::generate(&mut Fixed(seed)).unwrap();
    let secret = generate_code_secret(&mut Fixed(seed.wrapping_add(1))).unwrap();
    let code = ShortCode::bind(&publisher.public_key(), &secret, expires_at_ms, SUBJECT).unwrap();
    (publisher, secret, code)
}

/// `code`'s record keys for the day of [`NOW_MS`].
fn day_keys(code: &ShortCode) -> ShortCodeRecords {
    code.records(short_code_record_day(NOW_MS)).unwrap()
}

fn ticket(kind: ShortTicketKind, bytes: &[u8], expires_at_ms: Option<u64>) -> ShortTicket<'_> {
    ShortTicket {
        kind,
        ticket: bytes,
        label: None,
        expires_at_ms,
        friend_request_work_bits: 0,
    }
}

/// The short code's memory-hard vectors, printed from the implementation:
/// the root, record 7's signing seed and the seal key for `4XH2K-9MQ7R` on
/// record day 20,833 (the day of [`NOW_MS`]).
#[test]
fn a_short_code_derives_its_record_keys_through_argon2id() {
    let code = ShortCode::parse("4XH2K-9MQ7R")
        .unwrap()
        .records(20_833)
        .unwrap();
    assert_eq!(
        data_encoding::HEXLOWER.encode(&code.record_root[..]),
        "d1fff76a873565033e795db1178081076d3f0d1fcb46a5584e76c1c118ad9910"
    );
    assert_eq!(
        data_encoding::HEXLOWER.encode(&code.record_seed(7)[..]),
        "ae52258f56fc81e361127f268deddf1396767348d89d772b4b45cdef3d8d23cb"
    );
    assert_eq!(
        data_encoding::HEXLOWER.encode(&code.seal_key()[..]),
        "3b21fd5d3f1f28443efe8fdac50a9071406d1fa327bedbf41c294da101fbd7d6"
    );
}

/// REL-19, RT-10: a code's record root is salted with its record day, so one
/// day's dictionary of roots opens no record of another day; a ticket is
/// published under every day from the day before its publish through its
/// expiry's day, so a resolver on any of them finds it with one root.
#[test]
fn a_short_code_has_other_record_keys_on_every_day() {
    let code = ShortCode::parse("4XH2K-9MQ7R").unwrap();
    let today = short_code_record_day(NOW_MS);
    let (first, second) = (
        code.records(today).unwrap(),
        code.records(today + 1).unwrap(),
    );
    assert_ne!(*first.record_seed(0), *second.record_seed(0));
    assert_ne!(*first.seal_key(), *second.seal_key());
    assert_eq!(first.day(), today);
    assert_eq!(
        short_code_publish_days(NOW_MS, NOW_MS + 24 * HOUR_MS),
        today - 1..=short_code_record_day(NOW_MS + 24 * HOUR_MS)
    );
    let week = NOW_MS + LOOKUP_TICKET_LIFETIME_MS + LOOKUP_TICKET_CLOCK_TOLERANCE_MS;
    let days = short_code_publish_days(NOW_MS, week);
    assert!(days.clone().count() <= SHORT_CODE_MAX_PUBLISH_DAYS as usize);
    assert_eq!(*days.end(), short_code_record_day(week));
    let (publisher, secret, code) = bound(9, NOW_MS + HOUR_MS);
    let sealed = ticket(
        ShortTicketKind::FriendInvite,
        b"invite",
        Some(NOW_MS + HOUR_MS),
    );
    let chunks = seal_short_ticket(
        &code.records(today).unwrap(),
        &secret,
        &publisher,
        SUBJECT,
        &sealed,
        &mut Fixed(3),
    )
    .unwrap();
    assert!(open_short_ticket(&code.records(today).unwrap(), &chunks, NOW_MS).is_ok());
    assert_eq!(
        open_short_ticket(&code.records(today + 1).unwrap(), &chunks, NOW_MS),
        Err(ShortCodeError::Unreadable),
        "another day's keys open nothing"
    );
}

#[test]
fn parsing_normalizes_as_crockford_reads() {
    let code = ShortCode::parse("4xh2k-9mq7r").unwrap();
    assert_eq!(code.as_str(), "4XH2K9MQ7R");
    assert_eq!(code.display(), "4XH2K-9MQ7R");
    assert_eq!(ShortCode::parse(" 4XH2K 9MQ7R ").unwrap(), code);
    assert_eq!(
        ShortCode::parse("il0o-abcdef").unwrap().as_str(),
        "1100ABCDEF"
    );
    for bad in [
        "",
        "7K2P-9QXM",
        "4XH2K9MQ7",
        "4XH2K9MQ7RA",
        "4XH2K9MQ7U",
        "4XH2K_9MQ7R",
    ] {
        assert_eq!(
            ShortCode::parse(bad),
            Err(ShortCodeError::Malformed),
            "{bad}"
        );
    }
    assert_eq!(
        ShortCode::parse(&"-".repeat(SHORT_CODE_MAX_INPUT_CHARS + 1)),
        Err(ShortCodeError::Malformed)
    );
}

/// PM-3: the syntax check and the parse answer without the memory-hard
/// record root, and a day's root is kept for the next ask of the same text and
/// day; another day or text pays once more. The codes are this test's own, so tests parsing other
/// codes in parallel do not move its counts.
#[test]
fn code_syntax_checks_without_the_record_root_and_parses_are_cached() {
    const CODE: &str = "7M3QD-K8VNT";
    const OTHER: &str = "7M3QD-K8VNW";
    forget_record_root_for_test(CODE);
    forget_record_root_for_test(OTHER);
    let before = record_root_computations_for_test(CODE);
    let other_before = record_root_computations_for_test(OTHER);
    assert!(ShortCode::is_code_text(CODE));
    assert!(ShortCode::is_code_text(" 7m3qd k8vnt "));
    for bad in ["", "7K2P-9QXM", "4XH2K9MQ7U", "4XH2K_9MQ7R"] {
        assert!(!ShortCode::is_code_text(bad), "{bad}");
    }
    let first = ShortCode::parse(CODE).unwrap();
    assert_eq!(
        record_root_computations_for_test(CODE),
        before,
        "the syntax check and the parse compute no record root"
    );
    first.records(7).unwrap();
    assert_eq!(record_root_computations_for_test(CODE), before + 1);
    ShortCode::parse("7m3qd k8vnt").unwrap().records(7).unwrap();
    assert_eq!(
        record_root_computations_for_test(CODE),
        before + 1,
        "the same normalized text and day reuse their root"
    );
    first.records(8).unwrap();
    assert_eq!(record_root_computations_for_test(CODE), before + 2);
    ShortCode::parse(OTHER).unwrap().records(7).unwrap();
    assert_eq!(record_root_computations_for_test(OTHER), other_before + 1);
}

/// The code is the publisher key's fingerprint: the same key, secret and
/// expiry day always make it, and it parses back; another key, secret or
/// day makes another code.
#[test]
fn a_code_binds_its_publisher_secret_and_expiry_day() {
    let expires = NOW_MS + 24 * HOUR_MS;
    let (publisher, secret, code) = bound(3, expires);
    assert_eq!(ShortCode::parse(&code.display()).unwrap(), code);
    assert_eq!(
        ShortCode::bind(&publisher.public_key(), &secret, expires, SUBJECT).unwrap(),
        code
    );
    let same_day = expires - expires % DAY_MS;
    assert_eq!(
        ShortCode::bind(&publisher.public_key(), &secret, same_day, SUBJECT).unwrap(),
        code
    );
    let (other, _, _) = bound(9, expires);
    assert_ne!(
        ShortCode::bind(&other.public_key(), &secret, expires, SUBJECT).unwrap(),
        code
    );
    assert_ne!(
        ShortCode::bind(&publisher.public_key(), &[0x77; 16], expires, SUBJECT).unwrap(),
        code
    );
    assert_ne!(
        ShortCode::bind(&publisher.public_key(), &secret, expires + DAY_MS, SUBJECT).unwrap(),
        code
    );
    assert!(!format!("{code:?}").contains(code.as_str()));
}

/// The HIGH finding's root: the subject is part of the code's fingerprint, so
/// the same publisher seed and secret cannot make the code stand for another
/// account or Space, and sealing checks the subject against the code.
#[test]
fn a_code_binds_its_subject_and_refuses_a_rebind() {
    let publisher = ShortCodePublisher::generate(&mut Fixed(0x31)).unwrap();
    let secret = generate_code_secret(&mut Fixed(0x32)).unwrap();
    let expires = NOW_MS + 24 * HOUR_MS;
    let victim = AccountId::from_bytes([0x41; 32]);
    let attacker = AccountId::from_bytes([0x42; 32]);
    let room = RoomId::from_bytes([0x43; 32]);
    let code = ShortCode::bind(
        &publisher.public_key(),
        &secret,
        expires,
        CodeSubject::Account(victim),
    )
    .unwrap();
    assert_ne!(
        ShortCode::bind(
            &publisher.public_key(),
            &secret,
            expires,
            CodeSubject::Account(attacker),
        )
        .unwrap(),
        code
    );
    let sealed = ShortTicket {
        kind: ShortTicketKind::FriendInvite,
        ticket: b"invite",
        label: None,
        expires_at_ms: Some(expires),
        friend_request_work_bits: 0,
    };
    assert_eq!(
        seal_short_ticket(
            &day_keys(&code),
            &secret,
            &publisher,
            CodeSubject::Account(attacker),
            &sealed,
            &mut Fixed(0x33),
        ),
        Err(ShortCodeError::Unbound)
    );
    let chunks = seal_short_ticket(
        &day_keys(&code),
        &secret,
        &publisher,
        CodeSubject::Account(victim),
        &sealed,
        &mut Fixed(0x34),
    )
    .unwrap();
    assert_eq!(
        open_short_ticket(&day_keys(&code), &chunks, NOW_MS)
            .unwrap()
            .subject,
        CodeSubject::Account(victim)
    );

    let permanent = PermanentCode::bind(&publisher.public_key(), &secret, CodeSubject::Room(room));
    assert_ne!(
        PermanentCode::bind(
            &publisher.public_key(),
            &secret,
            CodeSubject::Account(victim),
        ),
        permanent
    );
    let lookup = ShortTicket {
        kind: ShortTicketKind::SpaceJoin,
        ticket: b"link",
        label: None,
        expires_at_ms: Some(expires),
        friend_request_work_bits: 0,
    };
    assert_eq!(
        seal_permanent_ticket(
            &permanent,
            &secret,
            &publisher,
            CodeSubject::Account(victim),
            &lookup,
            NOW_MS,
            &mut Fixed(0x35),
        ),
        Err(ShortCodeError::Unbound)
    );
    let chunks = seal_permanent_ticket(
        &permanent,
        &secret,
        &publisher,
        CodeSubject::Room(room),
        &lookup,
        NOW_MS,
        &mut Fixed(0x36),
    )
    .unwrap();
    assert_eq!(
        open_permanent_ticket(&permanent, &chunks, NOW_MS)
            .unwrap()
            .subject,
        CodeSubject::Room(room)
    );
}

#[test]
fn a_short_ticket_opens_with_its_label_until_it_expires() {
    let expires = NOW_MS + 24 * HOUR_MS;
    let (publisher, secret, code) = bound(5, expires);
    let sealed = ShortTicket {
        label: Some("Ayla"),
        friend_request_work_bits: 12,
        ..ticket(
            ShortTicketKind::FriendInvite,
            b"friend-invite",
            Some(expires),
        )
    };
    let chunks = seal_short_ticket(
        &day_keys(&code),
        &secret,
        &publisher,
        SUBJECT,
        &sealed,
        &mut Fixed(7),
    )
    .unwrap();
    assert_eq!(chunks.len(), 1);
    assert_eq!(
        open_short_ticket(&day_keys(&code), &chunks, NOW_MS).unwrap(),
        OpenedShortTicket {
            kind: ShortTicketKind::FriendInvite,
            ticket: b"friend-invite".to_vec(),
            subject: SUBJECT,
            label: Some("Ayla".to_owned()),
            expires_at_ms: Some(expires),
            friend_request_work_bits: 12,
        }
    );
    assert_eq!(
        open_short_ticket(&day_keys(&code), &chunks, expires),
        Err(ShortCodeError::Expired)
    );
    assert!(open_short_ticket(&day_keys(&code), &chunks, expires - 1).is_ok());
}

/// R-FRIEND-1 / P-CR01: whoever knows a code can derive its record keys and
/// its seal key, so they can seal a ticket of their own under it. Signed by
/// their key, it does not open as the code's ticket, whatever secret they
/// pick; nor does the owner's own signed body with one field changed.
#[test]
fn a_ticket_sealed_under_a_known_code_by_another_key_is_refused() {
    let expires = NOW_MS + 24 * HOUR_MS;
    let (_, secret, code) = bound(11, expires);
    let attacker = ShortCodePublisher::generate(&mut Fixed(0x41)).unwrap();
    for attacker_secret in [secret, [0x42; 16]] {
        assert_eq!(
            seal_short_ticket(
                &day_keys(&code),
                &attacker_secret,
                &attacker,
                SUBJECT,
                &ticket(ShortTicketKind::SpaceJoin, b"attacker-space", Some(expires)),
                &mut Fixed(1),
            ),
            Err(ShortCodeError::Unbound)
        );
    }
}

/// A short code never stands for a ticket without an expiry, nor for one
/// that would outlive the longest lifetime as its resolver sees it.
#[test]
fn a_short_code_always_expires_and_never_too_late() {
    let far = NOW_MS + SHORT_CODE_MAX_LIFETIME_MS + ALLOWED_CLOCK_SKEW_MS + DAY_MS;
    let (publisher, secret, code) = bound(13, far);
    assert_eq!(
        seal_short_ticket(
            &day_keys(&code),
            &secret,
            &publisher,
            SUBJECT,
            &ticket(ShortTicketKind::SpaceJoin, b"link", None),
            &mut Fixed(1),
        ),
        Err(ShortCodeError::Malformed)
    );
    let chunks = seal_short_ticket(
        &day_keys(&code),
        &secret,
        &publisher,
        SUBJECT,
        &ticket(ShortTicketKind::SpaceJoin, b"link", Some(far)),
        &mut Fixed(1),
    )
    .unwrap();
    assert_eq!(
        open_short_ticket(&day_keys(&code), &chunks, NOW_MS),
        Err(ShortCodeError::Unbound)
    );
    assert!(open_short_ticket(&day_keys(&code), &chunks, far - SHORT_CODE_MAX_LIFETIME_MS).is_ok());
}

#[test]
fn a_long_ticket_spans_chunks_that_must_all_fit_together() {
    let expires = NOW_MS + 24 * HOUR_MS;
    let (publisher, secret, code) = bound(17, expires);
    let bytes: Vec<u8> = (0..2_000_u32).map(|index| index as u8).collect();
    let chunks = seal_short_ticket(
        &day_keys(&code),
        &secret,
        &publisher,
        SUBJECT,
        &ticket(ShortTicketKind::FriendInvite, &bytes, Some(expires)),
        &mut Fixed(3),
    )
    .unwrap();
    assert_eq!(chunks.len(), 4);
    assert!(
        chunks
            .iter()
            .all(|chunk| chunk.len() <= SHORT_CODE_CHUNK_BYTES)
    );
    assert_eq!(short_ticket_chunk_count(&chunks[0]), Ok(4));
    assert_eq!(
        open_short_ticket(&day_keys(&code), &chunks, NOW_MS)
            .unwrap()
            .ticket,
        bytes
    );

    let mut swapped = chunks.clone();
    swapped.swap(1, 2);
    assert_eq!(
        open_short_ticket(&day_keys(&code), &swapped, NOW_MS),
        Err(ShortCodeError::Unreadable)
    );
    assert_eq!(
        open_short_ticket(&day_keys(&code), &chunks[..3], NOW_MS),
        Err(ShortCodeError::Unreadable)
    );
    let mut tampered = chunks.clone();
    tampered[2][100] ^= 1;
    assert_eq!(
        open_short_ticket(&day_keys(&code), &tampered, NOW_MS),
        Err(ShortCodeError::Unreadable)
    );
    let other = ShortCode::parse("4XH2K-9MQ7R").unwrap();
    assert_eq!(
        open_short_ticket(&day_keys(&other), &chunks, NOW_MS),
        Err(ShortCodeError::Unreadable)
    );
}

#[test]
fn oversize_tickets_and_bad_labels_are_refused() {
    let expires = NOW_MS + 24 * HOUR_MS;
    let (publisher, secret, code) = bound(19, expires);
    let oversize = vec![0_u8; SHORT_CODE_MAX_TICKET_BYTES + 1];
    assert_eq!(
        seal_short_ticket(
            &day_keys(&code),
            &secret,
            &publisher,
            SUBJECT,
            &ticket(ShortTicketKind::SpaceJoin, &oversize, Some(expires)),
            &mut Fixed(1),
        ),
        Err(ShortCodeError::TooLarge)
    );
    let largest = vec![0_u8; SHORT_CODE_MAX_TICKET_BYTES];
    let longest_label = "n".repeat(SHORT_CODE_LABEL_BYTES);
    let chunks = seal_short_ticket(
        &day_keys(&code),
        &secret,
        &publisher,
        SUBJECT,
        &ShortTicket {
            label: Some(longest_label.as_str()),
            ..ticket(ShortTicketKind::SpaceJoin, &largest, Some(expires))
        },
        &mut Fixed(1),
    )
    .unwrap();
    assert_eq!(chunks.len(), SHORT_CODE_MAX_CHUNKS);
    assert!(open_short_ticket(&day_keys(&code), &chunks, NOW_MS).is_ok());
    let too_long = "n".repeat(SHORT_CODE_LABEL_BYTES + 1);
    for label in [too_long.as_str(), "line\nbreak"] {
        assert_eq!(
            seal_short_ticket(
                &day_keys(&code),
                &secret,
                &publisher,
                SUBJECT,
                &ShortTicket {
                    label: Some(label),
                    ..ticket(ShortTicketKind::SpaceJoin, b"link", Some(expires))
                },
                &mut Fixed(1),
            ),
            Err(ShortCodeError::Malformed)
        );
    }
    assert_eq!(
        short_ticket_chunk_count(&[0]),
        Err(ShortCodeError::Unreadable)
    );
    assert_eq!(
        short_ticket_chunk_count(&[9]),
        Err(ShortCodeError::Unreadable)
    );
}

/// The lookup code round trip: its text parses back to itself in any case
/// and in its link spelling, its ticket expires, and it opens only a ticket
/// whose embedded key and secret make the code.
#[test]
fn a_lookup_code_round_trips_and_opens_only_its_publishers_ticket() {
    let publisher = ShortCodePublisher::generate(&mut Fixed(23)).unwrap();
    let secret = generate_code_secret(&mut Fixed(24)).unwrap();
    let code = PermanentCode::bind(&publisher.public_key(), &secret, SUBJECT);
    let text = code.encode();
    assert!(text.starts_with(PERMANENT_CODE_PREFIX));
    assert_eq!(text.len(), hub_core::friend_code::PERMANENT_CODE_TEXT_BYTES);
    assert_eq!(PermanentCode::parse(&text).unwrap(), code);
    assert_eq!(PermanentCode::parse(&format!("  {text}\n")).unwrap(), code);
    assert_eq!(
        PermanentCode::parse(&text.to_ascii_lowercase()).unwrap(),
        code
    );
    let body = &text[PERMANENT_CODE_PREFIX.len()..];
    assert_eq!(
        PermanentCode::parse(&format!("{PERMANENT_CODE_LINK_PREFIX}{body}")).unwrap(),
        code
    );
    assert!(!format!("{code:?}").contains(body));

    let expiry = NOW_MS + LOOKUP_TICKET_LIFETIME_MS;
    let sealed = ShortTicket {
        label: Some("Ayla"),
        ..ticket(
            ShortTicketKind::FriendInvite,
            b"friend-invite",
            Some(expiry),
        )
    };
    let chunks = seal_permanent_ticket(
        &code,
        &secret,
        &publisher,
        SUBJECT,
        &sealed,
        NOW_MS,
        &mut Fixed(2),
    )
    .unwrap();
    let opened = open_permanent_ticket(&code, &chunks, NOW_MS).unwrap();
    assert_eq!(opened.ticket, b"friend-invite");
    assert_eq!(opened.label.as_deref(), Some("Ayla"));
    assert_eq!(opened.expires_at_ms, Some(expiry));

    // Another key, or another secret, cannot seal under the code.
    let attacker = ShortCodePublisher::generate(&mut Fixed(0x51)).unwrap();
    assert_eq!(
        seal_permanent_ticket(
            &code,
            &secret,
            &attacker,
            SUBJECT,
            &sealed,
            NOW_MS,
            &mut Fixed(2)
        ),
        Err(ShortCodeError::Unbound)
    );
    assert_eq!(
        seal_permanent_ticket(
            &code,
            &[0x52; 16],
            &publisher,
            SUBJECT,
            &sealed,
            NOW_MS,
            &mut Fixed(2)
        ),
        Err(ShortCodeError::Unbound)
    );
    // A record sealed under another code's fingerprint does not open.
    let other = PermanentCode::bind(&attacker.public_key(), &secret, SUBJECT);
    assert_eq!(
        open_permanent_ticket(&other, &chunks, NOW_MS),
        Err(ShortCodeError::Unreadable)
    );
    // A short code's sealed ticket never opens as a lookup one.
    let short = ShortCode::bind(&publisher.public_key(), &secret, 5, SUBJECT).unwrap();
    let short_chunks = seal_short_ticket(
        &day_keys(&short),
        &secret,
        &publisher,
        SUBJECT,
        &ticket(sealed.kind, b"x", Some(5)),
        &mut Fixed(2),
    )
    .unwrap();
    assert_eq!(
        open_permanent_ticket(&code, &short_chunks, NOW_MS),
        Err(ShortCodeError::Unreadable)
    );
    assert_eq!(
        open_permanent_ticket(&code, &chunks, expiry),
        Err(ShortCodeError::Expired)
    );
}

/// M2: the replay bound is the verifier's. A lookup ticket must carry an
/// expiry no later than the lifetime and the allowed clock skew past the
/// resolver's clock; a publisher may seal no further ahead than the lifetime.
/// A publisher clock behind or ahead within the skew still opens.
#[test]
fn a_lookup_ticket_must_expire_within_the_lifetime_and_skew() {
    let publisher = ShortCodePublisher::generate(&mut Fixed(71)).unwrap();
    let secret = [0x72; 16];
    let code = PermanentCode::bind(&publisher.public_key(), &secret, SUBJECT);
    let invite = |expiry| ticket(ShortTicketKind::FriendInvite, b"invite", expiry);
    // The publisher refuses no expiry, an expiry in its past and a far one.
    for expiry in [
        None,
        Some(NOW_MS),
        Some(NOW_MS + LOOKUP_TICKET_LIFETIME_MS + 1),
    ] {
        assert_eq!(
            seal_permanent_ticket(
                &code,
                &secret,
                &publisher,
                SUBJECT,
                &invite(expiry),
                NOW_MS,
                &mut Fixed(2)
            ),
            Err(ShortCodeError::Malformed)
        );
    }
    // A ticket sealed without the check (no expiry, a far-future one) does
    // not open.
    for expiry in [None, Some(NOW_MS + 365 * DAY_MS)] {
        let chunks = seal(
            CodeForm::Permanent,
            &code.seal_key(),
            &secret,
            &publisher,
            SUBJECT,
            &invite(expiry),
            None,
            &mut Fixed(2),
        )
        .unwrap();
        assert_eq!(
            open_permanent_ticket(&code, &chunks, NOW_MS),
            Err(ShortCodeError::Unbound),
            "{expiry:?}"
        );
    }
    // A publisher whose clock runs behind, or ahead by hours, within the
    // tolerance (security review N1).
    let tolerance = LOOKUP_TICKET_CLOCK_TOLERANCE_MS;
    for publisher_now in [NOW_MS - HOUR_MS, NOW_MS + 2 * HOUR_MS, NOW_MS + tolerance] {
        let expiry = publisher_now + LOOKUP_TICKET_LIFETIME_MS;
        let chunks = seal_permanent_ticket(
            &code,
            &secret,
            &publisher,
            SUBJECT,
            &invite(Some(expiry)),
            publisher_now,
            &mut Fixed(2),
        )
        .unwrap();
        assert!(open_permanent_ticket(&code, &chunks, NOW_MS).is_ok());
    }
    // Past the tolerance it does not.
    let ahead = NOW_MS + tolerance + 1;
    let chunks = seal_permanent_ticket(
        &code,
        &secret,
        &publisher,
        SUBJECT,
        &invite(Some(ahead + LOOKUP_TICKET_LIFETIME_MS)),
        ahead,
        &mut Fixed(2),
    )
    .unwrap();
    assert_eq!(
        open_permanent_ticket(&code, &chunks, NOW_MS),
        Err(ShortCodeError::Unbound)
    );
}

/// M4: a retirement is a ticket its publisher signs; it opens as
/// `Retired`, and nobody else can make one.
#[test]
fn a_retirement_is_signed_by_the_codes_publisher() {
    let publisher = ShortCodePublisher::generate(&mut Fixed(81)).unwrap();
    let secret = [0x82; 16];
    let code = PermanentCode::bind(&publisher.public_key(), &secret, SUBJECT);
    let retired =
        seal_retirement(&code, &secret, &publisher, SUBJECT, NOW_MS, &mut Fixed(2)).unwrap();
    let opened = open_permanent_ticket(&code, &retired, NOW_MS).unwrap();
    assert_eq!(opened.kind, ShortTicketKind::Retired);
    assert_eq!(
        opened.expires_at_ms,
        Some(NOW_MS + LOOKUP_TICKET_LIFETIME_MS)
    );
    let holder = ShortCodePublisher::generate(&mut Fixed(83)).unwrap();
    assert_eq!(
        seal_retirement(&code, &secret, &holder, SUBJECT, NOW_MS, &mut Fixed(2)),
        Err(ShortCodeError::Unbound)
    );
}

/// F01: whoever knows a code can derive its seal key and record keys and
/// overwrite its records, but a ticket validly signed by a substituted key,
/// or under a substituted secret, does not make the code's fingerprint and
/// is refused.
#[test]
fn a_ticket_with_a_substituted_key_or_secret_is_unbound() {
    let publisher = ShortCodePublisher::generate(&mut Fixed(61)).unwrap();
    let secret = generate_code_secret(&mut Fixed(62)).unwrap();
    let code = PermanentCode::bind(&publisher.public_key(), &secret, SUBJECT);
    let attacker = ShortCodePublisher::generate(&mut Fixed(63)).unwrap();
    let forged = ticket(
        ShortTicketKind::FriendInvite,
        b"attacker-invite",
        Some(NOW_MS + DAY_MS),
    );
    for (signer, embedded_secret) in [
        (&attacker, secret),
        (&attacker, [0x64; 16]),
        (&publisher, [0x64; 16]),
    ] {
        let chunks = seal(
            CodeForm::Permanent,
            &code.seal_key(),
            &embedded_secret,
            signer,
            SUBJECT,
            &forged,
            None,
            &mut Fixed(2),
        )
        .unwrap();
        assert_eq!(
            open_permanent_ticket(&code, &chunks, NOW_MS),
            Err(ShortCodeError::Unbound)
        );
    }
}

#[test]
fn a_lookup_code_with_a_bad_prefix_or_length_is_refused() {
    let publisher = ShortCodePublisher::generate(&mut Fixed(29)).unwrap();
    let code = PermanentCode::bind(&publisher.public_key(), &[0x30; 16], SUBJECT);
    let text = code.encode();
    let body = &text[PERMANENT_CODE_PREFIX.len()..];
    for bad in [
        String::new(),
        body.to_owned(),
        format!("yapcode1:{body}"),
        format!("{PERMANENT_CODE_PREFIX}{}", &body[1..]),
        format!("{PERMANENT_CODE_PREFIX}{body}A"),
        format!("https://yappers.io/c/{body}"),
    ] {
        assert_eq!(
            PermanentCode::parse(&bad),
            Err(ShortCodeError::Malformed),
            "{bad}"
        );
    }
    // A prefix naming a later version is a newer app's code, which this build cannot read but
    // must not call broken.
    assert_eq!(
        PermanentCode::parse(&format!("YAPPERS2:{body}")),
        Err(ShortCodeError::Unsupported)
    );
}

/// Rotating a lookup code is a new secret: a new fingerprint, so new record
/// addresses and a new seal key; the old code's records do not open under it.
#[test]
fn a_rotated_lookup_code_is_a_new_fingerprint() {
    let publisher = ShortCodePublisher::generate(&mut Fixed(41)).unwrap();
    let old = PermanentCode::bind(&publisher.public_key(), &[0x42; 16], SUBJECT);
    let new = PermanentCode::bind(&publisher.public_key(), &[0x43; 16], SUBJECT);
    assert_ne!(old, new);
    assert_ne!(*old.record_seed(0), *new.record_seed(0));
    let chunks = seal_permanent_ticket(
        &old,
        &[0x42; 16],
        &publisher,
        SUBJECT,
        &ticket(
            ShortTicketKind::FriendInvite,
            b"invite",
            Some(NOW_MS + DAY_MS),
        ),
        NOW_MS,
        &mut Fixed(2),
    )
    .unwrap();
    assert_eq!(
        open_permanent_ticket(&new, &chunks, NOW_MS),
        Err(ShortCodeError::Unreadable)
    );
}

#[test]
fn a_publisher_keeps_by_its_seed_and_hides_it() {
    let publisher = ShortCodePublisher::generate(&mut Fixed(31)).unwrap();
    let kept = ShortCodePublisher::from_seed(publisher.seed());
    assert_eq!(kept, publisher);
    assert_eq!(kept.public_key(), publisher.public_key());
    assert!(!format!("{publisher:?}").contains("[31, 31, 31"));
}

/// Backlog item 7h: a friend ticket's difficulty is signed with it, and one
/// past the most a sender is asked is never sealed.
#[test]
fn a_ticket_difficulty_is_signed_and_bounded() {
    let expires = NOW_MS + 24 * HOUR_MS;
    let (publisher, secret, code) = bound(29, expires);
    let asking = |bits| ShortTicket {
        friend_request_work_bits: bits,
        ..ticket(ShortTicketKind::FriendInvite, b"invite", Some(expires))
    };
    let chunks = seal_short_ticket(
        &day_keys(&code),
        &secret,
        &publisher,
        SUBJECT,
        &asking(9),
        &mut Fixed(1),
    )
    .unwrap();
    assert_eq!(
        open_short_ticket(&day_keys(&code), &chunks, NOW_MS)
            .unwrap()
            .friend_request_work_bits,
        9
    );
    assert_eq!(
        seal_short_ticket(
            &day_keys(&code),
            &secret,
            &publisher,
            SUBJECT,
            &asking(hub_core::request_work::MAX_REQUEST_WORK_BITS + 1),
            &mut Fixed(1),
        ),
        Err(ShortCodeError::Malformed)
    );
}

#[test]
fn ticket_debug_exposes_only_kind_size_and_expiry() {
    let bytes = b"bearer invitation secret";
    let sealed = ShortTicket {
        kind: ShortTicketKind::FriendInvite,
        ticket: bytes,
        label: Some("private display name"),
        expires_at_ms: Some(NOW_MS),
        friend_request_work_bits: 17,
    };
    let opened = OpenedShortTicket {
        kind: sealed.kind,
        ticket: bytes.to_vec(),
        subject: SUBJECT,
        label: sealed.label.map(str::to_owned),
        expires_at_ms: sealed.expires_at_ms,
        friend_request_work_bits: 17,
    };
    for (name, debug) in [
        ("ShortTicket", format!("{sealed:?}")),
        ("OpenedShortTicket", format!("{opened:?}")),
    ] {
        assert_eq!(
            debug,
            format!(
                "{name} {{ kind: FriendInvite, ticket_bytes: {}, expires_at_ms: Some({NOW_MS}) }}",
                bytes.len()
            )
        );
        assert!(!debug.contains("bearer"));
        assert!(!debug.contains("private display name"));
        assert!(!debug.contains(&format!("{bytes:?}")));
    }
}

/// A ticket a newer app sealed under the code (a later body version, an unknown ticket kind, an
/// unknown critical extension field) is unsupported, never unreadable; an older version stays
/// unreadable.
#[test]
fn a_ticket_from_a_newer_app_is_unsupported() {
    let expires = NOW_MS + 24 * HOUR_MS;
    let (publisher, secret, code) = bound(41, expires);
    let chunks = seal_short_ticket(
        &day_keys(&code),
        &secret,
        &publisher,
        SUBJECT,
        &ticket(ShortTicketKind::FriendInvite, b"invite", Some(expires)),
        &mut Fixed(3),
    )
    .unwrap();
    assert_eq!(chunks.len(), 1);
    let resealed = |edit: &dyn Fn(&mut Vec<u8>)| {
        let chunk = &chunks[0];
        let total = chunk[0];
        let sealed = &chunk[1..];
        let mut nonce = [0_u8; NONCE_BYTES];
        nonce.copy_from_slice(&sealed[..NONCE_BYTES]);
        let aad = aad(CodeForm::Short, total);
        let mut plaintext = open_payload(
            &day_keys(&code).seal_key(),
            &nonce,
            &sealed[NONCE_BYTES..],
            &aad,
        )
        .unwrap();
        edit(&mut plaintext);
        let ciphertext =
            seal_payload(&day_keys(&code).seal_key(), &nonce, &plaintext, &aad).unwrap();
        let mut chunk = vec![total];
        chunk.extend_from_slice(&nonce);
        chunk.extend_from_slice(&ciphertext);
        vec![chunk]
    };
    assert!(open_short_ticket(&day_keys(&code), &resealed(&|_| {}), NOW_MS).is_ok());
    let newer_version = resealed(&|plaintext| plaintext[0] = BODY_VERSION + 1);
    assert_eq!(
        open_short_ticket(&day_keys(&code), &newer_version, NOW_MS),
        Err(ShortCodeError::Unsupported)
    );
    let older_version = resealed(&|plaintext| plaintext[0] = BODY_VERSION - 1);
    assert_eq!(
        open_short_ticket(&day_keys(&code), &older_version, NOW_MS),
        Err(ShortCodeError::Unreadable)
    );
    let newer_kind = resealed(&|plaintext| plaintext[1] = 0x7f);
    assert_eq!(
        open_short_ticket(&day_keys(&code), &newer_kind, NOW_MS),
        Err(ShortCodeError::Unsupported)
    );
    // No label, so the empty region's single zero byte follows the header: a region holding the
    // critical field 3 instead.
    let critical = resealed(&|plaintext| {
        assert_eq!(plaintext[HEADER_BYTES], 0);
        plaintext.splice(HEADER_BYTES..=HEADER_BYTES, [3, 3, 1, 9]);
    });
    assert_eq!(
        open_short_ticket(&day_keys(&code), &critical, NOW_MS),
        Err(ShortCodeError::Unsupported)
    );
    let broken = resealed(&|plaintext| {
        plaintext.splice(HEADER_BYTES..=HEADER_BYTES, [3, 3, 5, 9]);
    });
    assert_eq!(
        open_short_ticket(&day_keys(&code), &broken, NOW_MS),
        Err(ShortCodeError::Unreadable)
    );
}

/// UX-2: a pairing short code seals the long pairing code's text under the same short-code
/// rules: it opens under its code until the pairing code's own five-minute expiry, a short
/// retirement sealed by the same publisher beats it, and another key's ticket stays unbound.
#[test]
fn a_pairing_short_code_round_trips_expires_and_retires() {
    let expires = NOW_MS + 5 * 60 * 1_000;
    let (publisher, secret, code) = bound(41, expires);
    let text = format!("hubpair:{}", "ybndrfg8".repeat(57));
    let chunks = seal_short_ticket(
        &day_keys(&code),
        &secret,
        &publisher,
        SUBJECT,
        &ticket(ShortTicketKind::Pairing, text.as_bytes(), Some(expires)),
        &mut Fixed(43),
    )
    .unwrap();
    let opened = open_short_ticket(&day_keys(&code), &chunks, NOW_MS).unwrap();
    assert_eq!(opened.kind, ShortTicketKind::Pairing);
    assert_eq!(opened.ticket, text.as_bytes());
    assert_eq!(
        open_short_ticket(&day_keys(&code), &chunks, expires),
        Err(ShortCodeError::Expired)
    );
    let retired = seal_short_ticket(
        &day_keys(&code),
        &secret,
        &publisher,
        SUBJECT,
        &ticket(ShortTicketKind::Retired, b"retired", Some(expires)),
        &mut Fixed(44),
    )
    .unwrap();
    assert_eq!(
        open_short_ticket(&day_keys(&code), &retired, NOW_MS)
            .unwrap()
            .kind,
        ShortTicketKind::Retired
    );
    let other = ShortCodePublisher::generate(&mut Fixed(45)).unwrap();
    assert_eq!(
        seal_short_ticket(
            &day_keys(&code),
            &secret,
            &other,
            SUBJECT,
            &ticket(ShortTicketKind::Pairing, b"hubpair:forged", Some(expires)),
            &mut Fixed(46),
        ),
        Err(ShortCodeError::Unbound)
    );
}

const ROOM: RoomId = RoomId::from_bytes([0x3c; 32]);

/// A Space short code that outlives its ticket: one ending in 30 days and one that never ends
/// open while their ticket lives, keep the same text across reseals, and stop at their end.
#[test]
fn a_space_short_code_outlives_its_ticket_until_its_own_end() {
    let publisher = ShortCodePublisher::generate(&mut Fixed(91)).unwrap();
    let secret = generate_code_secret(&mut Fixed(92)).unwrap();
    let month = NOW_MS + 30 * DAY_MS;
    for ends in [Some(month), None] {
        let code = ShortCode::bind_space(&publisher.public_key(), &secret, ends, ROOM).unwrap();
        // Sealed now and again three weeks on: the same code, each ticket a week long.
        for sealed_at in [NOW_MS, NOW_MS + 21 * DAY_MS] {
            let expiry = sealed_at + LOOKUP_TICKET_LIFETIME_MS;
            let chunks = seal_space_short_ticket(
                &day_keys(&code),
                &secret,
                &publisher,
                ROOM,
                ends,
                &ticket(ShortTicketKind::SpaceJoin, b"link", Some(expiry.min(month))),
                sealed_at,
                &mut Fixed(1),
            )
            .unwrap();
            let opened = open_short_ticket(&day_keys(&code), &chunks, sealed_at + HOUR_MS).unwrap();
            assert_eq!(opened.kind, ShortTicketKind::SpaceJoin);
            assert_eq!(opened.subject, CodeSubject::Room(ROOM));
            assert_eq!(
                open_short_ticket(&day_keys(&code), &chunks, expiry.min(month)),
                Err(ShortCodeError::Expired)
            );
        }
        // The ticket may not outlive the lookup window.
        assert_eq!(
            seal_space_short_ticket(
                &day_keys(&code),
                &secret,
                &publisher,
                ROOM,
                ends,
                &ticket(
                    ShortTicketKind::SpaceJoin,
                    b"link",
                    Some(NOW_MS + LOOKUP_TICKET_LIFETIME_MS + 1)
                ),
                NOW_MS,
                &mut Fixed(1),
            ),
            Err(ShortCodeError::Malformed)
        );
        // Another key cannot seal under it.
        let holder = ShortCodePublisher::generate(&mut Fixed(93)).unwrap();
        assert_eq!(
            seal_space_short_ticket(
                &day_keys(&code),
                &secret,
                &holder,
                ROOM,
                ends,
                &ticket(ShortTicketKind::SpaceJoin, b"link", Some(NOW_MS + DAY_MS)),
                NOW_MS,
                &mut Fixed(1),
            ),
            Err(ShortCodeError::Unbound)
        );
    }
    // A code bound to one end does not open as bound to another, and an ended code is refused.
    let month_code =
        ShortCode::bind_space(&publisher.public_key(), &secret, Some(month), ROOM).unwrap();
    let never_code = ShortCode::bind_space(&publisher.public_key(), &secret, None, ROOM).unwrap();
    assert_ne!(month_code, never_code);
    assert_eq!(
        seal_space_short_ticket(
            &day_keys(&month_code),
            &secret,
            &publisher,
            ROOM,
            Some(month),
            &ticket(ShortTicketKind::SpaceJoin, b"link", Some(month + DAY_MS)),
            month,
            &mut Fixed(1),
        ),
        Err(ShortCodeError::Expired)
    );
}

/// Only a Space code may carry its own end, and a retirement over it reads as retired.
#[test]
fn a_space_short_code_end_is_for_spaces_only_and_retires() {
    let publisher = ShortCodePublisher::generate(&mut Fixed(94)).unwrap();
    let secret = generate_code_secret(&mut Fixed(95)).unwrap();
    // A friend short code sealed with an end of its own: its binding never matches.
    let friend = ShortCode::bind(&publisher.public_key(), &secret, 0, SUBJECT).unwrap();
    let chunks = seal(
        CodeForm::Short,
        &day_keys(&friend).seal_key(),
        &secret,
        &publisher,
        SUBJECT,
        &ticket(
            ShortTicketKind::FriendInvite,
            b"invite",
            Some(NOW_MS + DAY_MS),
        ),
        Some(0),
        &mut Fixed(1),
    )
    .unwrap();
    assert_eq!(
        open_short_ticket(&day_keys(&friend), &chunks, NOW_MS),
        Err(ShortCodeError::Unbound)
    );
    // Some(0) is not an end: never is `None`.
    let code = ShortCode::bind_space(&publisher.public_key(), &secret, None, ROOM).unwrap();
    assert_eq!(
        seal_space_short_ticket(
            &day_keys(&code),
            &secret,
            &publisher,
            ROOM,
            Some(0),
            &ticket(ShortTicketKind::SpaceJoin, b"link", Some(NOW_MS + DAY_MS)),
            NOW_MS,
            &mut Fixed(1),
        ),
        Err(ShortCodeError::Malformed)
    );
    let retired = seal_space_short_retirement(
        &day_keys(&code),
        &secret,
        &publisher,
        ROOM,
        None,
        NOW_MS,
        &mut Fixed(2),
    )
    .unwrap();
    let opened = open_short_ticket(&day_keys(&code), &retired, NOW_MS).unwrap();
    assert_eq!(opened.kind, ShortTicketKind::Retired);
}
