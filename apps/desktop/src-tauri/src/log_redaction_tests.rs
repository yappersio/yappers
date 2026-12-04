//! Test round 1, T26: what the redaction pass cuts out of a saved log, and what it leaves alone.
//! The words and keys below are made up; none belongs to an account.

use super::*;

/// 64 hex digits, the width of an account id or a key.
fn hex_key() -> String {
    "3f2a91bc".repeat(8)
}

/// The recovery-shaped phrase of the tests: twelve words of three to eight letters.
const WORDS: &str =
    "abandon ability able about above absent absorb abstract absurd abuse access accident";

fn unchanged(text: &str) {
    assert_eq!(
        redact_secrets(text),
        text,
        "text that carries no secret was changed"
    );
}

// -- Long tokens --

/// P14: the account host and the registry log slot ids only; a label, a
/// display name and an account id never appear in one of their log calls.
#[test]
fn account_host_and_registry_logs_name_only_slots() {
    let source_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for file in [
        "account_host.rs",
        "account_slots.rs",
        "account_slots_commands.rs",
    ] {
        let text = std::fs::read_to_string(source_root.join(file)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        for (index, line) in lines.iter().enumerate() {
            if !line.contains("tracing::") {
                continue;
            }
            let window = lines[index..(index + 5).min(lines.len())].join("\n");
            for forbidden in ["label", "display_name", "account_id", "shown_label"] {
                assert!(
                    !window.contains(forbidden),
                    "{file}:{} logs {forbidden}: {window}",
                    index + 1
                );
            }
        }
    }
}

#[test]
fn a_long_hex_run_keeps_its_first_eight_digits() {
    let text = format!("account {} joined", hex_key());
    assert_eq!(
        redact_secrets(&text),
        "account 3f2a91bc...[redacted] joined"
    );
}

#[test]
fn a_hex_run_is_a_key_from_thirty_two_digits_on() {
    let short = format!("{}c", "ab".repeat(15));
    assert_eq!(short.len(), 31);
    unchanged(&short);
    assert_eq!(redact_secrets(&"ab".repeat(16)), "abababab...[redacted]");
}

#[test]
fn a_long_run_of_letters_and_digits_goes_whole() {
    // "x" and "Y" are not hex digits, so this is a token, not an id.
    let token = "xY3".repeat(12);
    let text = format!("invite yapinvite1:{token} ok");
    let redacted = redact_secrets(&text);
    assert_eq!(redacted, "invite yapinvite1:[redacted] ok");
    assert!(!redacted.contains("xY3xY3"));
    // A url-safe token with dashes and underscores is one run too.
    let url_safe = format!("t={}", "Xy9-_".repeat(8));
    assert!(redact_secrets(&url_safe).ends_with("[redacted]"));
}

#[test]
fn a_run_that_only_looks_like_hex_keeps_its_first_eight_characters() {
    // "aB3" repeated is all hex digits: an id or a key, cut like one.
    let text = format!("t {}", "aB3".repeat(12));
    assert_eq!(redact_secrets(&text), "t aB3aB3aB...[redacted]");
}

#[test]
fn a_long_name_without_digits_is_not_a_token() {
    unchanged("scoped_session_runtime_ending_every_session_now");
    unchanged("a-very-long-hyphenated-phrase-that-is-only-letters-and-dashes");
}

// -- Named secrets --

#[test]
fn the_value_after_a_secret_name_goes() {
    assert_eq!(
        redact_secrets("password=hunter2 user=deniz"),
        "password=[redacted] user=deniz"
    );
    assert_eq!(
        redact_secrets("password: \"two words\" next"),
        "password: [redacted] next"
    );
    assert_eq!(
        redact_secrets("api_key=abcd ok=1"),
        "api_key=[redacted] ok=1"
    );
    assert_eq!(
        redact_secrets("{\"token\":\"abc def\",\"ok\":true}"),
        "{\"token\":[redacted],\"ok\":true}"
    );
    assert_eq!(
        redact_secrets("token: Some(\"abc\"), next: 1"),
        "token: [redacted], next: 1"
    );
}

#[test]
fn a_bearer_scheme_is_not_the_secret_but_what_follows_it_is() {
    assert_eq!(
        redact_secrets("Authorization: Bearer abc.def"),
        "Authorization: [redacted]"
    );
}

#[test]
fn a_secret_name_is_read_in_any_case_and_any_join() {
    for text in [
        "SECRET_KEY=zzz9",
        "clientSecret: zzz9",
        "signingKey=zzz9",
        "recovery_words = zzz9",
        "friend_code=zzz9",
        "pairingCode: zzz9",
    ] {
        let redacted = redact_secrets(text);
        assert!(!redacted.contains("zzz9"), "not cut: {text}");
        assert!(redacted.contains("[redacted]"), "not marked: {text}");
    }
}

#[test]
fn a_name_that_is_not_a_secret_and_a_path_are_left_alone() {
    unchanged("count=5 state: ready");
    unchanged("module seed::init ran");
    unchanged("failure: none, code 31");
}

// -- Links --

#[test]
fn a_deep_link_goes_whole_but_for_its_scheme() {
    assert_eq!(
        redact_secrets("open yappers://join?code=ABCD-EFGH&x=1 now"),
        "open yappers://[redacted] now"
    );
    assert_eq!(
        redact_secrets("link=\"YAPPERS://friend/abc\", next"),
        "link=\"YAPPERS://[redacted]\", next"
    );
}

#[test]
fn a_web_link_goes_whole_but_for_its_scheme() {
    assert_eq!(
        redact_secrets("https://user:pw@relay.example.org:443/path?token=abc"),
        "https://[redacted]"
    );
    assert_eq!(
        redact_secrets("relay https://relay.example.org:443/ answered in 40 ms"),
        "relay https://[redacted] answered in 40 ms"
    );
    // Not ours: only a host that is yappers.io or ends in .yappers.io is kept.
    assert_eq!(
        redact_secrets("https://eu-1.relay.yappers.io.evil.example/x"),
        "https://[redacted]"
    );
}

/// L16: our own relays stay readable, without their user info.
#[test]
fn a_link_to_our_servers_keeps_its_host() {
    unchanged("relay https://eu-1.relay.yappers.io:8443/pkarr answered in 40 ms");
    assert_eq!(
        redact_secrets("https://user:pw@us-1.relay.yappers.io/"),
        "https://[redacted]@us-1.relay.yappers.io/"
    );
}

#[test]
fn a_link_that_was_redacted_is_left_as_it_is() {
    unchanged("open yappers://[redacted] now");
    unchanged("https://[redacted]");
    unchanged("https://[redacted]@eu-1.relay.yappers.io/");
    // The next link in the same line is still redacted.
    assert_eq!(
        redact_secrets("yappers://[redacted] and yappers://join?x=1"),
        "yappers://[redacted] and yappers://[redacted]"
    );
}

#[test]
fn a_link_to_our_servers_without_user_info_is_left_alone() {
    unchanged("https://eu-1.relay.yappers.io/a@b");
}

// -- IP addresses --

#[test]
fn ipv4_addresses_with_or_without_a_port_go() {
    assert_eq!(
        redact_secrets("peer 203.0.113.7:4433 answered"),
        "peer [redacted ip] answered"
    );
    assert_eq!(
        redact_secrets("peer 192.168.1.23 answered"),
        "peer [redacted ip] answered"
    );
    assert_eq!(
        redact_secrets("target=10.0.0.1:53 refused"),
        "target=[redacted ip] refused"
    );
    assert_eq!(redact_secrets("at 127.0.0.1"), "at [redacted ip]");
}

#[test]
fn ipv6_addresses_bracketed_or_bare_go() {
    assert_eq!(
        redact_secrets("peer [2001:db8::1]:4433 answered"),
        "peer [redacted ip] answered"
    );
    assert_eq!(
        redact_secrets("peer 2001:db8::1 answered"),
        "peer [redacted ip] answered"
    );
    assert_eq!(
        redact_secrets("peer fe80::1 answered"),
        "peer [redacted ip] answered"
    );
    assert_eq!(redact_secrets("at ::1"), "at [redacted ip]");
    assert_eq!(
        redact_secrets("scope fe80::1%eth0 keeps its zone"),
        "scope [redacted ip]%eth0 keeps its zone"
    );
}

#[test]
fn an_ipv4_address_goes_whatever_follows_it() {
    for (text, expected) in [
        ("connect to 192.168.1.23.", "connect to [redacted ip]."),
        (
            "192.168.1.23: connection refused",
            "[redacted ip]: connection refused",
        ),
        ("10.0.0.5-relay", "[redacted ip]-relay"),
        ("10.0.0.5_relay", "[redacted ip]_relay"),
        ("host 203.0.113.7x", "host [redacted ip]x"),
        ("at 203.0.113.7", "at [redacted ip]"),
        ("192.168.1.23:443.", "[redacted ip]."),
        ("192.168.1.23:443.5", "[redacted ip].5"),
        ("192.168.1.23:443x", "[redacted ip]x"),
    ] {
        assert_eq!(redact_secrets(text), expected, "{text}");
    }
    unchanged("count 1.2.3.4.5");
    unchanged("version 1.2.3.4.5");
}

#[test]
fn an_ipv6_address_goes_whatever_follows_it() {
    for (text, expected) in [
        ("[::1].", "[redacted ip]."),
        (
            "[::1]: connection refused",
            "[redacted ip]: connection refused",
        ),
        ("fe80::1:", "[redacted ip]:"),
        ("fe80::1-relay", "[redacted ip]-relay"),
        ("fe80::1_eth0", "[redacted ip]_eth0"),
        ("at 2001:db8::1", "at [redacted ip]"),
        ("2001:db8::1x", "[redacted ip]x"),
    ] {
        assert_eq!(redact_secrets(text), expected, "{text}");
    }
}

#[test]
fn text_that_is_not_an_ip_address_is_left_alone() {
    unchanged("version 1.2.3 build 4");
    unchanged("time 12:34:56");
    unchanged("count 1.2.3.4.5");
    unchanged("node dead:beef");
    unchanged("relay https://eu-1.relay.yappers.io:8443 answered");
    // A redacted address stays redacted through another pass.
    unchanged("peer [redacted ip] answered");
}

// -- Byte arrays --

#[test]
fn a_byte_array_of_sixteen_or_more_keeps_its_first_four_bytes() {
    let numbers: Vec<String> = (1..=32_u32).map(|n| (n * 7 % 256).to_string()).collect();
    let text = format!("account=AccountId([{}]) online", numbers.join(", "));
    assert_eq!(
        redact_secrets(&text),
        "account=AccountId([7, 14, 21, 28, ...redacted (32 bytes)]) online"
    );
    let sixteen: Vec<String> = (0..16).map(|n| n.to_string()).collect();
    assert_eq!(
        redact_secrets(&format!("[{}]", sixteen.join(", "))),
        "[0, 1, 2, 3, ...redacted (16 bytes)]"
    );
}

#[test]
fn a_byte_array_printed_over_lines_is_cut_too() {
    let lines: Vec<String> = (0..16).map(|n| format!("    {n},")).collect();
    let text = format!("[\n{}\n]", lines.join("\n"));
    assert_eq!(
        redact_secrets(&text),
        "[0, 1, 2, 3, ...redacted (16 bytes)]"
    );
}

#[test]
fn a_short_list_and_a_list_of_big_numbers_are_left_alone() {
    unchanged("[1, 2, 3]");
    let fifteen: Vec<String> = (0..15).map(|n| n.to_string()).collect();
    unchanged(&format!("[{}]", fifteen.join(", ")));
    let mut big: Vec<String> = (0..16).map(|n| n.to_string()).collect();
    big[9] = "300".to_owned();
    unchanged(&format!("[{}]", big.join(", ")));
}

// -- Word lists --

#[test]
fn twelve_lowercase_words_in_a_row_go() {
    assert_eq!(
        redact_secrets(&format!("Note {WORDS}.")),
        "Note [redacted words]."
    );
}

#[test]
fn recovery_words_after_a_name_go_whole_not_just_the_first() {
    let redacted = redact_secrets(&format!("words: {WORDS}."));
    assert_eq!(redacted, "words: [redacted]");
    for word in WORDS.split(' ') {
        assert!(!redacted.contains(word), "a word was left: {word}");
    }
}

#[test]
fn eleven_words_a_capital_or_a_punctuation_mark_are_not_a_phrase() {
    let (_, eleven) = WORDS.split_once(' ').expect("the phrase has words");
    unchanged(&format!("Seen: {eleven}."));
    unchanged(
        "abandon ability able about above absent Absorb abstract absurd abuse access accident",
    );
    unchanged(
        "abandon, ability, able, about, above, absent, absorb, abstract, absurd, abuse, access, accident",
    );
}

// -- The whole pass --

#[test]
fn a_report_that_carries_no_secret_is_left_as_it_is() {
    unchanged(concat!(
        "Yappers diagnostics\n",
        "Read at 2026-09-30T12:34:56.000Z\n",
        "\n",
        "App\n",
        "  version: 0.1.0\n",
        "  build: 0123abcd, clean, release\n",
        "  features: custom-protocol\n",
        "  frontend: 9f8e7d6c\n",
        "\n",
        "Network\n",
        "  state: ready\n",
        "  owner: full\n",
        "  failure: none\n",
        "  last refresh failure: none\n",
        "  relays: custom, home relay.example.org:8443, connection connected\n",
        "  live paths: 1 direct, 0 relayed, 0 unknown (one per Space and peer; 1 Spaces read, 0 unread)\n",
        "    space 3fa9c1d2 peer 9ab34c11: direct 289 ms\n",
        "  routes: delivery 3 (1 direct-only, 0 without address), manifest refresh 2 (1 without address)\n",
        "  delivery: no retry pass yet\n",
        "  friend packet rejections: 0\n",
        "  lifecycle: 0 of 32 events kept, 0 dropped\n",
        "\n",
        "Sync\n",
        "  account sync: last pass startup\n",
        "  routes: 3 considered, 2 succeeded, 1 deferred, 0 failed\n",
        "  documents: 12 processed, 3 changes applied, 2048 bytes sent, 4096 bytes received\n",
        "  failures: 3 (route unavailable 1, device sync 2)\n",
        "  last device sync failure: connect\n",
    ));
}

#[test]
fn a_log_line_keeps_its_shape_while_its_ids_are_cut() {
    let ids: Vec<String> = (0..32).map(|n| (n * 3 + 1).to_string()).collect();
    let line = format!(
        "2026-09-30T10:00:00.123456Z  INFO hub_app::scoped_room::session_runtime: \
         scoped session runtime: ending a session account=AccountId([{}]) reason=\"peer_removed\"\n",
        ids.join(", ")
    );
    let redacted = redact_secrets(&line);
    assert!(redacted.starts_with("2026-09-30T10:00:00.123456Z  INFO hub_app::scoped_room"));
    assert!(redacted.contains("account=AccountId([1, 4, 7, 10, ...redacted (32 bytes)])"));
    assert!(redacted.ends_with("reason=\"peer_removed\"\n"));
    assert!(
        !redacted.contains("91"),
        "a byte past the first four stayed"
    );
}

#[test]
fn text_with_other_scripts_and_emoji_comes_through_whole() {
    assert_eq!(
        redact_secrets("\u{dc}n\u{ef}code \u{2713} token=abc \u{1f600} end"),
        "\u{dc}n\u{ef}code \u{2713} token=[redacted] \u{1f600} end"
    );
    unchanged("T\u{fc}rk\u{e7}e \u{15f}ifre: yok \u{1f512}");
}

#[test]
fn redacting_twice_changes_nothing_more() {
    let numbers: Vec<String> = (0..20).map(|n| n.to_string()).collect();
    let text = format!(
        "password=hunter2 {} yappers://join?x=1 https://u:p@h.example/x [{}] Note {WORDS}. {}",
        hex_key(),
        numbers.join(", "),
        "xY3".repeat(12),
    );
    let once = redact_secrets(&text);
    assert_ne!(once, text);
    assert_eq!(redact_secrets(&once), once);
}

#[test]
fn a_secret_of_any_kind_does_not_survive() {
    let key = hex_key();
    let token = "Qz7".repeat(14);
    let text = format!(
        "password=hunter2\nAuthorization: Bearer {token}\nseed = plum-42\nlink yappers://invite/{token}\n\
         relay https://deniz:s3cret@relay.example.org/\nkey {key}\nwords: {WORDS}\n"
    );
    let redacted = redact_secrets(&text);
    for secret in [
        "hunter2",
        "Qz7Qz7",
        "plum-42",
        "s3cret",
        &key[8..],
        "abandon",
        "accident",
    ] {
        assert!(!redacted.contains(secret), "a secret stayed: {secret}");
    }
}

#[test]
fn a_big_log_is_redacted_in_one_pass() {
    let key = hex_key();
    let mut log = String::new();
    for index in 0..5_000 {
        log.push_str(&format!(
            "2026-09-30T10:00:00Z  WARN peer {index} key {key} away\n"
        ));
    }
    let redacted = redact_secrets(&log);
    assert!(!redacted.contains(&key));
    assert_eq!(redacted.matches("3f2a91bc...[redacted]").count(), 5_000);
    assert_eq!(redacted.lines().count(), 5_000);

    /// DI-6: a data-folder path does not name the OS account.
    #[test]
    fn a_profile_path_loses_the_os_account_name() {
        for line in [
            r"WARN an account slot could not be read error=Access is denied. path=C:\Users\Jane Doe\AppData\Local\io.yappers.app\accounts\0123456789abcdef",
            "WARN staging could not be swept path=/home/janedoe/.local/share/io.yappers.app/staging",
            "WARN staging could not be swept path=/Users/janedoe/Library/Application Support/io.yappers.app/staging",
        ] {
            let out = redact_secrets(line);
            assert!(
                !out.contains("Jane Doe") && !out.contains("janedoe"),
                "{out}"
            );
            assert!(out.contains("[user]"), "{out}");
        }
    }

    /// DI-6: a data-folder path does not name the OS account.
    #[test]
    fn a_profile_path_loses_the_os_account_name() {
        for line in [
            r"WARN an account slot could not be read error=Access is denied. path=C:\Users\Jane Doe\AppData\Local\io.yappers.app\accounts\0123456789abcdef",
            "WARN staging could not be swept path=/home/janedoe/.local/share/io.yappers.app/staging",
            "WARN staging could not be swept path=/Users/janedoe/Library/Application Support/io.yappers.app/staging",
        ] {
            let out = redact_secrets(line);
            assert!(
                !out.contains("Jane Doe") && !out.contains("janedoe"),
                "{out}"
            );
            assert!(out.contains("[user]"), "{out}");
        }
    }
}
