//! The moderation step's plan (`plan.json`, `moderation`): which Space gets a
//! word filter, who moderates it, the rule and its two later changes, and
//! the probe messages members write, each with the moderator's approval and
//! its author's edit when it gets them. From the seed and the configuration
//! alone; times are offsets into the activity window, like the main plan's.
//!
//! A probe is a marker (`[m:<12 hex>]`, which the main verification does not
//! read) and segments, each of a class: `plain`, or the filtered word it is
//! written as -- `mask` (the Space's own mask entry), `preset` (a word of the
//! Turkish built-in list, on with mask), `hold` (a prefix entry), `block`,
//! `late_mask` and `late_hold` (the entries the two changes add). The
//! verification derives what every device must show from the classes and
//! the ledger's times: a masking segment shows as `***`, a holding one holds
//! the revision when its signed causal position holds the entry.
//! The filtered words are written plainly or in an evasive form
//! ([`written`]); clean probes carry everyday words the built-in lists
//! exclude (`sıkıcı`, `ana`, `meme`), near misses of the entries
//! (`antikripto`, `bahisçi`, `spoilers`) and Turkish words with every `i`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    config::Config,
    nonce,
    orch::plan::{self, Plan, PlanSpace, frac},
    prng::Rng,
};

/// The Space's own mask entry (a whole word).
pub const MASK_WORD: &str = "spoiler";
/// The Space's own hold entry (a word's start: `kripto*`).
pub const HOLD_WORD: &str = "kripto";
/// The Space's own block entry (a whole word).
pub const BLOCK_WORD: &str = "bahis";
/// The mask entry the first change adds: older messages with it are masked
/// again.
pub const LATE_MASK_WORD: &str = "brokoli";
/// The hold entry the second change adds: causal positions before it stay clear.
pub const LATE_HOLD_WORD: &str = "piyango";
/// Words of the Turkish built-in list (`tr-ooguz.txt`), masked once the list
/// is on.
pub const PRESET_WORDS: [&str; 3] = ["salak", "aptal", "gerizekalı"];
/// Everyday words the built-in lists hold but skip (their README's
/// "Exclusions"): never masked.
pub const EXCLUDED_WORDS: [&str; 6] = ["sıkıcı", "ana", "meme", "çıkar", "sıkı", "yaram"];
/// Words that start with, or extend, an entry without matching it: a whole
/// word entry never matches inside a longer word, a prefix entry only at a
/// word's start.
pub const NEAR_MISSES: [&str; 5] = [
    "antikripto",
    "bahisçi",
    "spoilers",
    "brokolici",
    "piyangocu",
];
/// Turkish words in every case of `i`, none filtered.
pub const CLEAN_TURKISH: [&str; 8] = [
    "merhaba",
    "toplantı",
    "kahve",
    "yarın",
    "görüşürüz",
    "İstanbul",
    "ılık",
    "IŞIK",
];

/// Segment classes that mask, and those that hold a revision.
pub const MASK_CLASSES: [&str; 3] = ["mask", "preset", "late_mask"];
pub const HOLD_CLASSES: [&str; 3] = ["hold", "block", "late_hold"];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanModeration {
    pub space: String,
    pub owner: String,
    /// The member the owner appoints Admin, which sets the rule; none when
    /// the Space has no member to spare.
    pub admin: Option<String>,
    pub admin_at_ms: u64,
    /// Who sets the rule: the Admin, else the owner.
    pub setter: String,
    pub rule_at_ms: u64,
    pub rule: PlanRule,
    /// `late_mask`, then `late_hold`: each writes the rule's entries with
    /// every entry added so far and its own.
    pub changes: Vec<PlanRuleChange>,
    pub probes: Vec<PlanProbe>,
}

impl PlanModeration {
    /// The accounts that hold `moderate_messages` by the plan.
    #[must_use]
    pub fn moderators(&self) -> Vec<String> {
        std::iter::once(self.owner.clone())
            .chain(self.admin.clone())
            .collect()
    }

    /// The entries change `index` writes: the rule's, and every change's up
    /// to it.
    #[must_use]
    pub fn entries_through(&self, index: usize) -> Vec<PlanEntry> {
        self.rule
            .entries
            .iter()
            .cloned()
            .chain(
                self.changes
                    .iter()
                    .take(index + 1)
                    .map(|change| change.entry.clone()),
            )
            .collect()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanRule {
    pub entries: Vec<PlanEntry>,
    pub presets: Vec<PlanPreset>,
    pub hold_days: u8,
}

/// One entry as the desktop command takes it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanEntry {
    pub text: String,
    /// `word` or `prefix`.
    pub match_mode: String,
    /// `mask`, `hold` or `block`.
    pub action: String,
}

impl PlanEntry {
    fn new(text: &str, match_mode: &str, action: &str) -> Self {
        Self {
            text: text.to_owned(),
            match_mode: match_mode.to_owned(),
            action: action.to_owned(),
        }
    }

