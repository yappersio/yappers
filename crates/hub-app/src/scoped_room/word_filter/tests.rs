//! Unit tests of the word filter's normalization, matching and built-in
//! lists (test round 1, T34): each folding step, Turkish casing, word
//! boundaries and prefixes, runs, mapping matches back onto the original
//! text, and the cost of a full filter over the longest message.

use std::time::{Duration, Instant};

use hub_core::room_scoped_control::{RoomWordFilterAction, RoomWordFilterPresetList};

use super::{
    matcher::{FilterTerm, Matcher},
    normalize::{Normalized, entry_form},
    presets,
};

/// `text`'s filter form, its characters only.
fn form(text: &str) -> String {
    entry_form(text).map(|(form, _)| form).unwrap_or_default()
}

fn term(text: &str, prefix: bool) -> FilterTerm<'_> {
    FilterTerm {
        text,
        prefix,
        action: RoomWordFilterAction::MASK,
        label: text.to_owned(),
    }
}

/// `text` with every match of `terms` masked.
fn mask(terms: Vec<FilterTerm<'_>>, text: &str) -> String {
    let found = Matcher::build(terms).find(&Normalized::of(text));
    let ranges: Vec<(usize, usize)> = found.iter().map(|hit| (hit.start, hit.end)).collect();
    super::super::text_refs::compose(text, &ranges, &[]).0
}

#[test]
fn normalization_folds_width_and_diacritics() {
    // Fullwidth letters, the Turkish letters and a combining accent.
    assert_eq!(form("\u{ff33}\u{ff21}LAK"), "salak");
    assert_eq!(form("\u{e7}\u{11f}\u{131}\u{f6}\u{15f}\u{fc}"), "cgiosu");
    assert_eq!(form("Cafe\u{301}"), "cafe");
    assert_eq!(form("caf\u{e9}"), "cafe");
    // A superscript and a ligature decompose too.
    assert_eq!(form("x\u{b2}"), "x2");
    assert_eq!(form("\u{fb01}ne"), "fine");
}

#[test]
fn turkish_casing_folds_every_i() {
    for i in ["I", "i", "\u{130}", "\u{131}"] {
        assert_eq!(form(i), "i", "{i:?}");
    }
    assert_eq!(form("\u{130}STANBUL"), "istanbul");
    assert_eq!(form("KIZ"), form("k\u{131}z"));
    assert_eq!(form("SALAK"), "salak");
}

#[test]
fn zero_width_and_format_characters_fold_to_nothing() {
    assert_eq!(form("sa\u{200b}la\u{200d}k"), "salak");
    assert_eq!(form("\u{feff}sp\u{ad}am"), "spam");
    assert_eq!(form("s\u{2060}p\u{fe0f}a\u{200e}m"), "spam");
}

#[test]
fn leetspeak_folds_digits_and_symbols() {
    assert_eq!(form("5@l4k"), "salak");
    assert_eq!(form("$p4m"), "spam");
    assert_eq!(form("7r0ll"), "trol");
    assert_eq!(entry_form("7r0ll").unwrap().1, [1, 1, 1, 2]);
    assert_eq!(form("h3ll0"), "helo");
    assert_eq!(form("1d10t"), "idiot");
}

#[test]
fn confusables_fold_to_latin() {
    // Cyrillic dze, a and o; Greek omicron and rho; Cyrillic capitals.
    assert_eq!(form("\u{455}\u{430}l\u{430}k"), "salak");
    assert_eq!(form("sp\u{430}m"), "spam");
    assert_eq!(form("\u{3bf}\u{3c1}en"), "open");
    assert_eq!(form("\u{421}\u{410}\u{422}"), "cat");
}

#[test]
fn runs_collapse_and_keep_their_counts() {
    let normalized = Normalized::of("saaaalak");
    assert_eq!(normalized.folded(), "salak");
    let runs: Vec<u32> = normalized.units().iter().map(|unit| unit.run).collect();
    assert_eq!(runs, [1, 4, 1, 1, 1]);
    // Every run of separators is one unit, and an entry keeps no
    // separators at its ends.
    assert_eq!(Normalized::of("a,  b").folded(), "a b");
    assert_eq!(form("  bad word!  "), "bad word");
    assert_eq!(entry_form("!!!"), None);
}

#[test]
fn a_word_entry_never_matches_inside_a_longer_word() {
    assert_eq!(
        mask(vec![term("spam", false)], "spam spammer antispam spam!"),
        "*** spammer antispam ***!"
    );
    assert_eq!(
        mask(vec![term("am", false)], "am ama bam am"),
        "*** ama bam ***"
    );
    // Two words match across any run of separators.
    assert_eq!(
        mask(vec![term("hate speech", false)], "no hate,  speech here"),
        "no *** here"
    );
}

#[test]
fn a_prefix_entry_matches_suffixed_forms() {
    assert_eq!(
        mask(vec![term("salak", true)], "salaklar ve salak, ama asalak"),
        "***lar ve ***, ama asalak"
    );
    assert_eq!(mask(vec![term("salak", true)], "SALAKLIK"), "***LIK");
}

#[test]
fn a_text_run_needs_at_least_the_entry_run() {
    // "as" is not "ass", but a longer run or its leetspeak is.
    assert_eq!(
        mask(vec![term("ass", false)], "as ass asss a$$"),
        "as *** *** ***"
    );
    assert_eq!(
        mask(vec![term("salak", false)], "saaaalak saalak"),
        "*** ***"
    );
}

