//! Re-review 1-3: each account's share of one relationship document, kept as running counters.
//!
//! A document holds at most [`MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT`] events and request nodes (the
//! pair reduction refuses more) and [`MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT`] bytes. The
//! peer's own events and request nodes may fill at most half of either bound; this account may
//! use whatever the peer leaves. A hostile peer therefore never refuses this account's own
//! relationship changes, and never makes the pair too large to reduce.
use hub_core::ids::AccountId;
use redb::ReadableTable;

use super::{
    RelationshipStoreError,
    repository::{MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT, MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT},
};
use crate::schema;

const KEY_BYTES: usize = 96;
const VALUE_BYTES: usize = 32;

/// One account's records in one relationship document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DirectionUsage {
    pub(crate) events: u64,
    pub(crate) event_bytes: u64,
    pub(crate) nodes: u64,
    pub(crate) node_bytes: u64,
}

impl DirectionUsage {
    fn count(self) -> u64 {
        self.events.saturating_add(self.nodes)
    }

    fn bytes(self) -> u64 {
        self.event_bytes.saturating_add(self.node_bytes)
    }
}

/// Whether `author`'s records fit beside `other`'s in a document `local` holds: the peer up to
/// half of each bound, this account up to whatever the peer leaves.
pub(crate) fn admits(
    local: AccountId,
    author: AccountId,
    usage: DirectionUsage,
    other: DirectionUsage,
) -> bool {
    // Re-review 4: symmetric. The peer's copy of this document caps this account's records at
    // half, so a looser own limit here would let this account record changes the peer refuses:
    // the two copies would disagree (friends on one side, not on the other).
    let _ = (local, author, other);
    usage.count() <= MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT / 2
        && usage.bytes() <= MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT / 2
}

fn key(local: AccountId, peer: AccountId, author: AccountId) -> [u8; KEY_BYTES] {
    let mut key = [0_u8; KEY_BYTES];
    key[..32].copy_from_slice(local.as_bytes());
    key[32..64].copy_from_slice(peer.as_bytes());
    key[64..].copy_from_slice(author.as_bytes());
    key
}

fn decode(value: &[u8]) -> Result<DirectionUsage, RelationshipStoreError> {
    if value.len() != VALUE_BYTES {
        return Err(RelationshipStoreError::Corrupt(
            "relationship direction usage row length is invalid",
        ));
    }
    let field = |index: usize| {
        u64::from_be_bytes(
            value[index * 8..index * 8 + 8]
                .try_into()
                .expect("u64 field"),
        )
    };
    Ok(DirectionUsage {
        events: field(0),
        event_bytes: field(1),
        nodes: field(2),
        node_bytes: field(3),
    })
}

fn encode(usage: DirectionUsage) -> [u8; VALUE_BYTES] {
    let mut value = [0_u8; VALUE_BYTES];
    for (index, field) in [
        usage.events,
        usage.event_bytes,
        usage.nodes,
        usage.node_bytes,
    ]
    .into_iter()
    .enumerate()
    {
        value[index * 8..index * 8 + 8].copy_from_slice(&field.to_be_bytes());
    }
    value
}

/// The stored usage of `author` in the document `local` holds with `peer`.
pub(crate) fn read<T>(
    table: &T,
    local: AccountId,
    peer: AccountId,
    author: AccountId,
) -> Result<DirectionUsage, RelationshipStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    table
        .get(key(local, peer, author).as_slice())?
        .map(|value| decode(value.value()))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn store(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
    author: AccountId,
    usage: DirectionUsage,
) -> Result<(), RelationshipStoreError> {
    let mut table = write.open_table(schema::RELATIONSHIP_DIRECTION_USAGE)?;
    if usage == DirectionUsage::default() {
        table.remove(key(local, peer, author).as_slice())?;
    } else {
        table.insert(
            key(local, peer, author).as_slice(),
            encode(usage).as_slice(),
        )?;
    }
    Ok(())
}

/// Charges `count` new lane events of `author` (`bytes` stored bytes) to its share, refusing them
/// when they do not fit.
pub(crate) fn add_events(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
    author: AccountId,
    count: u64,
    bytes: u64,
) -> Result<(), RelationshipStoreError> {
    if count == 0 {
        return Ok(());
    }
    let other_account = if author == local { peer } else { local };
    let (mut usage, other) = {
        let table = write.open_table(schema::RELATIONSHIP_DIRECTION_USAGE)?;
        (
            read(&table, local, peer, author)?,
            read(&table, local, peer, other_account)?,
        )
    };
    usage.events = usage.events.saturating_add(count);
    usage.event_bytes = usage.event_bytes.saturating_add(bytes);
    if !admits(local, author, usage, other) {
        return Err(RelationshipStoreError::DocumentQuotaExceeded);
    }
    store(write, local, peer, author, usage)
}

