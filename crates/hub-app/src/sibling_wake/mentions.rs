/// Lower case without the accents of Latin letters, the Turkish dotless i as i, whitespace runs
/// folded to one space. The webview folds with full Unicode decomposition; this covers the
/// letters names are written with here.
fn fold(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut space = false;
    for character in value.trim().chars().flat_map(char::to_lowercase) {
        if character.is_whitespace() {
            space = true;
            continue;
        }
        if ('\u{300}'..='\u{36f}').contains(&character) {
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        out.push(match character {
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'è'..='ë' | 'ē' | 'ę' | 'ě' => 'e',
            'ì'..='ï' | 'ı' | 'ī' | 'į' => 'i',
            'ğ' => 'g',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
            'ş' | 'ś' | 'š' => 's',
            'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ž' | 'ź' | 'ż' => 'z',
            other => other,
        });
    }
    out
}

fn word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// Whether `text` mentions `name`: "@name" at word boundaries, case and accents aside.
pub fn mentions_name(text: &str, name: &str) -> bool {
    let target = fold(name);
    if target.chars().count() < 2 {
        return false;
    }
    let haystack = fold(text);
    let needle = format!("@{target}");
    let mut from = 0;
    while let Some(found) = haystack[from..].find(&needle) {
        let at = from + found;
        let before = haystack[..at].chars().next_back();
        let after = haystack[at + needle.len()..].chars().next();
        if !before.is_some_and(|c| word(c) || c == '.') && !after.is_some_and(word) {
            return true;
        }
        from = at + 1;
        while !haystack.is_char_boundary(from) {
            from += 1;
        }
    }
    false
}
