//! The word filter's text normalization (test round 1, T34): the one form a
//! message's text and every entry are compared in, so a disguised word
//! matches what the entry names.
//!
//! Each character of the original folds, on its own, to zero or more
//! characters:
//!
//! - zero-width and format characters (the soft hyphen, the zero-width
//!   space and joiners, direction marks, variation selectors, tags) fold to
//!   nothing;
//! - common confusables -- Cyrillic and Greek letters that look like Latin
//!   ones -- fold to those Latin letters;
//! - Unicode compatibility decomposition (NFKD) splits each character, and
//!   its combining marks are dropped: that folds fullwidth and styled forms
//!   and every diacritic (c with a cedilla to c, g with a breve to g, o and u
//!   with a diaeresis to o and u, s with a cedilla to s), NFKC's forms
//!   included, since the marks it would compose again are dropped anyway;
//! - lowercase, then Turkish-aware: the dotless i (U+0131) folds to `i`, so
//!   `I`, the dotless i, the dotted capital I (U+0130) and `i` all read as
//!   `i`;
//! - leetspeak: `0` `o`, `1` `i`, `3` `e`, `4` `a`, `5` `s`, `7` `t`, `@`
//!   `a`, `$` `s`;
//! - anything that is then no letter or digit is a separator, one space.
//!
//! A run of one folded character collapses to one [`Unit`] that counts the
//! run, so "saaaalak" and "salak" share the characters `salak`. A matcher
//! compares the characters, then requires each of the text's runs to be at
//! least the entry's: "saaaalak" matches `salak`, and "ass" matches `ass`,
//! but "as" does not, as a plain collapse would have it.
//!
//! Every unit keeps the byte range of the original characters it folded
//! from, so a match maps back onto the original text for masking.

use unicode_normalization::char::{decompose_compatible, is_combining_mark};

/// What every character that is no letter or digit folds to.
pub(super) const SEPARATOR: char = ' ';

/// One run of one folded character: the character, how many times it
/// repeats, and the byte range of the original characters it folded from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Unit {
    pub(super) character: char,
    pub(super) run: u32,
    pub(super) start: usize,
    pub(super) end: usize,
}

/// A text in the filter's form (see the module doc): its units, and their
/// characters as one string a matcher searches, with each unit's byte
/// offset there.
#[derive(Debug)]
pub(super) struct Normalized {
    folded: String,
    units: Vec<Unit>,
    offsets: Vec<usize>,
}

impl Normalized {
    /// `text` in the filter's form. A character that folds to nothing joins
    /// the unit before it, so a mask covers a mark or zero-width character
    /// that trails a match too.
    pub(super) fn of(text: &str) -> Self {
        let mut units: Vec<Unit> = Vec::new();
        for (start, original) in text.char_indices() {
            let end = start + original.len_utf8();
            let mut emitted = false;
            fold(original, &mut |character| {
                emitted = true;
                match units.last_mut() {
                    Some(last) if last.character == character => {
                        last.run = last.run.saturating_add(1);
                        last.end = end;
                    }
                    _ => units.push(Unit {
                        character,
                        run: 1,
                        start,
                        end,
                    }),
                }
            });
            if !emitted && let Some(last) = units.last_mut() {
                last.end = end;
            }
        }
        let mut folded = String::with_capacity(units.len());
        let mut offsets = Vec::with_capacity(units.len());
        for unit in &units {
            offsets.push(folded.len());
            folded.push(unit.character);
        }
        Self {
            folded,
            units,
            offsets,
        }
    }

    /// The units' characters, one each: what a matcher searches.
    pub(super) fn folded(&self) -> &str {
        &self.folded
    }

    pub(super) fn units(&self) -> &[Unit] {
        &self.units
    }

    /// The units a match of [`Self::folded`]'s bytes `start..end` covers, as
    /// the index of its first and one past its last: `None` for bytes that do
    /// not fall on unit boundaries.
    pub(super) fn unit_range(&self, start: usize, end: usize) -> Option<(usize, usize)> {
        let first = self.offsets.binary_search(&start).ok()?;
        let last = if end == self.folded.len() {
            self.units.len()
        } else {
            self.offsets.binary_search(&end).ok()?
        };
        (first < last).then_some((first, last))
    }

