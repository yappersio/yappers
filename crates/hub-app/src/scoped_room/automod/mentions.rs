//! AutoMod's mention count (2026-11-27): the distinct `@name` tokens a
//! message carries, folded for case and accents. The protocol has no mention
//! entity -- mentions are text -- so this counts what is written, once per
//! distinct name, never a role lookup.

use std::collections::BTreeSet;

use super::super::text_refs::{ScopedTextReferenceTarget, ShownRef};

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

/// External findings 5, B10: the number of distinct people and roles a message with the wire
/// text `text` and the usable references `refs` names: each person or role a reference names
/// once, whatever its span reads, and each distinct `@name` written outside the references'
/// spans once. A reference to a role that stands no more counts on its own.
#[must_use]
pub(super) fn count_with_refs(text: &str, refs: &[ShownRef]) -> usize {
    let mut named = BTreeSet::new();
    let mut unknown_roles = 0_usize;
    let mut outside = String::with_capacity(text.len());
    let mut at = 0;
    for reference in refs {
        let key = match reference.target {
            ScopedTextReferenceTarget::Member { account_id, .. } => *account_id.as_bytes(),
            ScopedTextReferenceTarget::Role { role_id } => *role_id.as_bytes(),
            ScopedTextReferenceTarget::UnknownRole => {
                unknown_roles += 1;
                [0; 32]
            }
            ScopedTextReferenceTarget::Channel { .. }
            | ScopedTextReferenceTarget::UnknownChannel => continue,
        };
        if key != [0; 32] {
            named.insert(key);
        }
        if let Some(before) = text.get(at..reference.start) {
            outside.push_str(before);
            outside.push(' ');
        }
        at = reference.end.max(at);
    }
    outside.push_str(text.get(at..).unwrap_or_default());
    named.len() + unknown_roles + count(&outside)
}

fn fold(value: &str) -> String {
    value
        .nfd()
        .filter(|character| !is_combining_mark(*character))
        .flat_map(char::to_lowercase)
        .collect()
}