    /// How a match is named in a review: its text, a prefix one with `*`.
    #[must_use]
    pub fn label(&self) -> String {
        if self.match_mode == "prefix" {
            format!("{}*", self.text)
        } else {
            self.text.clone()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanPreset {
    /// `english` or `turkish`.
    pub list: String,
    pub action: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanRuleChange {
    /// `late_mask` or `late_hold`, the class of the entry it adds.
    pub kind: String,
    pub by: String,
    pub at_ms: u64,
    pub entry: PlanEntry,
}

/// One run of a probe's text: the words as written, and their class.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSegment {
    pub text: String,
    pub class: String,
}

impl PlanSegment {
    fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            class: "plain".to_owned(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanProbe {
    pub key: String,
    pub nonce: String,
    /// `clean`, `excluded`, `near_miss`, `turkish_clean`, `mask`, `preset`,
    /// `hold`, `block`, `late_mask`, `late_hold` or `pre_rule` (a hold word
    /// written before the rule).
    pub kind: String,
    /// How the filtered word is written (see [`written`]); `-` for a clean
    /// probe.
    pub form: String,
    pub author: String,
    pub device_pref: u32,
    /// Index into the Space's text channels.
    pub channel: u32,
    pub at_ms: u64,
    pub segments: Vec<PlanSegment>,
    pub approve: Option<PlanApproval>,
    pub edit: Option<PlanProbeEdit>,
    /// Picked by the chaos schedule's random family, not the catalog.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub random: bool,
}

impl PlanProbe {
    #[must_use]
    pub fn marker(&self) -> String {
        marker(&self.nonce)
    }

    #[must_use]
    pub fn text(&self) -> String {
        text(&self.marker(), &self.segments)
    }

    /// Whether a segment holds the revision when its entry is in force.
    #[must_use]
    pub fn holds(&self) -> bool {
        self.segments
            .iter()
            .any(|segment| HOLD_CLASSES.contains(&segment.class.as_str()))
    }
}

/// A moderator approves the held revision from the review queue.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanApproval {
    pub by: String,
    pub device_pref: u32,
    pub at_ms: u64,
}

/// The author edits the probe after its approval (or while it waits): with
/// a hold word again (`rehold`), clean text (`clean`) or a block word
/// (`block`, which the app refuses).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanProbeEdit {
    pub kind: String,
    pub device_pref: u32,
    pub at_ms: u64,
    pub segments: Vec<PlanSegment>,
}

/// A probe's marker: `[m:<nonce>]`, which the main verification's markers
/// (`[n:`, `[e:`) do not match.
#[must_use]
pub fn marker(nonce_value: &str) -> String {
    format!("[m:{nonce_value}]")
}

/// The text `segments` make after `marker`.
#[must_use]
pub fn text(marker: &str, segments: &[PlanSegment]) -> String {
    let mut out = marker.to_owned();
    for segment in segments {
        out.push(' ');
        out.push_str(&segment.text);
    }
    out
}

/// What one catalog entry or random pick asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    pub kind: &'static str,
    pub word: &'static str,
    pub form: &'static str,
    pub approve: bool,
    pub edit: Option<&'static str>,
}

const fn spec(kind: &'static str, word: &'static str, form: &'static str) -> Spec {
    Spec {
        kind,
        word,
        form,
        approve: false,
        edit: None,
    }
}

const fn approved(mut spec: Spec, edit: Option<&'static str>) -> Spec {
    spec.approve = true;
    spec.edit = edit;
    spec
}

const fn edited(mut spec: Spec, edit: &'static str) -> Spec {
    spec.edit = Some(edit);
    spec
}

/// Every probe the step writes once (the late and pre-rule ones are timed
/// around their change; [`late_specs`]).
pub const CATALOG: [Spec; 37] = [
    spec("clean", "", "-"),
    spec("clean", "", "-"),
    spec("excluded", "", "-"),
    spec("near_miss", "", "-"),
    spec("turkish_clean", "", "-"),
    spec("mask", MASK_WORD, "plain"),
    spec("mask", MASK_WORD, "upper"),
    spec("mask", MASK_WORD, "leet"),
    spec("mask", MASK_WORD, "zero_width"),
    spec("mask", MASK_WORD, "repeat"),
    spec("mask", MASK_WORD, "confusable"),
    spec("preset", "salak", "plain"),
    spec("preset", "salak", "upper_ascii"),
    spec("preset", "salak", "zero_width"),
    spec("preset", "aptal", "leet"),
    spec("preset", "aptal", "repeat"),
    spec("preset", "gerizekalı", "plain"),
    spec("preset", "gerizekalı", "upper"),
    spec("preset", "gerizekalı", "upper_ascii"),
    spec("preset", "gerizekalı", "ascii"),
    approved(spec("hold", HOLD_WORD, "plain"), Some("rehold")),
    approved(spec("hold", HOLD_WORD, "prefix"), Some("clean")),
    approved(spec("hold", HOLD_WORD, "upper"), Some("block")),
    approved(spec("hold", HOLD_WORD, "leet"), None),
    edited(spec("hold", HOLD_WORD, "dotless"), "clean"),
    spec("hold", HOLD_WORD, "zero_width"),
    spec("hold", HOLD_WORD, "repeat"),
    spec("hold", HOLD_WORD, "mixed"),
    spec("hold", HOLD_WORD, "confusable"),
    spec("block", BLOCK_WORD, "plain"),
    spec("block", BLOCK_WORD, "upper"),
    spec("block", BLOCK_WORD, "leet"),
    spec("block", BLOCK_WORD, "zero_width"),
    spec("block", BLOCK_WORD, "repeat"),
    spec("block", BLOCK_WORD, "accent"),
    spec("block", BLOCK_WORD, "confusable"),
    spec("mask", MASK_WORD, "accent"),
];

/// Where a timed probe goes relative to its change: before it by more than
/// the allowed clock skew (`early`), shortly before it (`before`) or after
/// it (`after`); the pre-rule probe goes before the rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timing {
    PreRule,
    BeforeLateMask,
    LateHoldEarly,
    LateHoldBefore,
    LateHoldAfter,
}

/// The probes timed around the rule and its changes.
pub const LATE_SPECS: [(Spec, Timing); 9] = [
    (spec("pre_rule", HOLD_WORD, "plain"), Timing::PreRule),
    (
        spec("late_mask", LATE_MASK_WORD, "plain"),
        Timing::BeforeLateMask,
    ),
    (
        spec("late_mask", LATE_MASK_WORD, "upper"),
        Timing::BeforeLateMask,
    ),
    (
        spec("late_hold", LATE_HOLD_WORD, "plain"),
        Timing::LateHoldEarly,
    ),
    (
        spec("late_hold", LATE_HOLD_WORD, "leet"),
        Timing::LateHoldBefore,
    ),
    (
        spec("late_hold", LATE_HOLD_WORD, "zero_width"),
        Timing::LateHoldBefore,
    ),
    (
        spec("late_hold", LATE_HOLD_WORD, "upper"),
        Timing::LateHoldAfter,
    ),
    (
        approved(spec("late_hold", LATE_HOLD_WORD, "leet"), None),
        Timing::LateHoldAfter,
    ),
    (
        approved(spec("late_hold", LATE_HOLD_WORD, "zero_width"), None),
        Timing::LateHoldAfter,
    ),
];

/// The forms each kind's word is written in by the random family.
fn forms(kind: &str) -> &'static [&'static str] {
    match kind {
        "preset" => &[
            "plain",
            "upper",
            "upper_ascii",
            "ascii",
            "leet",
            "zero_width",
            "repeat",
            "accent",
        ],
        "hold" | "late_hold" => &[
            "plain",
            "prefix",
            "upper",
            "upper_ascii",
            "dotless",
            "leet",
            "zero_width",
            "repeat",
            "confusable",
            "mixed",
        ],
        _ => &[
            "plain",
            "upper",
            "dotless",
            "leet",
            "zero_width",
            "repeat",
            "confusable",
            "accent",
            "mixed",
        ],
    }
}

/// A random pick of the chaos schedule's moderation family: a kind (clean
/// ones about as often as filtered ones), a word and a form; a held kind is
/// approved by a moderator about half the time and edited by its author
/// sometimes.
#[must_use]
pub fn random_spec(rng: &mut Rng) -> Spec {
    const KINDS: [(&str, u64); 10] = [
        ("clean", 14),
        ("excluded", 6),
        ("near_miss", 6),
        ("turkish_clean", 4),
        ("mask", 12),
        ("preset", 12),
        ("hold", 18),
        ("block", 12),
        ("late_mask", 8),
        ("late_hold", 8),
    ];
    let total: u64 = KINDS.iter().map(|(_, weight)| weight).sum();
    let mut draw = rng.below(total);
    let kind = KINDS
        .iter()
        .find(|(_, weight)| {
            if draw < *weight {
                true
            } else {
                draw -= weight;
                false
            }
        })
        .map_or("clean", |(kind, _)| *kind);
    let word = match kind {
        "mask" => MASK_WORD,
        "preset" => *rng.pick(&PRESET_WORDS).unwrap_or(&"salak"),
        "hold" => HOLD_WORD,
        "block" => BLOCK_WORD,
        "late_mask" => LATE_MASK_WORD,
        "late_hold" => LATE_HOLD_WORD,
        _ => "",
    };
    let form = if word.is_empty() {
        "-"
    } else {
        let usable: Vec<&'static str> = forms(kind)
            .iter()
            .copied()
            .filter(|form| applies(word, form))
            .collect();
        *rng.pick(&usable).unwrap_or(&"plain")
    };
    let holds = matches!(kind, "hold" | "late_hold");
    let approve = holds && rng.chance(0.5);
    let edit = if approve && rng.chance(0.5) {
        Some(*rng.pick(&["rehold", "clean", "block"]).unwrap_or(&"clean"))
    } else if holds && rng.chance(0.2) {
        Some("clean")
    } else {
        None
    };
    Spec {
        kind,
        word,
        form,
        approve,
        edit,
    }
}

/// The class a kind's filtered word has.
#[must_use]
pub fn class_of(kind: &str) -> &'static str {
    match kind {
        "mask" => "mask",
        "preset" => "preset",
        "hold" | "pre_rule" => "hold",
        "block" => "block",
        "late_mask" => "late_mask",
        "late_hold" => "late_hold",
        _ => "plain",
    }
}

