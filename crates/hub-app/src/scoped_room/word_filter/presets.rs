//! The built-in word lists a Space's word filter switches on (test round 1,
//! T34 and T37): `crates/hub-app/data/profanity/`, shipped unmodified, whose
//! README names the sources, licences and the entries skipped here. A rule
//! never carries their words, only which list is on, so every member reads
//! the same words from its own copy.

use std::{collections::BTreeSet, sync::OnceLock};

use hub_core::room_scoped_control::RoomWordFilterPresetList;

use super::normalize::entry_form;

const ENGLISH: &str = include_str!("../../../data/profanity/en-ldnoobw.txt");
const TURKISH_LDNOOBW: &str = include_str!("../../../data/profanity/tr-ldnoobw.txt");
const TURKISH_OOGUZ: &str = include_str!("../../../data/profanity/tr-ooguz.txt");

/// The English list's entries that are everyday words too, skipped (the
/// README's "Exclusions").
const ENGLISH_EXCLUDED: [&str; 8] = ["xx", "nsfw", "suck", "sex", "sexy", "scat", "tit", "butt"];

/// The Turkish lists' entries that are everyday words, in either language,
/// skipped (the README's "Exclusions"): `oc` is also written with a
/// c-cedilla, in either case. The second row holds the words that folding
/// `ı` to `i` turns into everyday ones (`sıkı`, `sıktı`, `sıkıp`, `sıkıcı`,
/// `çıkar`), family words, `yaram` ("my wound"), `meme` and `allah`.
const TURKISH_EXCLUDED: [&str; 25] = [
    "am", "ana", "mal", "ag", "cim", "pic", "oc", "o\u{e7}", "O\u{c7}", "emi", "sie", "cif", "amm",
    "siki", "sikti", "sikip", "sikici", "cikar", "yaram", "anam", "anan", "anana", "anasi", "meme",
    "allah",
];

/// `list`'s words, each once, in list order: every line trimmed, blank ones,
/// those whose filter form an exclusion shares and repeats of one form
/// skipped. Read once per process.
pub(super) fn words(list: RoomWordFilterPresetList) -> &'static [String] {
    static ENGLISH_WORDS: OnceLock<Vec<String>> = OnceLock::new();
    static TURKISH_WORDS: OnceLock<Vec<String>> = OnceLock::new();
    if list == RoomWordFilterPresetList::TURKISH {
        TURKISH_WORDS.get_or_init(|| collect(&[TURKISH_LDNOOBW, TURKISH_OOGUZ], &TURKISH_EXCLUDED))
    } else {
        ENGLISH_WORDS.get_or_init(|| collect(&[ENGLISH], &ENGLISH_EXCLUDED))
    }
}

fn collect(sources: &[&str], excluded: &[&str]) -> Vec<String> {
    let excluded: BTreeSet<(String, Vec<u32>)> = excluded
        .iter()
        .filter_map(|word| entry_form(word))
        .collect();
    let mut seen = BTreeSet::new();
    let mut words = Vec::new();
    for line in sources.iter().flat_map(|source| source.lines()) {
        let word = line.trim();
        let Some(form) = entry_form(word) else {
            continue;
        };
        if !excluded.contains(&form) && seen.insert(form) {
            words.push(word.to_owned());
        }
    }
    words
}
