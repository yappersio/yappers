//! The word filter's matcher (test round 1, T34): one Aho-Corasick automaton
//! over every entry's filter form (`super::normalize`), run once over a
//! text's form, then each hit checked against its entries' runs and word
//! boundaries and mapped back onto the original text's bytes.
//!
//! A `WORD` entry matches where a separator, or the text's start, comes
//! before it and a separator, or the text's end, comes after it, so it never
//! matches inside a longer word; a `PREFIX` entry needs the boundary before
//! it only, so `salak*` matches "salaklar".

use std::collections::BTreeMap;

use aho_corasick::AhoCorasick;
use hub_core::room_scoped_control::RoomWordFilterAction;

use super::normalize::{Normalized, entry_form};

/// One entry as a matcher takes it: its text, whether it matches a word's
/// start, what a match does, and the label a match reports.
pub(super) struct FilterTerm<'a> {
    pub(super) text: &'a str,
    pub(super) prefix: bool,
    pub(super) action: RoomWordFilterAction,
    pub(super) label: String,
}

/// One entry of one automaton pattern: the runs its form needs.
#[derive(Debug)]
struct CompiledTerm {
    runs: Vec<u32>,
    prefix: bool,
    action: RoomWordFilterAction,
    label: String,
}

impl CompiledTerm {
    /// Whether the entry matches units `first..end` of `text`, whose
    /// characters the automaton found equal to its form.
    fn fits(&self, text: &Normalized, first: usize, end: usize) -> bool {
        let starts_word = first == 0 || text.separates(first - 1);
        let ends_word = self.prefix || text.separates(end);
        starts_word
            && ends_word
            && self
                .runs
                .iter()
                .zip(&text.units()[first..end])
                .all(|(needed, unit)| unit.run >= *needed)
    }
}

/// One match: the original text's bytes it covers, and the entry's action
/// and label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FilterMatch {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) action: RoomWordFilterAction,
    pub(super) label: String,
}

/// A compiled set of entries (see the module doc).
#[derive(Debug)]
pub(super) struct Matcher {
    automaton: Option<AhoCorasick>,
    /// Per automaton pattern, the entries whose form it is.
    patterns: Vec<Vec<CompiledTerm>>,
}

impl Matcher {
    /// Compiles `terms`; one whose form keeps no letter or digit is left out.
    pub(super) fn build<'a>(terms: impl IntoIterator<Item = FilterTerm<'a>>) -> Self {
        let mut by_form: BTreeMap<String, Vec<CompiledTerm>> = BTreeMap::new();
        for term in terms {
            let Some((form, runs)) = entry_form(term.text) else {
                continue;
            };
            by_form.entry(form).or_default().push(CompiledTerm {
                runs,
                prefix: term.prefix,
                action: term.action,
                label: term.label,
            });
        }
        let (forms, patterns): (Vec<String>, Vec<Vec<CompiledTerm>>) = by_form.into_iter().unzip();
        let automaton = if forms.is_empty() {
            None
        } else {
            AhoCorasick::new(&forms).ok()
        };
        Self {
            automaton,
            patterns,
        }
    }

    /// Every match in `text`, in the order the automaton reports its hits.
    pub(super) fn find(&self, text: &Normalized) -> Vec<FilterMatch> {
        let Some(automaton) = &self.automaton else {
            return Vec::new();
        };
        let units = text.units();
        let mut found = Vec::new();
        for hit in automaton.find_overlapping_iter(text.folded()) {
            let Some((first, end)) = text.unit_range(hit.start(), hit.end()) else {
                continue;
            };
            for term in &self.patterns[hit.pattern().as_usize()] {
                if term.fits(text, first, end) {
                    found.push(FilterMatch {
                        start: units[first].start,
                        end: units[end - 1].end,
                        action: term.action,
                        label: term.label.clone(),
                    });
                }
            }
        }
        found
    }
}

/// `text` with every byte range of `matches` -- merged where they overlap
/// or touch -- replaced by `***`.
pub(super) fn masked(text: &str, matches: &[(usize, usize)]) -> String {
    let mut ranges = matches.to_vec();
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (start, end) in merged {
        out.push_str(&text[at..start]);
        out.push_str("***");
        at = end;
    }
    out.push_str(&text[at..]);
    out
}
