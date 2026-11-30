//! Account-wide read-receipt consent. The latest signed record wins across the account's
//! devices, so one device's switch reaches every device after own-account sync. "Latest" is
//! causal (A8): each choice carries one more than the highest revision its device held, and
//! the highest revision wins, then the later signed time, then the greater operation id. A
//! sibling whose clock was far ahead therefore never outranks the choices made after its own,
//! and a choice whose revision jumps past the others counts for nothing ([`choose`]), so one
//! device cannot pin the setting for good.

use crate::{
    codec::CanonicalBody, codec::CanonicalShapeError, codec::extensions, codec::private,
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

extensions! {
    pub struct ReadReceiptsExt {
        /// One more than the highest counting revision the signing device held: the causal
        /// order of the account's choices ([`choose`]).
        2 => revision: u64,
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

/// One choice as [`choose`] reads it: the revision, the signed time, the operation id and
/// whether receipts are on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice<Id> {
    pub revision: u64,
    pub created_at_ms: u64,
    pub operation_id: Id,
    pub enabled: bool,
}

/// The account's setting among its devices' `choices`, and the revision the next choice signs:
/// the greatest (revision, signed time, operation id) among the choices that count, and one
/// more than the highest revision that counts. From the lowest revision up, a choice counts when
/// its revision is at most one more than the highest that counts below it; honest devices never
/// jump further, so a device signing a huge revision (`u64::MAX`) counts for nothing and cannot
/// pin the setting past the others' later choices.
#[must_use]
pub fn choose<Id: Ord + Copy>(choices: &[Choice<Id>]) -> (Option<Choice<Id>>, u64) {
    let mut ascending: Vec<&Choice<Id>> = choices.iter().collect();
    ascending.sort_by_key(|choice| choice.revision);
    let mut top: Option<u64> = None;
    let mut chosen: Option<Choice<Id>> = None;
    for choice in ascending {
        if top.is_some_and(|top| choice.revision > top.saturating_add(1)) {
            continue;
        }
        top = Some(top.map_or(choice.revision, |top| top.max(choice.revision)));
        let rank =
            |choice: &Choice<Id>| (choice.revision, choice.created_at_ms, choice.operation_id);
        if chosen.is_none_or(|held| rank(choice) > rank(&held)) {
            chosen = Some(*choice);
        }
    }
    (chosen, top.map_or(1, |top| top.saturating_add(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(id: u8, revision: u64, created_at_ms: u64, enabled: bool) -> Choice<u8> {
        Choice {
            revision,
            created_at_ms,
            operation_id: id,
            enabled,
        }
    }

    /// A8: the next choice outranks one dated decades ahead; a revision jumping past the
    /// counting ones counts for nothing, nor does a run of them; a lone choice counts.
    #[test]
    fn the_causal_revision_wins_and_a_jump_counts_for_nothing() {
        let far = 4_000_000_000_000;
        let (chosen, next) = choose(&[choice(1, 1, far, false)]);
        assert_eq!(chosen.map(|c| c.enabled), Some(false));
        assert_eq!(next, 2);
        let (chosen, _) = choose(&[choice(1, 1, far, false), choice(2, 2, 10, true)]);
        assert_eq!(chosen.map(|c| c.enabled), Some(true));
        let hostile = [
            choice(8, u64::MAX - 1, far, false),
            choice(9, u64::MAX, far, false),
        ];
        let mut held = vec![choice(1, 3, 10, true), choice(2, 4, 20, true)];
        held.extend(hostile);
        let (chosen, next) = choose(&held);
        assert_eq!(chosen.map(|c| c.operation_id), Some(2));
        assert_eq!(next, 5);
        held.push(choice(3, 5, 30, false));
        let (chosen, _) = choose(&held);
        assert_eq!(
            chosen.map(|c| (c.operation_id, c.enabled)),
            Some((3, false))
        );
        let (chosen, _) = choose(&[choice(2, 4, 20, true)]);
        assert_eq!(chosen.map(|c| c.enabled), Some(true));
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
