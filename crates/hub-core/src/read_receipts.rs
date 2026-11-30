//! Account-wide read-receipt consent. The latest signed record wins across the account's
//! devices, so one device's switch reaches every device after own-account sync. "Latest" is
//! causal (A8): each choice names the choice it replaced and carries one more than the highest
//! revision its device held; a replaced choice never wins, and among the rest the highest
//! revision wins, then the later signed time, then the greater operation id. A sibling whose
//! clock was far ahead therefore never outranks the choices made after its own, and a revision
//! past [`MAX_REVISION`] counts for nothing, so one device cannot pin the setting for good
//! ([`choose`]).

use crate::{
    codec::CanonicalBody, codec::CanonicalShapeError, codec::extensions, codec::private,
    ids::OperationId, wire::WireVersion,
};
use serde::{Deserialize, Serialize};

extensions! {
    pub struct ReadReceiptsExt {
        /// One more than the highest counting revision the signing device held: the causal
        /// order of the account's choices ([`choose`]).
        2 => revision: u64,
        /// The choice this one replaced, the account's setting as the signing device held it:
        /// a replaced choice never wins again ([`choose`]).
        4 => supersedes: OperationId,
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
pub const MAX_REVISION: u64 = 1 << 32;

/// One choice as [`choose`] reads it: the revision, the signed time, the operation id, the choice
/// it replaced and whether receipts are on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice<Id> {
    pub revision: u64,
    pub created_at_ms: u64,
    pub operation_id: Id,
    pub supersedes: Option<Id>,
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
    let replaced: std::collections::BTreeSet<Id> = counting
        .iter()
        .filter_map(|choice| choice.supersedes)
        .collect();
    let rank = |choice: &Choice<Id>| (choice.revision, choice.created_at_ms, choice.operation_id);
    let chosen = counting
        .iter()
        .filter(|choice| !replaced.contains(&choice.operation_id))
        .max_by_key(|choice| rank(choice))
        .or_else(|| counting.iter().max_by_key(|choice| rank(choice)))
        .map(|choice| **choice);
    let next = counting
        .iter()
        .map(|choice| choice.revision)
        .max()
        .map_or(1, |top| top.saturating_add(1).min(MAX_REVISION));
    (chosen, next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(id: u8, revision: u64, created_at_ms: u64, enabled: bool) -> Choice<u8> {
        Choice {
            revision,
            created_at_ms,
            operation_id: id,
            supersedes: None,
            enabled,
        }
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
        let (chosen, next) = choose(&[choice(1, 3, 10, true), pinned]);
        assert_eq!(chosen.map(|c| c.operation_id), Some(8));
        assert_eq!(next, MAX_REVISION);
        let honest = Choice {
            supersedes: Some(8),
            ..choice(2, next, 20, true)
        };
        let (chosen, _) = choose(&[choice(1, 3, 10, true), pinned, honest]);
        assert_eq!(chosen.map(|c| (c.operation_id, c.enabled)), Some((2, true)));
    }
}

impl private::Sealed for ReadReceipts {}
impl CanonicalBody for ReadReceipts {
    const BODY_NAME: &'static str = "read-receipts-v1";
    const MAX_BODY_BYTES: usize = 64;
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Ok(())
    }
}
