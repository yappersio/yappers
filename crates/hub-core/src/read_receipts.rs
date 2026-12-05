//! Account-wide read-receipt consent. The latest signed record wins across the account's
//! devices, so one device's switch reaches every device after own-account sync. "Latest" is
//! causal (A8): each choice names the choice it replaced and carries one more than the highest
//! revision its device held; a replaced choice never wins, and among the rest the highest
//! revision wins, then the later signed time, then the greater operation id. A sibling whose
//! clock was far ahead therefore never outranks the choices made after its own, and a revision
//! past [`MAX_REVISION`] counts for nothing, so one device cannot pin the setting for good
//! ([`choose`]).

use crate::{
    bounded::BoundedVec, codec::CanonicalBody, codec::CanonicalShapeError, codec::extensions,
    codec::private, ids::OperationId, wire::WireVersion,
};
use serde::{Deserialize, Serialize};

extensions! {
    pub struct ReadReceiptsExt {
        /// One more than the highest counting revision the signing device held: the causal
        /// order of the account's choices ([`choose`]).
        2 => revision: u64,
        /// The choices this one replaced: the account's setting as the signing device held it,
        /// and every choice of the same revision dated later than this one. A replaced choice
        /// never wins again ([`choose`], [`replaced_by_next`]).
        4 => supersedes: BoundedVec<OperationId, MAX_SUPERSEDES>,
        /// H22: the revoked writer's choice this record re-signs before the writer retires.
        /// The copy and its original are one choice ([`choose`]).
        6 => adopts: OperationId,
    }
}

/// The account's current read-receipt choice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadReceipts {
    pub version: WireVersion,
    pub enabled: bool,
    pub ext: ReadReceiptsExt,
}

impl ReadReceipts {
    /// This choice's causal revision; a choice without one counts as revision 0.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.ext.revision.unwrap_or(0)
    }
}

/// The highest revision that counts: far beyond any honest account's choices, so only a revision
/// signed to pin the setting passes it.
///
/// bound: counter -- a choice revision's width; 2^32 choices are far past any real use.
pub const MAX_REVISION: u64 = 1 << 32;
/// The most choices one choice names as replaced: one per device an account may hold.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_SUPERSEDES: usize = 32;

/// One choice as [`choose`] reads it: the revision, the signed time, the operation id, the
/// choices it replaced and whether receipts are on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice<Id> {
    pub revision: u64,
    pub created_at_ms: u64,
    pub operation_id: Id,
    pub supersedes: Vec<Id>,
    /// The original this choice is a retirement adoption's copy of.
    pub adopts: Option<Id>,
    pub enabled: bool,
}

/// The account's setting among its devices' `choices`, and the revision the next choice signs.
/// A choice counts when its revision is at most [`MAX_REVISION`]; one a counting choice names as
/// replaced never wins; among the rest the greatest (revision, signed time, operation id) wins.
/// The next choice signs one more than the highest counting revision, at most
/// [`MAX_REVISION`], and names the winner as replaced, so even a choice pinned at the bound
/// with a signed time decades ahead loses to the next honest one. Checkpoints keep each
/// device's latest choice only, so nothing compares neighbouring revisions.
#[must_use]
pub fn choose<Id: Ord + Copy>(choices: &[Choice<Id>]) -> (Option<Choice<Id>>, u64) {
    let counting: Vec<&Choice<Id>> = choices
        .iter()
        .filter(|choice| choice.revision <= MAX_REVISION)
        .collect();
    let named: std::collections::BTreeSet<Id> = counting
        .iter()
        .flat_map(|choice| choice.supersedes.iter().copied())
        .collect();
    // H22 (review): a retirement adoption's copy names its original (`adopts`). The two are one
    // choice: the copy stands for it, and naming either replaces both, so a choice made without
    // the copy still replaces it.
    let mut replaced = named.clone();
    for choice in &counting {
        if let Some(original) = choice.adopts {
            replaced.insert(original);
            if named.contains(&original) {
                replaced.insert(choice.operation_id);
            }
        }
    }
    let rank = |choice: &Choice<Id>| (choice.revision, choice.created_at_ms, choice.operation_id);
    let chosen = counting
        .iter()
        .filter(|choice| !replaced.contains(&choice.operation_id))
        .max_by_key(|choice| rank(choice))
        .or_else(|| counting.iter().max_by_key(|choice| rank(choice)))
        .map(|choice| (*choice).clone());
    let next = counting
        .iter()
        .map(|choice| choice.revision)
        .max()
        .map_or(1, |top| top.saturating_add(1).min(MAX_REVISION));
    (chosen, next)
}