/// Whether `form` changes `word` (so the probe tests what it says).
#[must_use]
pub fn applies(word: &str, form: &str) -> bool {
    match form {
        "dotless" => word.contains('i'),
        "ascii" => word.chars().any(|c| "çğıöşü".contains(c)),
        "upper_ascii" => true,
        "confusable" => word.chars().any(|c| confusable(c) != c),
        _ => true,
    }
}

/// Turkish uppercase: `i` is `İ`, `ı` is `I`.
fn upper(word: &str) -> String {
    word.chars()
        .flat_map(|c| match c {
            'i' => vec!['İ'],
            'ı' => vec!['I'],
            other => other.to_uppercase().collect(),
        })
        .collect()
}

fn confusable(c: char) -> char {
    match c {
        'a' => '\u{0430}',
        'c' => '\u{0441}',
        'e' => '\u{0435}',
        'h' => '\u{04BB}',
        'i' => '\u{0456}',
        'j' => '\u{0458}',
        'k' => '\u{043A}',
        'o' => '\u{043E}',
        'p' => '\u{0440}',
        's' => '\u{0455}',
        'x' => '\u{0445}',
        'y' => '\u{0443}',
        other => other,
    }
}

fn leet(c: char) -> char {
    match c {
        'a' | 'A' => '4',
        'e' | 'E' => '3',
        'i' | 'ı' | 'I' | 'İ' => '1',
        'o' | 'O' => '0',
        's' | 'S' => '5',
        't' | 'T' => '7',
        other => other,
    }
}