#[test]
fn matches_map_back_through_folded_and_stripped_characters() {
    // A zero-width space and a combining accent inside the word, and a
    // trailing accent, are masked with it.
    assert_eq!(
        mask(vec![term("spam", false)], "x S\u{200b}PA\u{301}M\u{301} y"),
        "x *** y"
    );
    // Fullwidth and Cyrillic letters.
    assert_eq!(
        mask(
            vec![term("spam", false)],
            "\u{ff53}\u{ff50}\u{ff41}\u{ff4d} and sp\u{430}m"
        ),
        "*** and ***"
    );
    // A dotted capital I decomposes into an I and a dropped mark, and maps
    // back to its one character.
    assert_eq!(mask(vec![term("iki", false)], "\u{130}K\u{130}!"), "***!");
    // Overlapping and touching ranges merge into one mask.
    let masked =
        |text, ranges: &[(usize, usize)]| super::super::text_refs::compose(text, ranges, &[]).0;
    assert_eq!(masked("abcdef", &[(1, 3), (2, 4), (5, 6)]), "a***e***");
    assert_eq!(masked("abcdef", &[(0, 2), (2, 3)]), "***def");
}

#[test]
fn every_matching_entry_reports_its_action_and_label() {
    let matcher = Matcher::build(vec![
        FilterTerm {
            text: "spam",
            prefix: false,
            action: RoomWordFilterAction::BLOCK,
            label: "spam".to_owned(),
        },
        FilterTerm {
            text: "sp4m",
            prefix: true,
            action: RoomWordFilterAction::HOLD,
            label: "sp4m*".to_owned(),
        },
    ]);
    let found = matcher.find(&Normalized::of("SPAM"));
    let mut labels: Vec<(&str, RoomWordFilterAction)> = found
        .iter()
        .map(|hit| (hit.label.as_str(), hit.action))
        .collect();
    labels.sort_by_key(|(label, _)| *label);
    assert_eq!(
        labels,
        [
            ("sp4m*", RoomWordFilterAction::HOLD),
            ("spam", RoomWordFilterAction::BLOCK)
        ]
    );
    assert!(
        Matcher::build(Vec::new())
            .find(&Normalized::of("spam"))
            .is_empty()
    );
}

#[test]
fn presets_skip_their_exclusions() {
    let english = presets::words(RoomWordFilterPresetList::ENGLISH);
    let turkish = presets::words(RoomWordFilterPresetList::TURKISH);
    assert!(english.len() > 300, "{}", english.len());
    assert!(turkish.len() > 500, "{}", turkish.len());
    assert!(english.iter().any(|word| word == "bullshit"));
    assert!(turkish.iter().any(|word| word == "salak"));
    for excluded in ["xx", "nsfw", "suck", "sex", "sexy", "scat", "tit", "butt"] {
        // Compared with their runs: `xxx` stays, since "xx" (kisses) is a shorter run.
        assert!(
            !english
                .iter()
                .any(|word| entry_form(word) == entry_form(excluded)),
            "{excluded}"
        );
    }
    for excluded in [
        "am", "ana", "mal", "ag", "cim", "pic", "oc", "emi", "sie", "cif", "amm", "siki", "sikti",
        "sikip", "sikici", "cikar", "yaram", "anam", "anan", "anana", "anasi", "meme", "allah",
    ] {
        assert!(
            !turkish
                .iter()
                .any(|word| entry_form(word) == entry_form(excluded)),
            "{excluded}"
        );
    }
    // Every word is trimmed, and each form is listed once.
    for word in english.iter().chain(turkish) {
        assert_eq!(word.trim(), word);
    }
    let mut forms: Vec<_> = turkish.iter().map(|word| entry_form(word)).collect();
    let listed = forms.len();
    forms.sort();
    forms.dedup();
    assert_eq!(forms.len(), listed);
}

/// A 16 KiB message against 1,000 entries and both built-in lists: one
/// matcher build and one pass stay well inside a debug build's budget.
#[test]
fn a_sixteen_kib_message_against_a_full_filter_stays_fast() {
    let entries: Vec<String> = (0..1_000).map(|index| format!("badword{index}x")).collect();
    let mut terms: Vec<FilterTerm<'_>> = entries
        .iter()
        .enumerate()
        .map(|(index, text)| term(text, index.is_multiple_of(2)))
        .collect();
    for list in [
        RoomWordFilterPresetList::ENGLISH,
        RoomWordFilterPresetList::TURKISH,
    ] {
        terms.extend(presets::words(list).iter().map(|word| term(word, false)));
    }
    let mut text = String::new();
    let mut index = 0;
    while text.len() < 16 * 1024 - 32 {
        text.push_str(["hello there ", "saaalak ", "badword17x ", "ok, fine. "][index % 4]);
        index += 1;
    }

    let started = Instant::now();
    let matcher = Matcher::build(terms);
    let found = matcher.find(&Normalized::of(&text));
    let elapsed = started.elapsed();

    assert!(found.iter().any(|hit| hit.label == "badword17x"));
    assert!(found.iter().any(|hit| hit.label == "salak"));
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
}
