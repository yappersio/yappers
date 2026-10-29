//! Shared shape checks preserve Unknown and never establish cryptographic authority.

pub(crate) use crate::codec::child_error;

/// Checks ascending distinct elements without allocating or indexing.
pub(crate) fn strictly_ordered<T: Ord>(values: impl IntoIterator<Item = T>) -> bool {
    let mut previous = None;
    for value in values {
        if previous.as_ref().is_some_and(|last| last >= &value) {
            return false;
        }
        previous = Some(value);
    }
    true
}