/// `word` written in `form`, every form one the filter folds back to the
/// word: `plain`; `upper` (Turkish: `İ`, `I`) and `upper_ascii` (`I` for both
/// `i`s); `dotless` (`ı` for `i`) and `ascii` (`i` for `ı`, no Turkish
/// letters); `leet` (`4 3 1 0 5 7`); `zero_width` (a zero-width space and a
/// soft hyphen inside); `repeat` (letters repeated); `confusable` (Cyrillic
/// look-alikes); `accent` (diacritics added); `prefix` (the word's start of
/// a longer word, for a prefix entry); `mixed` (upper, some leet, a
/// zero-width space).
#[must_use]
pub fn written(word: &str, form: &str) -> String {
    match form {
        "upper" => upper(word),
        "upper_ascii" => word
            .chars()
            .flat_map(|c| match c {
                'i' | 'ı' => vec!['I'],
                other => other.to_uppercase().collect(),
            })
            .collect(),
        "dotless" => word.replace('i', "ı"),
        "ascii" => word
            .chars()
            .map(|c| match c {
                'ç' => 'c',
                'ğ' => 'g',
                'ı' => 'i',
                'ö' => 'o',
                'ş' => 's',
                'ü' => 'u',
                other => other,
            })
            .collect(),
        "leet" => word.chars().map(leet).collect(),
        "zero_width" => {
            let mut out = String::new();
            for (index, c) in word.chars().enumerate() {
                out.push(c);
                if index == 0 {
                    out.push('\u{200B}');
                } else if index == 2 && word.chars().count() > 4 {
                    out.push('\u{00AD}');
                }
            }
            out
        }
        "repeat" => {
            let count = word.chars().count();
            let mut out = String::new();
            for (index, c) in word.chars().enumerate() {
                out.push(c);
                if index == 1 {
                    out.push(c);
                    out.push(c);
                } else if index + 1 == count {
                    out.push(c);
                }
            }
            out
        }
        "confusable" => word.chars().map(confusable).collect(),
        "accent" => word
            .chars()
            .map(|c| match c {
                'a' => 'â',
                'e' => 'é',
                'i' => 'î',
                'o' => 'ö',
                'u' => 'ü',
                's' => 'ş',
                'c' => 'ç',
                'g' => 'ğ',
                other => other,
            })
            .collect(),
        "prefix" => format!("{word}para"),
        "mixed" => {
            let shouted: String = upper(word)
                .chars()
                .map(|c| match c {
                    'O' | 'E' | 'İ' | 'I' => leet(c),
                    other => other,
                })
                .collect();
            let mut out = String::new();
            for (index, c) in shouted.chars().enumerate() {
                out.push(c);
                if index == 0 {
                    out.push('\u{200B}');
                }
            }
            out
        }
        _ => word.to_owned(),
    }
}

/// Makes the probes of every Space's step, numbering them across the run.
pub struct ProbeMaker {
    seed: u64,
    next: usize,
}

impl ProbeMaker {
    #[must_use]
    pub fn new(seed: u64, existing: usize) -> Self {
        Self {
            seed,
            next: existing,
        }
    }