/// The choices the next one, signed at `at_ms` with revision `next`, names as replaced: the
/// winner `chosen`, then every counting choice of that same revision dated later than
/// `at_ms`, latest first, [`MAX_SUPERSEDES`] in all. A choice pinned at [`MAX_REVISION`] with
/// a signed time decades ahead is so named by every later honest choice, not only by the first,
/// so a checkpoint that keeps only each device's latest choice still holds the name.
#[must_use]
pub fn replaced_by_next<Id: Ord + Copy>(
    choices: &[Choice<Id>],
    chosen: Option<&Choice<Id>>,
    next: u64,
    at_ms: u64,
) -> Vec<Id> {
    let mut later: Vec<&Choice<Id>> = choices
        .iter()
        .filter(|choice| {
            choice.revision == next
                && choice.created_at_ms >= at_ms
                && Some(choice.operation_id) != chosen.map(|chosen| chosen.operation_id)
        })
        .collect();
    later.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
    chosen
        .map(|chosen| chosen.operation_id)
        .into_iter()
        .chain(later.into_iter().map(|choice| choice.operation_id))
        .take(MAX_SUPERSEDES)
        .collect()
}

impl private::Sealed for ReadReceipts {}
impl CanonicalBody for ReadReceipts {
    const BODY_NAME: &'static str = "read-receipts-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = 1_280;
    /// [`MAX_SUPERSEDES`] ids of 32 bytes, their length prefixes, the revision and the tags.
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = 1_152;

    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(id: u8, revision: u64, created_at_ms: u64, enabled: bool) -> Choice<u8> {
        Choice {
            revision,
            created_at_ms,
            operation_id: id,
            supersedes: Vec::new(),
            adopts: None,
            enabled,
        }
    }

    /// The body budget holds the fullest choice: [`MAX_SUPERSEDES`] replaced choices and the
    /// widest revision encode within [`ReadReceipts::MAX_BODY_BYTES`] and its extension bound,
    /// and decode back unchanged.
    #[test]
    fn the_fullest_choice_fits_its_bounds() {
        use crate::codec::{decode_canonical_body, encode_canonical_body};
        let fullest = ReadReceipts {
            version: WireVersion::new(),
            enabled: true,
            ext: ReadReceiptsExt {
                revision: Some(u64::MAX),
                supersedes: Some(
                    BoundedVec::new(
                        (0..MAX_SUPERSEDES)
                            .map(|index| OperationId::from_bytes([0xff - index as u8; 32]))
                            .collect(),
                    )
                    .unwrap(),
                ),
                ..Default::default()
            },
        };
        let bytes = encode_canonical_body(&fullest).expect("the fullest choice encodes");
        assert!(
            bytes.len() <= ReadReceipts::MAX_BODY_BYTES,
            "{} bytes",
            bytes.len()
        );
        assert_eq!(
            decode_canonical_body::<ReadReceipts>(&bytes).unwrap(),
            fullest
        );
    }