    /// Whether unit `index` is a separator; past either end counts as one.
    pub(super) fn separates(&self, index: usize) -> bool {
        self.units
            .get(index)
            .is_none_or(|unit| unit.character == SEPARATOR)
    }
}

/// An entry in the filter's form: its characters and runs, with the
/// separators at either end left out. `None` for an entry with no letter or
/// digit left.
pub(super) fn entry_form(text: &str) -> Option<(String, Vec<u32>)> {
    let normalized = Normalized::of(text);
    let units = normalized.units();
    let first = units.iter().position(|unit| unit.character != SEPARATOR)?;
    let last = units.iter().rposition(|unit| unit.character != SEPARATOR)?;
    let units = &units[first..=last];
    Some((
        units.iter().map(|unit| unit.character).collect(),
        units.iter().map(|unit| unit.run).collect(),
    ))
}

/// Every character `original` folds to, in order (see the module doc).
fn fold(original: char, emit: &mut impl FnMut(char)) {
    if ignorable(original) {
        return;
    }
    decompose_compatible(confusable(original), |decomposed| {
        if is_combining_mark(decomposed) {
            return;
        }
        for lowered in confusable(decomposed).to_lowercase() {
            if !is_combining_mark(lowered) {
                emit(classify(lowered));
            }
        }
    });
}

/// Whether `character` is a zero-width or format character, which folds to
/// nothing.
fn ignorable(character: char) -> bool {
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

/// The Latin letter a Cyrillic or Greek look-alike reads as, lowercase;
/// every other character as it is.
fn confusable(character: char) -> char {
    match character {
        // Cyrillic.
        '\u{0430}' | '\u{0410}' => 'a',
        '\u{0432}' | '\u{0412}' => 'b',
        '\u{0441}' | '\u{0421}' => 'c',
        '\u{0501}' | '\u{0500}' => 'd',
        '\u{0435}' | '\u{0415}' => 'e',
        '\u{043D}' | '\u{041D}' | '\u{04BB}' | '\u{04BA}' => 'h',
        '\u{0456}' | '\u{0406}' => 'i',
        '\u{0458}' | '\u{0408}' => 'j',
        '\u{043A}' | '\u{041A}' => 'k',
        '\u{04CF}' | '\u{04C0}' => 'l',
        '\u{043C}' | '\u{041C}' => 'm',
        '\u{043E}' | '\u{041E}' => 'o',
        '\u{0440}' | '\u{0420}' => 'p',
        '\u{051B}' | '\u{051A}' => 'q',
        '\u{0455}' | '\u{0405}' => 's',
        '\u{0442}' | '\u{0422}' => 't',
        '\u{051D}' | '\u{051C}' => 'w',
        '\u{0445}' | '\u{0425}' => 'x',
        '\u{0443}' | '\u{0423}' => 'y',
        // Greek.
        '\u{03B1}' | '\u{0391}' => 'a',
        '\u{03B2}' | '\u{0392}' => 'b',
        '\u{03B5}' | '\u{0395}' => 'e',
        '\u{0397}' => 'h',
        '\u{03B9}' | '\u{0399}' => 'i',
        '\u{03BA}' | '\u{039A}' => 'k',
        '\u{039C}' => 'm',
        '\u{03B7}' | '\u{039D}' => 'n',
        '\u{03BF}' | '\u{039F}' => 'o',
        '\u{03C1}' | '\u{03A1}' => 'p',
        '\u{03C4}' | '\u{03A4}' => 't',
        '\u{03C5}' => 'u',
        '\u{03BD}' => 'v',
        '\u{03C9}' => 'w',
        '\u{03C7}' | '\u{03A7}' => 'x',
        '\u{03B3}' | '\u{03A5}' => 'y',
        '\u{0396}' => 'z',
        other => other,
    }
}

/// A lowercased character's final form: the dotless i and leetspeak folded,
/// and anything that is no letter or digit a separator.
fn classify(character: char) -> char {
    let character = match character {
        '\u{0131}' | '1' => 'i',
        '0' => 'o',
        '3' => 'e',
        '4' | '@' => 'a',
        '5' | '$' => 's',
        '7' => 't',
        other => other,
    };
    if character.is_alphanumeric() {
        character
    } else {
        SEPARATOR
    }
}