/// Releases `count` lane events of `author` (`bytes` stored bytes) that pruning removed.
///
/// This is not the drift check: the startup audit (`audit::audit`, which compares
/// [`stored`] with [`expected`] for every direction and repairs the store when they differ) is.
/// A counter that would go below zero here is recounted from the direction's rows only so the
/// user's write never fails on it.
pub(crate) fn remove_events(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
    author: AccountId,
    count: u64,
    bytes: u64,
) -> Result<(), RelationshipStoreError> {
    let mut usage = read(
        &write.open_table(schema::RELATIONSHIP_DIRECTION_USAGE)?,
        local,
        peer,
        author,
    )?;
    match (
        usage.events.checked_sub(count),
        usage.event_bytes.checked_sub(bytes),
    ) {
        (Some(events), Some(event_bytes)) => {
            usage.events = events;
            usage.event_bytes = event_bytes;
        }
        // Review minor 3 (never brick): a drifted counter never fails the user's write. The
        // direction's events are counted again from its rows (already updated in this write),
        // and the startup audit checks the result as it checks every counter.
        _ => {
            tracing::warn!(
                ?peer,
                ?author,
                count,
                bytes,
                "relationship direction usage drifted below a release; recounted from its rows"
            );
            (usage.events, usage.event_bytes) = recount_events(write, local, peer, author)?;
        }
    }
    store(write, local, peer, author, usage)
}

/// The events and stored bytes `author` holds toward the other account of the pair, from the
/// lane index and event rows.
fn recount_events(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
    author: AccountId,
) -> Result<(u64, u64), RelationshipStoreError> {
    let other = if author == local { peer } else { local };
    let (start, end) = super::keys::document_range(local, author, other);
    let index = write.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
    let events = write.open_table(schema::RELATIONSHIP_EVENTS)?;
    let (mut count, mut bytes) = (0_u64, 0_u64);
    for entry in index.range(start.as_slice()..=end.as_slice())? {
        let (key, _) = entry?;
        let (_, _, _, _, event_id) = super::keys::decode_lane_index_key(key.value())?;
        if let Some(row) = events.get(super::keys::event_key(local, event_id).as_slice())? {
            count += 1;
            bytes = bytes.saturating_add(super::codec::stored_event_bytes(row.value())?);
        }
    }
    Ok((count, bytes))
}

/// Sets each account's request-node usage to `nodes` (by sender: count and exact bytes), refusing
/// a share that grows past what it may hold.
pub(crate) fn set_nodes(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
    nodes: &[(AccountId, u64, u64)],
) -> Result<(), RelationshipStoreError> {
    let (mut own, mut theirs) = {
        let table = write.open_table(schema::RELATIONSHIP_DIRECTION_USAGE)?;
        (
            read(&table, local, peer, local)?,
            read(&table, local, peer, peer)?,
        )
    };
    let (previous_own, previous_theirs) = (own, theirs);
    for side in [&mut own, &mut theirs] {
        side.nodes = 0;
        side.node_bytes = 0;
    }
    for (sender, count, bytes) in nodes {
        let side = if *sender == local {
            &mut own
        } else {
            &mut theirs
        };
        side.nodes = side.nodes.saturating_add(*count);
        side.node_bytes = side.node_bytes.saturating_add(*bytes);
    }
    let grew = |next: DirectionUsage, previous: DirectionUsage| {
        next.count() > previous.count() || next.bytes() > previous.bytes()
    };
    if (grew(own, previous_own) && !admits(local, local, own, theirs))
        || (grew(theirs, previous_theirs) && !admits(local, peer, theirs, own))
    {
        return Err(RelationshipStoreError::DocumentQuotaExceeded);
    }
    store(write, local, peer, local, own)?;
    store(write, local, peer, peer, theirs)
}

