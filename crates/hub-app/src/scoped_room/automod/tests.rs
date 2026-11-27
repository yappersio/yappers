//! Unit tests of AutoMod's pure rules (2026-11-27): URL normalisation and
//! domain matching, the mention count, and the sliding spam windows judged
//! in different arrival orders.

use hub_core::{ids::RoomOperationId, room_scoped_control::RoomAutoModLinkMode};

use super::{
    ScopedAutoModReason,
    links::{domain_matches, normalise_domain, normalise_host, violates},
    mentions,
    spam::SpamWindow,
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

fn message(index: u8, created_at_ms: u64) -> (u64, RoomOperationId) {
    (created_at_ms, RoomOperationId::from_bytes([index; 32]))
}

fn reasons_in_order(order: &[u8]) -> Vec<ScopedAutoModReason> {
    let messages: Vec<u8> = order.to_vec();
    let mut window = SpamWindow::default();
    for index in messages {
        let (created, operation) = message(index, 1_000 + u64::from(index) * 100);
        window.observe(created, operation, "same text");
    }
    let mut judged: Vec<(u8, Vec<ScopedAutoModReason>)> = (1..=6)
        .map(|index| {
            let (created, operation) = message(index, 1_000 + u64::from(index) * 100);
            (index, window.reasons(created, operation, 3, 30, 0))
        })
        .collect();
    judged.sort_by_key(|(index, _)| *index);
    judged
        .into_iter()
        .flat_map(|(index, reasons)| reasons.into_iter().map(move |reason| (index, reason)))
        .map(|(_, reason)| reason)
        .collect()
}

#[test]
fn repeat_and_rate_verdicts_do_not_depend_on_arrival_order() {
    let ascending = reasons_in_order(&[1, 2, 3, 4, 5, 6]);
    let descending = reasons_in_order(&[6, 5, 4, 3, 2, 1]);
    let shuffled = reasons_in_order(&[3, 1, 6, 2, 5, 4]);
    assert_eq!(ascending, descending);
    assert_eq!(ascending, shuffled);
    assert_eq!(ascending, [ScopedAutoModReason::Repeat; 4]);

    let mut window = SpamWindow::default();
    for index in [4, 2, 1, 3, 5] {
        let (created, operation) = message(index, 1_000 + u64::from(index) * 100);
        window.observe(created, operation, "a different text");
    }
    let (created, operation) = message(4, 1_400);
    assert!(window.reasons(created, operation, 0, 0, 4).is_empty());
    let (created, operation) = message(5, 1_500);
    assert_eq!(
        window.reasons(created, operation, 0, 0, 4),
        [ScopedAutoModReason::Rate]
    );
}

#[test]
fn the_repeat_window_ends_at_the_messages_own_time() {
    let mut window = SpamWindow::default();
    for (index, created) in [(1, 1_000), (2, 2_000), (3, 31_000)] {
        let (created, operation) = message(index, created);
        window.observe(created, operation, "copy");
    }
    let (created, operation) = message(3, 31_000);
    assert_eq!(
        window.reasons(created, operation, 3, 30, 0),
        [ScopedAutoModReason::Repeat]
    );
    let (created, operation) = message(4, 40_000);
    window.observe(created, operation, "copy");
    // 40s sees 31s and 40s, only two copies.
    assert!(window.reasons(created, operation, 3, 30, 0).is_empty());
}