    /// A8: the next choice outranks one dated decades ahead; a checkpoint keeping each
    /// device's latest choice only ({B:2, A:5}) still picks A's; a revision past the bound
    /// counts for nothing; a choice pinned at the bound with a far signed time loses to the
    /// next honest one, which names it as replaced.
    #[test]
    fn the_causal_choice_wins_whatever_is_pruned_or_pinned() {
        let far = 4_000_000_000_000;
        let (chosen, next) = choose(&[choice(1, 1, far, false)]);
        assert_eq!(chosen.map(|c| c.enabled), Some(false));
        assert_eq!(next, 2);
        let (chosen, _) = choose(&[choice(1, 1, far, false), choice(2, 2, 10, true)]);
        assert_eq!(chosen.map(|c| c.enabled), Some(true));
        // Pruned to each device's latest: B at 2, A at 5.
        let (chosen, _) = choose(&[choice(2, 2, 10, false), choice(1, 5, 20, true)]);
        assert_eq!(chosen.map(|c| c.operation_id), Some(1));
        // A revision past the bound counts for nothing.
        let (chosen, next) = choose(&[choice(1, 3, 10, true), choice(9, u64::MAX, far, false)]);
        assert_eq!(chosen.map(|c| c.operation_id), Some(1));
        assert_eq!(next, 4);
        // Pinned at the bound, dated decades ahead: the next honest choice saturates at the
        // bound and names it, and wins.
        let pinned = choice(8, MAX_REVISION, far, false);
        let (chosen, next) = choose(&[choice(1, 3, 10, true), pinned.clone()]);
        assert_eq!(chosen.as_ref().map(|c| c.operation_id), Some(8));
        assert_eq!(next, MAX_REVISION);
        let held = [choice(1, 3, 10, true), pinned.clone()];
        let honest = Choice {
            supersedes: replaced_by_next(&held, chosen.as_ref(), next, 20),
            ..choice(2, next, 20, true)
        };
        assert_eq!(honest.supersedes, vec![8]);
        let (chosen, _) = choose(&[choice(1, 3, 10, true), pinned.clone(), honest.clone()]);
        assert_eq!(
            chosen.as_ref().map(|c| (c.operation_id, c.enabled)),
            Some((2, true))
        );
        // Z replaces Y and names the pinned X too, so pruning Y never brings X back.
        let held = [pinned.clone(), honest];
        let (chosen, next) = choose(&held);
        let z = Choice {
            supersedes: replaced_by_next(&held, chosen.as_ref(), next, 30),
            ..choice(3, next, 30, false)
        };
        assert_eq!(z.supersedes, vec![2, 8]);
        let (chosen, _) = choose(&[pinned, z]);
        assert_eq!(chosen.map(|c| c.operation_id), Some(3));
    }

    /// H22 (review): a retirement adoption's copy names its original. It stands for the original,
    /// and is replaced whenever its original is and the other way round, so a later choice made
    /// by a device that never held the copy still wins, even over a choice pinned at the bound
    /// decades ahead. A choice that only looks like a copy (same body, one millisecond apart) is
    /// not one.
    #[test]
    fn a_choice_replacing_the_original_replaces_its_adopted_copy() {
        let far = 4_000_000_000_000;
        let original = choice(8, MAX_REVISION, far, false);
        let copy = Choice {
            adopts: Some(8),
            ..choice(9, MAX_REVISION, far, false)
        };
        let (chosen, _) = choose(&[original.clone(), copy.clone()]);
        assert_eq!(chosen.map(|c| c.operation_id), Some(9), "the copy stands");
        let look_alike = choice(7, MAX_REVISION, far + 1, false);
        let later = Choice {
            supersedes: vec![8],
            ..choice(2, MAX_REVISION, 20, true)
        };
        let (chosen, _) = choose(&[original.clone(), look_alike, later]);
        assert_eq!(
            chosen.map(|c| c.operation_id),
            Some(7),
            "no guess links a look-alike to the original"
        );
        for named in [8, 9] {
            let later = Choice {
                supersedes: vec![named],
                ..choice(2, MAX_REVISION, 20, true)
            };
            let (chosen, _) = choose(&[original.clone(), copy.clone(), later]);
            assert_eq!(chosen.map(|c| c.operation_id), Some(2), "named {named}");
        }
    }
}
