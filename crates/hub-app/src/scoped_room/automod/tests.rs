//! Unit tests of AutoMod's pure rules (2026-11-27): URL normalisation and
//! domain matching and the mention count. The spam rules read the index and
//! are tested on real accounts (`word_filter`'s runtime tests).

use hub_core::room_scoped_control::RoomAutoModLinkMode;

use super::{
    links::{domain_matches, normalise_domain, normalise_host, violates},
    mentions,
};

#[test]
fn urls_normalise_case_punycode_www_and_trailing_dots() {
    assert_eq!(normalise_domain("WWW.Example.COM."), "example.com");
    assert_eq!(normalise_domain("example.com."), "example.com");
    assert_eq!(normalise_domain("B\u{fc}cher.DE"), "xn--bcher-kva.de");
    assert_eq!(
        normalise_host("https://WWW.B\u{fc}cher.DE./path?x=1").as_deref(),
        Some("xn--bcher-kva.de")
    );
    assert_eq!(
        normalise_host("(https://example.com/a).").as_deref(),
        Some("example.com")
    );
    assert_eq!(
        normalise_host("example.com:8080/x").as_deref(),
        Some("example.com")
    );
    assert_eq!(normalise_host("mail@example.com"), None);
    assert_eq!(normalise_host("not a link"), None);
}

#[test]
fn a_listed_domain_covers_its_subdomains() {
    assert!(domain_matches("example.com", "example.com"));
    assert!(domain_matches("www.example.com", "example.com"));
    assert!(domain_matches("a.b.example.com", "example.com"));
    assert!(!domain_matches("example.com.evil", "example.com"));
    assert!(!domain_matches("notexample.com", "example.com"));
}

#[test]
fn link_modes_judge_the_normalised_hosts() {
    let text = "see https://WWW.Example.com/x and www.spam.test";
    assert!(!violates(RoomAutoModLinkMode::OFF, &[], text));
    assert!(violates(RoomAutoModLinkMode::BLOCK_ALL, &[], text));
    assert!(!violates(
        RoomAutoModLinkMode::ALLOW,
        &["example.com", "spam.test"],
        text
    ));
    assert!(violates(RoomAutoModLinkMode::ALLOW, &["example.com"], text));
    assert!(violates(RoomAutoModLinkMode::BLOCK, &["spam.test"], text));
    assert!(!violates(
        RoomAutoModLinkMode::BLOCK,
        &["other.test"],
        "www.example.com"
    ));
}

#[test]
fn mentions_count_each_distinct_name_once() {
    assert_eq!(mentions::count("@ada @Grace @ada"), 2);
    assert_eq!(mentions::count("@ada, @grace; @ada"), 2);
    assert_eq!(mentions::count("mail@example.com"), 0);
    assert_eq!(mentions::count("@a"), 0);
    assert_eq!(mentions::count("@\u{130}pek @ipek"), 1);
    assert_eq!(mentions::count("@ada-role @ada"), 2);
}

/// External findings 5, B13: a link is judged by the host a browser opens -- a backslash ends
/// the authority as a slash does, so `\@allowed.com` is a path, not userinfo -- and markdown
/// wrapped around a bare `www.` address does not hide it, as the desktop still links it.
#[test]
fn links_are_judged_by_the_host_a_browser_opens() {
    assert_eq!(
        normalise_host(r"https://evil.com\@allowed.com").as_deref(),
        Some("evil.com")
    );
    for text in [
        r"https://evil.com\@allowed.com",
        "**www.evil.com**",
        "__www.evil.com__",
        "~~www.evil.com~~",
        "`www.evil.com`",
        "*https://evil.com*",
        "||www.evil.com||",
    ] {
        assert!(
            violates(RoomAutoModLinkMode::ALLOW, &["allowed.com"], text),
            "{text} names evil.com"
        );
        assert!(
            violates(RoomAutoModLinkMode::BLOCK, &["evil.com"], text),
            "{text} names evil.com"
        );
    }
    assert!(!violates(
        RoomAutoModLinkMode::ALLOW,
        &["allowed.com"],
        "**www.allowed.com** and https://user@allowed.com/x"
    ));
}

/// External findings 5, B10: the reader's count takes each person a reference names once,
/// named on this device or not (a non-member is never named), and each reference to a role
/// that stands no more on its own.
#[test]
fn the_mention_count_takes_unresolved_references() {
    use super::super::text_refs::{ScopedTextReferenceTarget, ShownRef};
    use hub_core::ids::{AccountId, RoomOperationId};
    let person = AccountId::from_bytes([1; 32]);
    let span = |start: usize, target| ShownRef {
        start,
        end: start + 3,
        replacement: None,
        target,
    };
    let text = "@aa @aa @aa @bb";
    let refs = [
        span(
            0,
            ScopedTextReferenceTarget::Member {
                account_id: person,
                named: true,
            },
        ),
        span(
            4,
            ScopedTextReferenceTarget::Member {
                account_id: person,
                named: false,
            },
        ),
        span(8, ScopedTextReferenceTarget::UnknownRole),
    ];
    assert_eq!(
        mentions::count_with_refs(text, &refs),
        3,
        "person, gone role, @bb"
    );
    let role = span(
        8,
        ScopedTextReferenceTarget::Role {
            role_id: RoomOperationId::from_bytes([2; 32]),
        },
    );
    assert_eq!(
        mentions::count_with_refs(text, &[refs[0].clone(), role]),
        4,
        "person, role, and @aa and @bb written outside the references"
    );
}
