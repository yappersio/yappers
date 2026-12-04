//! L11: the account's retired relationship incarnations.
//!
//! A grow-only set `{peer -> retired incarnation ids}`: 32 bytes per retired incarnation, never
//! removed, so no sibling, replay or old backup brings a retired incarnation back. It is the
//! union of the incarnations every RETIRE of the account names; each device folds a RETIRE into
//! it in the write that applies the RETIRE (its own: the RETIRE's source append; a sibling's:
//! the account-view refresh that first reads it). Admission reads the set, never the RETIRE:
//! every record of a retired incarnation -- a request node, a lane event, a freeze opening -- is
//! dropped on arrival and deleted from the pair when the set grows. A pair left with no live
//! incarnation is forgotten whole.
use std::collections::BTreeSet;

use hub_core::{
    codec::{decode_canonical_body, decode_canonical_body_preserving_unknown},
    ids::{AccountId, RelationshipEventId},
    mailbox::request::RequestPlain,
    relationship::SignedRelationshipEvent,
    relationship_publication::{
        RelationshipDocumentRecord, RelationshipDocumentRecordKind,
        relationship_request_incarnation,
    },
    relationship_smt::RelationshipLaneFreezeOpening,
};
use redb::{ReadableDatabase, ReadableTable};

use super::{RelationshipRepository, RelationshipStoreError};
use crate::schema;

const KEY_BYTES: usize = 96;

fn key(local: AccountId, peer: AccountId, incarnation: RelationshipEventId) -> [u8; KEY_BYTES] {
    let mut key = [0_u8; KEY_BYTES];
    key[..32].copy_from_slice(local.as_bytes());
    key[32..64].copy_from_slice(peer.as_bytes());
    key[64..].copy_from_slice(incarnation.as_bytes());
    key
}

/// The incarnations of the pair (`local`, `peer`) the set holds.
pub(crate) fn peer_set_in<T>(
    table: &T,
    local: AccountId,
    peer: AccountId,
) -> Result<BTreeSet<RelationshipEventId>, RelationshipStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let start = key(local, peer, RelationshipEventId::from_bytes([0; 32]));
    let end = key(local, peer, RelationshipEventId::from_bytes([0xff; 32]));
    let mut set = BTreeSet::new();
    for entry in table.range(start.as_slice()..=end.as_slice())? {
        let (key, _) = entry?;
        let bytes: [u8; 32] = key
            .value()
            .get(64..)
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or(RelationshipStoreError::Corrupt(
                "retired incarnation key length is invalid",
            ))?;
        set.insert(RelationshipEventId::from_bytes(bytes));
    }
    Ok(set)
}

/// [`peer_set_in`] inside `write`.
pub(crate) fn peer_set_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<BTreeSet<RelationshipEventId>, RelationshipStoreError> {
    peer_set_in(
        &write.open_table(schema::RELATIONSHIP_RETIRED_INCARNATIONS)?,
        local,
        peer,
    )
}

/// The incarnation `record` belongs to: a request node's (its own id on a root node), a lane
/// event's, or a freeze opening's lane head's. `None` for a record that does not decode, which
/// fails its own checks.
#[must_use]
pub(crate) fn record_incarnation(
    record: &RelationshipDocumentRecord,
) -> Option<RelationshipEventId> {
    if record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
        decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())
            .ok()
            .map(|event| event.unsigned.id_body.incarnation())
    } else if record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST {
        let (request, _) =
            decode_canonical_body_preserving_unknown::<RequestPlain>(record.value.as_slice())
                .ok()?;
        Some(relationship_request_incarnation(&request, record.event_id?))
    } else {
        decode_canonical_body::<RelationshipLaneFreezeOpening>(record.value.as_slice())
            .ok()
            .map(|opening| opening.lane_head.incarnation)
    }
}

/// Whether `request`, a request node toward `local`, belongs to an incarnation `local` retired.
pub(crate) fn request_is_retired_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    request: &RequestPlain,
) -> Result<bool, RelationshipStoreError> {
    let node = hub_core::relationship_publication::derive_relationship_mailbox_request_id(request)
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
    let incarnation = relationship_request_incarnation(request, node);
    Ok(write
        .open_table(schema::RELATIONSHIP_RETIRED_INCARNATIONS)?
        .get(key(local, request.sender, incarnation).as_slice())?
        .is_some())
}

/// Adds `incarnations` to the pair's retired set in `write`. Returns whether the set grew.
pub(crate) fn fold_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
    incarnations: &[RelationshipEventId],
) -> Result<bool, RelationshipStoreError> {
    let mut table = write.open_table(schema::RELATIONSHIP_RETIRED_INCARNATIONS)?;
    let mut grew = false;
    for incarnation in incarnations {
        grew |= table
            .insert(key(local, peer, *incarnation).as_slice(), [].as_slice())?
            .is_none();
    }
    Ok(grew)
}