/// Every direction counter as the stored records give it: for the startup audit and repair.
pub(crate) fn expected<E, R>(
    events: &E,
    requests: &R,
) -> Result<std::collections::BTreeMap<Vec<u8>, DirectionUsage>, RelationshipStoreError>
where
    E: ReadableTable<&'static [u8], &'static [u8]>,
    R: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut expected = std::collections::BTreeMap::<Vec<u8>, DirectionUsage>::new();
    for entry in events.iter()? {
        let (key_bytes, value) = entry?;
        let (local, event_id) = super::keys::decode_event_key(key_bytes.value())?;
        let event = super::codec::decode_event(local, event_id, value.value())?;
        let body = &event.unsigned.id_body;
        let peer = if body.account_id == local {
            body.peer_account
        } else {
            body.account_id
        };
        let usage = expected
            .entry(key(local, peer, body.account_id).to_vec())
            .or_default();
        usage.events += 1;
        usage.event_bytes += super::codec::stored_event_bytes(value.value())?;
    }
    for entry in requests.iter()? {
        let (key_bytes, value) = entry?;
        let key_bytes = key_bytes.value();
        if key_bytes.len() != KEY_BYTES {
            return Err(RelationshipStoreError::Corrupt(
                "relationship request row key",
            ));
        }
        let local = AccountId::from_bytes(key_bytes[..32].try_into().expect("local account"));
        let peer = AccountId::from_bytes(key_bytes[32..64].try_into().expect("peer account"));
        let (request, _) = hub_core::codec::decode_canonical_body_preserving_unknown::<
            hub_core::mailbox::request::RequestPlain,
        >(value.value())
        .map_err(|_| RelationshipStoreError::Corrupt("relationship request row encoding"))?;
        let usage = expected
            .entry(key(local, peer, request.sender).to_vec())
            .or_default();
        usage.nodes += 1;
        usage.node_bytes += value.value().len() as u64;
    }
    Ok(expected)
}

/// Every stored direction counter.
pub(crate) fn stored<T>(
    table: &T,
) -> Result<std::collections::BTreeMap<Vec<u8>, DirectionUsage>, RelationshipStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut stored = std::collections::BTreeMap::new();
    for entry in table.iter()? {
        let (key, value) = entry?;
        stored.insert(key.value().to_vec(), decode(value.value())?);
    }
    Ok(stored)
}

/// Replaces every direction counter with `expected`.
pub(crate) fn replace_all(
    write: &redb::WriteTransaction,
    expected: &std::collections::BTreeMap<Vec<u8>, DirectionUsage>,
) -> Result<(), RelationshipStoreError> {
    write.delete_table(schema::RELATIONSHIP_DIRECTION_USAGE)?;
    let mut table = write.open_table(schema::RELATIONSHIP_DIRECTION_USAGE)?;
    for (key, usage) in expected {
        table.insert(key.as_slice(), encode(*usage).as_slice())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use hub_core::ids::AccountId;

    use super::{DirectionUsage, admits};
    use crate::relationship::repository::MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT;

    const HALF: u64 = MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT / 2;

    fn usage(events: u64, nodes: u64) -> DirectionUsage {
        DirectionUsage {
            events,
            event_bytes: events * 300,
            nodes,
            node_bytes: nodes * 300,
        }
    }

    /// Re-review 4: shares are symmetric. The peer's copy caps this account's records at half,
    /// so this copy stops this account at the same point: the two copies never disagree.
    #[test]
    fn own_share_stops_at_half_where_the_peer_copy_stops() {
        let (local, peer) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
        );
        assert!(admits(local, local, usage(HALF, 0), usage(0, 0)));
        assert!(!admits(local, local, usage(HALF + 1, 0), usage(0, 0)));
        assert!(!admits(local, peer, usage(HALF + 1, 0), usage(0, 0)));
    }

    /// Re-review 2: a peer at its full share cannot add a burst of request nodes, and this
    /// account's next own event still fits, so the pair never grows past what it can reduce.
    #[test]
    fn a_peer_at_its_share_adds_no_request_nodes_and_own_events_still_fit() {
        let (local, peer) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
        );
        let peer_full = usage(HALF - 10, 10);
        assert!(admits(local, peer, peer_full, usage(5, 0)));
        assert!(!admits(local, peer, usage(HALF - 10, 11), usage(5, 0)));
        assert!(admits(local, local, usage(6, 0), peer_full));
        // The two shares together never pass the bound the pair reduction holds.
        assert!(admits(local, local, usage(HALF, 0), peer_full));
    }

    /// Review minor 3: a direction counter below what a release removes never fails the write
    /// (it would brick the pair); the direction is counted again from its rows.
    #[test]
    fn a_drifted_counter_is_recounted_instead_of_failing_the_write() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::Store::open(Some(directory.path())).unwrap();
        let (local, peer) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
        );
        let write = crate::durable_write(&store.database()).unwrap();
        super::store(&write, local, peer, local, usage(3, 0)).unwrap();
        super::remove_events(&write, local, peer, local, 5, 100).unwrap();
        let table = write
            .open_table(crate::schema::RELATIONSHIP_DIRECTION_USAGE)
            .unwrap();
        assert_eq!(
            super::read(&table, local, peer, local).unwrap(),
            usage(0, 0)
        );
    }
}