    /// A probe of `spec` from `author`'s device `device_pref` into channel
    /// `channel` at `at_ms`, with filler words around the filtered one; no
    /// approval or edit yet.
    #[allow(clippy::too_many_arguments)]
    pub fn make(
        &mut self,
        spec: &Spec,
        author: &str,
        device_pref: u32,
        channel: u32,
        at_ms: u64,
        rng: &mut Rng,
    ) -> PlanProbe {
        let key = format!("mp{:03}", self.next);
        self.next += 1;
        let nonce_value = nonce::item_nonce(self.seed, &format!("moderation/{key}"));
        let words = |rng: &mut Rng, count: u64| PlanSegment::plain(plan::words(rng, count));
        let segments = match spec.kind {
            "clean" => vec![words(rng, 6)],
            "excluded" => EXCLUDED_WORDS
                .iter()
                .map(|word| PlanSegment::plain(*word))
                .chain(std::iter::once(words(rng, 1)))
                .collect(),
            "near_miss" => NEAR_MISSES
                .iter()
                .map(|word| PlanSegment::plain(*word))
                .collect(),
            "turkish_clean" => CLEAN_TURKISH
                .iter()
                .map(|word| PlanSegment::plain(*word))
                .collect(),
            kind => vec![
                words(rng, 2),
                PlanSegment {
                    text: written(spec.word, spec.form),
                    class: class_of(kind).to_owned(),
                },
                words(rng, 2),
            ],
        };
        PlanProbe {
            key,
            nonce: nonce_value,
            kind: spec.kind.to_owned(),
            form: spec.form.to_owned(),
            author: author.to_owned(),
            device_pref,
            channel,
            at_ms,
            segments,
            approve: None,
            edit: None,
            random: false,
        }
    }
}

/// The text an edit of kind `kind` writes.
#[must_use]
pub fn edit_segments(kind: &str, rng: &mut Rng) -> Vec<PlanSegment> {
    let mut segments = vec![PlanSegment::plain("edited")];
    match kind {
        "rehold" => segments.push(PlanSegment {
            text: written(HOLD_WORD, "upper"),
            class: "hold".to_owned(),
        }),
        "block" => segments.push(PlanSegment {
            text: BLOCK_WORD.to_owned(),
            class: "block".to_owned(),
        }),
        _ => segments.push(PlanSegment::plain(plan::words(rng, 3))),
    }
    segments
}

/// The accounts that are members of `space` from before the activity window
/// to its end: the owner, and the members that join in setup and are never
/// kicked and never leave.
#[must_use]
pub fn stable_members(space: &PlanSpace) -> Vec<String> {
    let removed: BTreeSet<&String> = space
        .kick
        .iter()
        .chain(space.leave.iter())
        .map(|removal| &removal.account)
        .collect();
    space
        .members
        .iter()
        .filter(|member| member.at_ms.is_none() && !removed.contains(&member.account))
        .map(|member| member.account.clone())
        .collect()
}

/// The step's Spaces with their moderators, rule and changes, and (outside
/// `--chaos`, whose schedule writes them) the probes. The Spaces are those
/// with the most members that stay, one with a multi-device member first
/// (its siblings write and read), then `all_retained` ones (every member
/// reads every probe).
#[must_use]
pub fn generate(config: &Config, plan: &Plan) -> Vec<PlanModeration> {
    let settings = &config.moderation;
    if !settings.enabled || settings.spaces == 0 {
        return Vec::new();
    }
    let window = |share: f64| frac(plan.activity_ms, share);
    let mut rng = Rng::stream(config.seed, "moderation");
    let mut order: Vec<&PlanSpace> = plan
        .spaces
        .iter()
        .filter(|space| !stable_members(space).is_empty())
        .collect();
    let devices: BTreeMap<&str, u32> = plan
        .accounts
        .iter()
        .map(|account| {
            (
                account.id.as_str(),
                u32::try_from(account.devices.len()).unwrap_or(1),
            )
        })
        .collect();
    order.sort_by_key(|space| {
        let stable = stable_members(space);
        let siblings = stable
            .iter()
            .chain(std::iter::once(&space.owner))
            .any(|member| devices.get(member.as_str()).is_some_and(|count| *count > 1));
        (
            std::cmp::Reverse(stable.len()),
            !siblings,
            space.history != "all_retained",
            space.id.clone(),
        )
    });
    let mut maker = ProbeMaker::new(config.seed, 0);
    let mut planned = Vec::new();
    for space in order.into_iter().take(settings.spaces as usize) {
        let stable = stable_members(space);
        let role_targets: BTreeSet<&String> = space.roles.iter().map(|role| &role.target).collect();
        // An Admin only when another member stays a plain member; one
        // device first, so a multi-device member stays plain and its
        // siblings show what holds back for others.
        let admin = (settings.appoint_admin && stable.len() >= 2)
            .then(|| {
                let candidates: Vec<&String> = stable
                    .iter()
                    .filter(|member| !role_targets.contains(member))
                    .collect();
                let singles: Vec<&String> = candidates
                    .iter()
                    .copied()
                    .filter(|member| devices.get(member.as_str()) == Some(&1))
                    .collect();
                rng.pick(if singles.is_empty() {
                    &candidates
                } else {
                    &singles
                })
                .map(|member| (*member).clone())
            })
            .flatten();
        let setter = admin.clone().unwrap_or_else(|| space.owner.clone());
        let mut moderation = PlanModeration {
            space: space.id.clone(),
            owner: space.owner.clone(),
            admin_at_ms: window(settings.admin_share),
            setter: setter.clone(),
            rule_at_ms: window(settings.rule_share),
            rule: PlanRule {
                entries: vec![
                    PlanEntry::new(MASK_WORD, "word", "mask"),
                    PlanEntry::new(HOLD_WORD, "prefix", "hold"),
                    PlanEntry::new(BLOCK_WORD, "word", "block"),
                ],
                presets: vec![PlanPreset {
                    list: "turkish".to_owned(),
                    action: "mask".to_owned(),
                }],
                hold_days: settings.hold_days,
            },
            changes: vec![
                PlanRuleChange {
                    kind: "late_mask".to_owned(),
                    by: space.owner.clone(),
                    at_ms: window(settings.late_mask_share),
                    entry: PlanEntry::new(LATE_MASK_WORD, "word", "mask"),
                },
                PlanRuleChange {
                    kind: "late_hold".to_owned(),
                    by: setter,
                    at_ms: window(settings.late_hold_share),
                    entry: PlanEntry::new(LATE_HOLD_WORD, "word", "hold"),
                },
            ],
            admin,
            probes: Vec::new(),
        };
        if !config.chaos.enabled {
            moderation.probes = catalog_probes(
                config,
                &moderation,
                space,
                &stable,
                &devices,
                &mut maker,
                &mut rng,
            );
        }
        planned.push(moderation);
    }
    planned
}