/// Whether retiring `incarnations` would leave the pair (`local`, `peer`) with no live
/// incarnation: every record it holds belongs to them or to one already retired.
pub(crate) fn leaves_pair_empty_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
    incarnations: &[RelationshipEventId],
) -> Result<bool, RelationshipStoreError> {
    let descriptor = super::request_nodes::descriptor(local, peer)?;
    let Some(snapshot) = crate::documents::load_relationship_document_in_write(write, &descriptor)?
    else {
        return Ok(true);
    };
    let retired = peer_set_in_write(write, local, peer)?;
    Ok(
        hub_viewbase::RelationshipDocument::load(descriptor.id_body.clone(), &snapshot.bytes)?
            .records()?
            .iter()
            .filter_map(record_incarnation)
            .all(|incarnation| {
                incarnations.contains(&incarnation) || retired.contains(&incarnation)
            }),
    )
}

/// What folding a RETIRE did to its pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetiredIncarnationsOutcome {
    /// Every named incarnation was already in the set.
    AlreadyRetired,
    /// The set grew; the pair keeps a live incarnation, or a publication in flight holds the
    /// deletion until its next commit.
    Retired,
    /// The set grew and the pair, left with no live incarnation, was forgotten whole.
    Forgotten,
}

/// Folds `incarnations` into the pair's retired set and, in the same write, deletes every
/// record of them the pair holds (the pair's pruning drops retired incarnations); a pair left
/// with no record is forgotten whole.
pub(crate) fn retire_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
    incarnations: &[RelationshipEventId],
) -> Result<RetiredIncarnationsOutcome, RelationshipStoreError> {
    if !fold_in_write(write, local, peer, incarnations)? {
        return Ok(RetiredIncarnationsOutcome::AlreadyRetired);
    }
    // Never-brick R3: a hold guards only in-flight publications, so a settled one never keeps
    // a retired incarnation's records from going.
    let descriptor = super::request_nodes::descriptor(local, peer)?;
    let key = super::keys::reservation_key(local, descriptor.document_id);
    let held = write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .get(key.as_slice())?
        .map(|row| super::reservation::decode(row.value()))
        .transpose()?;
    if let Some(mut reservation) = held
        && reservation.release_settled_hold()
    {
        write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .insert(
                key.as_slice(),
                super::reservation::encode(&reservation)?.as_slice(),
            )?;
    }
    super::prune::prune_pair_in_write(write, local, peer)?;
    if super::stranger_pair::forget_empty_in_write(write, local, peer)? {
        return Ok(RetiredIncarnationsOutcome::Forgotten);
    }
    crate::account_evidence::touch_peer_in_write(write, local, peer)?;
    Ok(RetiredIncarnationsOutcome::Retired)
}

impl RelationshipRepository<'_> {
    /// The incarnations of the pair (`local`, `peer`) this device's retired set holds.
    pub fn retired_incarnations(
        &self,
        local: AccountId,
        peer: AccountId,
    ) -> Result<BTreeSet<RelationshipEventId>, RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        peer_set_in(
            &read.open_table(schema::RELATIONSHIP_RETIRED_INCARNATIONS)?,
            local,
            peer,
        )
    }

    /// `records` of the pair (`local`, `peer`) without those of an incarnation the retired set
    /// holds: what a backup or a sibling's copy may still bring once the pair retired them.
    pub fn without_retired(
        &self,
        local: AccountId,
        peer: AccountId,
        records: &[RelationshipDocumentRecord],
    ) -> Result<Vec<RelationshipDocumentRecord>, RelationshipStoreError> {
        let retired = self.retired_incarnations(local, peer)?;
        Ok(records
            .iter()
            .filter(|record| {
                record_incarnation(record).is_none_or(|incarnation| !retired.contains(&incarnation))
            })
            .cloned()
            .collect())
    }

    /// Whether `local` retired its pair with `peer` and holds it no more: an incarnation of it is
    /// in the retired set and no live incarnation keeps a reservation.
    pub fn pair_is_retired(
        &self,
        local: AccountId,
        peer: AccountId,
    ) -> Result<bool, RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        if peer_set_in(
            &read.open_table(schema::RELATIONSHIP_RETIRED_INCARNATIONS)?,
            local,
            peer,
        )?
        .is_empty()
        {
            return Ok(false);
        }
        let descriptor = super::request_nodes::descriptor(local, peer)?;
        Ok(read
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .get(super::keys::reservation_key(local, descriptor.document_id).as_slice())?
            .is_none())
    }

    /// Folds a RETIRE of the account -- a sibling's, read from the account's synced sources --
    /// into the retired set and deletes what it retires ([`retire_in_write`]).
    pub fn retire_incarnations(
        &self,
        local: AccountId,
        peer: AccountId,
        incarnations: &[RelationshipEventId],
    ) -> Result<RetiredIncarnationsOutcome, RelationshipStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let outcome = retire_in_write(&write, local, peer, incarnations)?;
        if outcome != RetiredIncarnationsOutcome::AlreadyRetired {
            write.commit()?;
        }
        Ok(outcome)
    }
}
