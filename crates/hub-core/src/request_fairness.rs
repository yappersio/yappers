//! The one per-sender fairness rule of every bounded request window.
//!
//! The mailbox's public and invitation pools, a device's pending friend-request
//! window and a Space's join-request book all make room for a newcomer the same
//! way, through [`flood_victim`]:
//!
//! - Entries are grouped by the sender key the window can trust (the mailbox's
//!   transport sender, the client's carrying source, a join link).
//! - Only the senders holding the most entries may lose one, so a flood pays
//!   for its own room and a sender with a few requests keeps them.
//! - Within those senders the newest removable entry goes first: the earliest
//!   requests, which a flood cannot pre-empt, stay.
//! - A sender's only entry is never removed for another sender's burst unless
//!   another copy of it already exists ([`Custody::Held`]).
//! - An entry whose sender was told it was kept and which no one else holds
//!   ([`Custody::Committed`]) is never removed.
//! - With nothing removable the window refuses the newcomer.
//!
//! The caller leaves out only the newcomer's own earlier entry (the request it
//! refreshes), never the newcomer's whole group: a flooding sender pays for its
//! own room first. Removal is local bookkeeping; no signed decision is ever
//! written for it.

/// What losing one window entry would cost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Custody {
    /// Another copy exists (a device stored it): removing it loses nothing, even
    /// when it is its sender's only entry.
    Held,
    /// This window holds the only copy, but its sender may ask again: removable
    /// only while its sender holds more than one entry.
    Local,
    /// The only copy, and its sender was told it was kept: never removed.
    Committed,
}

/// The index of the entry a full window gives up for a newcomer, or `None` when
/// it must refuse. `key` returns an entry's sender group and its order (larger
/// is newer); `custody` is asked only for entries of the heaviest groups, newest
/// first, so its cost stays bounded by one sender's share.
///
/// # Errors
/// Returns the first error `custody` returns.
pub fn flood_victim<T, S, O, E>(
    entries: &[T],
    key: impl Fn(&T) -> (S, O),
    mut custody: impl FnMut(&T) -> Result<Custody, E>,
) -> Result<Option<usize>, E>
where
    S: Ord,
    O: Ord,
{
    let mut counts = std::collections::BTreeMap::<S, usize>::new();
    for entry in entries {
        *counts.entry(key(entry).0).or_default() += 1;
    }
    let Some(heaviest) = counts.values().copied().max() else {
        return Ok(None);
    };
    let mut hot: Vec<(O, S, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let (sender, order) = key(entry);
            (counts.get(&sender) == Some(&heaviest)).then_some((order, sender, index))
        })
        .collect();
    // Newest first; equal orders fall to the smaller sender key.
    hot.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    for (_, _, index) in hot {
        let Some(entry) = entries.get(index) else {
            continue;
        };
        let removable = match custody(entry)? {
            Custody::Held => true,
            Custody::Local => heaviest > 1,
            Custody::Committed => false,
        };
        if removable {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::{Custody, flood_victim};

    fn pick(entries: &[(u8, u32, Custody)]) -> Option<usize> {
        flood_victim(
            entries,
            |entry| (entry.0, entry.1),
            |entry| Ok::<_, ()>(entry.2),
        )
        .unwrap()
    }

    #[test]
    fn the_heaviest_senders_newest_entry_goes_first() {
        let entries = [
            (1, 1, Custody::Local),
            (2, 2, Custody::Local),
            (2, 3, Custody::Local),
            (2, 9, Custody::Local),
            (3, 10, Custody::Local),
            (3, 11, Custody::Local),
        ];
        assert_eq!(pick(&entries), Some(3));
    }

    #[test]
    fn a_senders_only_entry_goes_only_when_held_elsewhere() {
        let local = [(1, 1, Custody::Local), (2, 2, Custody::Local)];
        assert_eq!(pick(&local), None);
        let held = [(1, 1, Custody::Held), (2, 2, Custody::Local)];
        assert_eq!(pick(&held), Some(0));
    }

    #[test]
    fn committed_entries_are_never_removed() {
        let entries = [
            (1, 1, Custody::Committed),
            (1, 2, Custody::Committed),
            (2, 3, Custody::Held),
        ];
        assert_eq!(
            pick(&entries),
            None,
            "only the heaviest sender may lose one"
        );
        let mixed = [
            (1, 1, Custody::Held),
            (1, 2, Custody::Committed),
            (2, 3, Custody::Held),
        ];
        assert_eq!(pick(&mixed), Some(0));
    }

    #[test]
    fn equal_orders_fall_to_the_smaller_sender() {
        let entries = [
            (2, 5, Custody::Local),
            (2, 1, Custody::Local),
            (1, 5, Custody::Local),
            (1, 1, Custody::Local),
        ];
        assert_eq!(pick(&entries), Some(2));
        assert_eq!(pick(&[]), None);
    }
}