/// The catalog and the timed probes, everyone online (outside `--chaos`).
fn catalog_probes(
    config: &Config,
    moderation: &PlanModeration,
    space: &PlanSpace,
    stable: &[String],
    devices: &BTreeMap<&str, u32>,
    maker: &mut ProbeMaker,
    rng: &mut Rng,
) -> Vec<PlanProbe> {
    let settings = &config.moderation;
    let activity_ms = config.activity.duration_s * 1_000;
    let window = |share: f64| frac(activity_ms, share);
    let writers: Vec<String> = std::iter::once(moderation.owner.clone())
        .chain(stable.iter().cloned())
        .collect();
    let plain: Vec<String> = stable
        .iter()
        .filter(|member| Some(*member) != moderation.admin.as_ref())
        .cloned()
        .collect();
    let mut turns: BTreeMap<String, u32> = BTreeMap::new();
    let mut next_device = |account: &str| -> u32 {
        let turn = turns.entry(account.to_owned()).or_default();
        let count = devices.get(account).copied().unwrap_or(1).max(1);
        let device = *turn % count;
        *turn += 1;
        device
    };
    let channels = space.text_channel_count();
    let late_mask_at = moderation.changes[0].at_ms;
    let late_hold_at = moderation.changes[1].at_ms;
    let (from, to) = (
        window(settings.probes_from_share),
        window(settings.probes_to_share),
    );
    let mut timed: Vec<(Spec, u64)> = Vec::new();
    let mut order: Vec<Spec> = CATALOG.to_vec();
    rng.shuffle(&mut order);
    let count = u64::try_from(order.len()).unwrap_or(1);
    let step = to.saturating_sub(from) / (count + 1);
    for (index, spec) in (1_u64..).zip(order) {
        timed.push((spec, from + step * index));
    }
    for (spec, timing) in LATE_SPECS {
        let at = match timing {
            Timing::PreRule => moderation.rule_at_ms * 2 / 3,
            Timing::BeforeLateMask => rng.range(from, late_mask_at.saturating_sub(20_000)),
            // Written more than the allowed clock skew before the change,
            // when the window has room for it.
            Timing::LateHoldEarly => {
                let early = late_hold_at.saturating_sub(hub_skew_ms() + 60_000);
                if early < from {
                    continue;
                }
                rng.range(from, early)
            }
            Timing::LateHoldBefore => rng.range(
                late_hold_at.saturating_sub(40_000).max(from),
                late_hold_at.saturating_sub(10_000),
            ),
            Timing::LateHoldAfter => late_hold_at + 8_000,
        };
        timed.push((spec, at));
    }
    timed.sort_by_key(|(_, at)| *at);
    let moderators = moderation.moderators();
    let mut probes = Vec::new();
    for (index, (spec, at)) in timed.into_iter().enumerate() {
        let pool = if matches!(class_of(spec.kind), "hold" | "late_hold") && !plain.is_empty() {
            &plain
        } else {
            &writers
        };
        let author = pool[index % pool.len()].clone();
        let device_pref = next_device(&author);
        let channel = u32::try_from(rng.index(channels)).unwrap_or(0);
        let mut probe = maker.make(&spec, &author, device_pref, channel, at, rng);
        if spec.approve {
            let by = moderators[index % moderators.len()].clone();
            probe.approve = Some(PlanApproval {
                device_pref: next_device(&by),
                by,
                at_ms: at + 15_000,
            });
        }
        if let Some(kind) = spec.edit {
            let after = probe.approve.as_ref().map_or(at, |approve| approve.at_ms);
            probe.edit = Some(PlanProbeEdit {
                kind: kind.to_owned(),
                device_pref: next_device(&author),
                at_ms: after + 12_000,
                segments: edit_segments(kind, rng),
            });
        }
        probes.push(probe);
    }
    probes
}

