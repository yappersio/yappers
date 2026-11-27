//! The one set of invisible and direction-changing characters the app folds
//! away from user text: zero-width marks and joiners, bidi embeddings,
//! overrides and isolates, variation selectors and tag characters. The word
//! filter folds them to nothing when it matches, and host chrome drops them
//! from app-supplied lines ([`display_safe`]); the desktop UI's name matcher
//! (`features/people/nameMatch.ts`, `INVISIBLE`) keeps the same set.

/// Whether `character` is a zero-width, format or direction character.
#[must_use]
pub const fn is_invisible_or_direction(character: char) -> bool {
    matches!(
        character,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

/// Whether `character` is a bidirectional control: a mark, embedding, override or isolate
/// that can make a name render as different text from its code points.
#[must_use]
pub const fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// `text` as host chrome shows it: control characters become spaces and
/// invisible or direction characters are dropped. Never longer than `text`.
#[must_use]
pub fn display_safe(text: &str) -> String {
    text.chars()
        .filter(|character| !is_invisible_or_direction(*character))
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_and_isolates_are_dropped_and_controls_become_spaces() {
        assert_eq!(display_safe("Chess\u{202E}cod.exe"), "Chesscod.exe");
        assert_eq!(display_safe("a\u{2066}b\u{2069}c\u{200F}"), "abc");
        assert_eq!(display_safe("line\nbreak\t"), "line break ");
        assert_eq!(display_safe("Şahmat ♟"), "Şahmat ♟");
    }

    #[test]
    fn bidi_controls_are_named_without_calling_ordinary_joiners_unsafe() {
        for control in [
            '\u{061C}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202E}', '\u{2066}',
        ] {
            assert!(is_bidi_control(control), "{control:?}");
        }
        assert!(
            !is_bidi_control('\u{200D}'),
            "an emoji joiner is not a bidi control"
        );
        assert!(!is_bidi_control('A'));
    }
}
