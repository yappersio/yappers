//! Text from a script or a package shown to the operator (log lines, manifest fields): control,
//! bidirectional and other invisible format characters are dropped, so a line cannot reorder or
//! hide what the operator reads.

/// Whether `c` is a Unicode format character (general category Cf), the bidirectional
/// controls among them, or a control character other than tab.
fn invisible(c: char) -> bool {
    if c.is_control() {
        return c != '\t';
    }
    matches!(
        c,
        '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

/// `text` without invisible characters, cut at `max_chars`.
#[must_use]
pub fn clean(text: &str, max_chars: usize) -> String {
    text.chars()
        .filter(|c| !invisible(*c))
        .take(max_chars)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bidi_format_and_control_characters_are_dropped() {
        let line = "ok\u{202E}gnp.exe\u{2066}x\u{200B}y\u{FEFF}\u{7}\tz\u{E0041}";
        assert_eq!(clean(line, 100), "okgnp.exexy\tz");
        assert_eq!(clean("é漢😀", 100), "é漢😀");
        assert_eq!(clean("abcdef", 3), "abc");
    }
}