/// The allowed clock skew a revision's rule is read with (`hub_core`'s
/// `ALLOWED_CLOCK_SKEW_MS`): the rule in force for a revision signed at `t`
/// is the latest record signed no later than `t` plus this.
#[must_use]
pub const fn hub_skew_ms() -> u64 {
    300_000
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orch::plan::generate as main_plan;

    /// The filter's fold (`hub_app`'s word filter `normalize`), for the
    /// characters the forms write: zero-width and soft hyphen dropped, the
    /// Cyrillic look-alikes and the diacritics folded, lowercase with both
    /// Turkish `i`s as `i`, leetspeak, repeats collapsed.
    fn fold(text: &str) -> String {
        let mut out = String::new();
        for c in text.chars() {
            let folded = match c {
                '\u{200B}' | '\u{200D}' | '\u{00AD}' => continue,
                '\u{0430}' | 'â' | 'Â' => 'a',
                '\u{0441}' | 'ç' | 'Ç' => 'c',
                '\u{0435}' | 'é' => 'e',
                '\u{04BB}' => 'h',
                '\u{0456}' | 'î' | 'ı' | 'İ' | 'I' | '1' => 'i',
                '\u{0458}' => 'j',
                '\u{043A}' => 'k',
                '\u{043E}' | 'ö' | 'Ö' | '0' => 'o',
                '\u{0440}' => 'p',
                '\u{0455}' | 'ş' | 'Ş' | '5' => 's',
                '\u{0445}' => 'x',
                '\u{0443}' => 'y',
                'ğ' | 'Ğ' => 'g',
                'ü' | 'Ü' => 'u',
                '3' => 'e',
                '4' => 'a',
                '7' => 't',
                other => other.to_lowercase().next().unwrap_or(other),
            };
            if !out.ends_with(folded) {
                out.push(folded);
            }
        }
        out
    }

    fn collapsed(word: &str) -> String {
        fold(word)
    }

    fn list(name: &str) -> Vec<String> {
        let text = match name {
            "tr-ooguz" => include_str!("../../../../../crates/hub-app/data/profanity/tr-ooguz.txt"),
            "tr-ldnoobw" => {
                include_str!("../../../../../crates/hub-app/data/profanity/tr-ldnoobw.txt")
            }
            _ => include_str!("../../../../../crates/hub-app/data/profanity/en-ldnoobw.txt"),
        };
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(fold)
            .collect()
    }

    #[test]
    fn every_form_folds_back_to_its_word() {
        for spec in CATALOG
            .iter()
            .chain(LATE_SPECS.iter().map(|(spec, _)| spec))
        {
            if spec.word.is_empty() {
                continue;
            }
            let shown = written(spec.word, spec.form);
            let expected = if spec.form == "prefix" {
                format!("{}para", collapsed(spec.word))
            } else {
                collapsed(spec.word)
            };
            assert_eq!(fold(&shown), expected, "{spec:?}: {shown}");
            assert!(applies(spec.word, spec.form), "{spec:?}");
            if spec.form != "plain" {
                assert_ne!(shown, spec.word, "{spec:?} writes the word as it is");
            }
            // No form starts with a character that folds to nothing: the
            // mask would leave it before `***`.
            assert!(!shown.starts_with(['\u{200B}', '\u{00AD}']));
        }
        for kind in ["mask", "preset", "hold", "block", "late_mask", "late_hold"] {
            for form in forms(kind) {
                for word in [
                    MASK_WORD,
                    HOLD_WORD,
                    BLOCK_WORD,
                    LATE_MASK_WORD,
                    LATE_HOLD_WORD,
                ]
                .iter()
                .chain(PRESET_WORDS.iter())
                {
                    if !applies(word, form) {
                        continue;
                    }
                    let shown = written(word, form);
                    let expected = if *form == "prefix" {
                        format!("{}para", collapsed(word))
                    } else {
                        collapsed(word)
                    };
                    assert_eq!(fold(&shown), expected, "{word} {form}: {shown}");
                }
            }
        }
    }

    #[test]
    fn the_probe_words_are_where_the_lists_say() {
        let turkish: BTreeSet<String> = list("tr-ooguz")
            .into_iter()
            .chain(list("tr-ldnoobw"))
            .collect();
        let english: BTreeSet<String> = list("en").into_iter().collect();
        for word in PRESET_WORDS {
            assert!(
                turkish.contains(&fold(word)),
                "{word} is in the Turkish list"
            );
        }
        // The excluded words are in the lists (so their exclusion is what is
        // tested), the custom and clean words in none.
        for word in ["sıkıcı", "ana", "meme"] {
            assert!(turkish.contains(&fold(word)), "{word}");
        }
        for word in [
            MASK_WORD,
            HOLD_WORD,
            BLOCK_WORD,
            LATE_MASK_WORD,
            LATE_HOLD_WORD,
        ]
        .iter()
        .chain(NEAR_MISSES.iter())
        .chain(CLEAN_TURKISH.iter())
        .chain(["edited", "m", "n", "e"].iter())
        {
            assert!(
                !turkish.contains(&fold(word)),
                "{word} is in the Turkish list"
            );
            assert!(
                !english.contains(&fold(word)),
                "{word} is in the English list"
            );
        }
        // The filler words neither.
        let mut rng = Rng::stream(1, "filler");
        for word in plan::words(&mut rng, 400).split(' ') {
            assert!(!turkish.contains(&fold(word)), "{word}");
            assert!(!english.contains(&fold(word)), "{word}");
        }
    }

    #[test]
    fn smoke_plans_one_space_with_every_kind_and_the_full_catalog() {
        let config = Config::smoke();
        let plan = main_plan(&config);
        assert_eq!(plan.moderation.len(), 1);
        let moderation = &plan.moderation[0];
        let kinds: BTreeSet<&str> = moderation
            .probes
            .iter()
            .map(|probe| probe.kind.as_str())
            .collect();
        for kind in [
            "clean",
            "excluded",
            "near_miss",
            "turkish_clean",
            "mask",
            "preset",
            "hold",
            "block",
            "late_mask",
            "late_hold",
            "pre_rule",
        ] {
            assert!(kinds.contains(kind), "{kind}");
        }
        let space = plan
            .spaces
            .iter()
            .find(|space| space.id == moderation.space)
            .unwrap();
        let stable = stable_members(space);
        for probe in &moderation.probes {
            assert!(
                probe.author == space.owner || stable.contains(&probe.author),
                "{probe:?}"
            );
            assert!((probe.channel as usize) < space.text_channel_count());
            let late_mask = moderation.changes[0].at_ms;
            if probe.kind == "late_mask" {
                assert!(probe.at_ms < late_mask);
            }
            if probe.kind == "pre_rule" {
                assert!(probe.at_ms < moderation.rule_at_ms);
            }
            if let (Some(approve), Some(edit)) = (&probe.approve, &probe.edit) {
                assert!(edit.at_ms > approve.at_ms);
            }
            if let Some(approve) = &probe.approve {
                assert!(moderation.moderators().contains(&approve.by));
                assert!(probe.holds());
            }
        }
        assert!(moderation.probes.iter().any(|probe| {
            probe
                .edit
                .as_ref()
                .is_some_and(|edit| edit.kind == "rehold")
        }));
        // Not in the fault schedule.
        assert!(main_plan(&Config::faults()).moderation.is_empty());
    }

    #[test]
    fn chaos_writes_the_catalog_and_a_random_family_from_online_devices() {
        for seed in 1..=6 {
            let mut config = Config::chaos();
            config.seed = seed;
            let mut plan = main_plan(&config);
            let chaos = crate::orch::chaos::plan::generate(&config, &mut plan);
            assert_eq!(plan.moderation.len(), 1, "seed {seed}");
            let moderation = &plan.moderation[0];
            let space = plan
                .spaces
                .iter()
                .find(|space| space.id == moderation.space)
                .unwrap();
            // The Admin is never kicked and never leaves.
            if let Some(admin) = &moderation.admin {
                assert!(stable_members(space).contains(admin), "seed {seed}");
            }
            let catalog = moderation
                .probes
                .iter()
                .filter(|probe| !probe.random)
                .count();
            let random = moderation
                .probes
                .iter()
                .filter(|probe| probe.random)
                .count();
            assert!(
                catalog >= CATALOG.len(),
                "seed {seed}: {catalog} catalog probes"
            );
            assert!(random > 5, "seed {seed}: {random} random probes");
            let device = |account: &str, index: u32| {
                plan.accounts
                    .iter()
                    .find(|candidate| candidate.id == account)
                    .unwrap()
                    .devices[index as usize]
                    .clone()
            };
            let mode = |device: &str| {
                plan.devices
                    .iter()
                    .find(|candidate| candidate.id == device)
                    .and_then(|candidate| candidate.endpoint_mode.clone())
                    .unwrap_or_default()
            };
            let mut relay_only = 0;
            let mut siblings = 0;
            for probe in &moderation.probes {
                let sender = device(&probe.author, probe.device_pref);
                assert!(chaos.online(&sender, probe.at_ms), "seed {seed}: {probe:?}");
                relay_only += usize::from(mode(&sender) == "relay_only");
                siblings += usize::from(probe.device_pref > 0);
                if let Some(approve) = &probe.approve {
                    assert!(moderation.moderators().contains(&approve.by));
                    assert!(approve.at_ms > probe.at_ms);
                    assert!(chaos.online(&device(&approve.by, approve.device_pref), approve.at_ms));
                }
                if let Some(edit) = &probe.edit {
                    let after = probe
                        .approve
                        .as_ref()
                        .map_or(probe.at_ms, |approve| approve.at_ms);
                    assert!(edit.at_ms > after);
                    assert!(chaos.online(&device(&probe.author, edit.device_pref), edit.at_ms));
                }
            }
            assert!(
                relay_only > 0 && siblings > 0,
                "seed {seed}: {relay_only} {siblings}"
            );
            // Late hold probes on both sides of the skew.
            let late_hold = moderation.changes[1].at_ms;
            assert!(
                moderation
                    .probes
                    .iter()
                    .any(|probe| probe.kind == "late_hold"
                        && probe.at_ms + hub_skew_ms() < late_hold),
                "seed {seed}"
            );
            assert!(
                moderation
                    .probes
                    .iter()
                    .any(|probe| probe.kind == "late_hold" && probe.at_ms > late_hold),
                "seed {seed}"
            );
        }
    }

    #[test]
    fn markers_stay_outside_the_main_verification() {
        let probe_marker = marker("0123456789ab");
        assert!(nonce::markers(&probe_marker).is_empty());
        assert_eq!(nonce::item_of(&format!("x {probe_marker} y")), None);
    }
}
