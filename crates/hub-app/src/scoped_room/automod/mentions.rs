//! AutoMod's mention count (2026-11-27): the distinct `@name` tokens a
//! message carries, folded for case and accents. The protocol has no mention
//! entity -- mentions are text -- so this counts what is written, once per
//! distinct name, never a role lookup.

use std::collections::BTreeSet;

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// The longest token after `@` this counts; a longer run is not a name.
const MAX_MENTION_CHARS: usize = 64;

/// The distinct mentions in `text`, folded.
#[must_use]
pub(super) fn mentions(text: &str) -> BTreeSet<String> {
    let characters: Vec<char> = text.chars().collect();
    let mut found = BTreeSet::new();
    let mut index = 0;
    while index < characters.len() {
        if characters[index] != '@' {
            index += 1;
            continue;
        }
        if index > 0 {
            let before = characters[index - 1];
            if before.is_alphanumeric() || before == '_' || before == '.' {
                index += 1;
                continue;
            }
        }
        let mut end = index + 1;
        while end < characters.len() && end - index <= MAX_MENTION_CHARS {
            let character = characters[end];
            if character.is_alphanumeric() || character == '_' || character == '-' {
                end += 1;
            } else {
                break;
            }
        }
        let token: String = characters[index + 1..end].iter().collect();
        if token.chars().count() >= 2 {
            found.insert(fold(&token));
        }
        index = end.max(index + 1);
    }
    found
}

/// The number of distinct mentions in `text`.
#[must_use]
pub(super) fn count(text: &str) -> usize {
    mentions(text).len()
}

fn fold(value: &str) -> String {
    value
        .nfd()
        .filter(|character| !is_combining_mark(*character))
        .flat_map(char::to_lowercase)
        .collect()
}
