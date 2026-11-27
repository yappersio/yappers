//! ADR 0055 plan slice S46g (the S46 design's O3, section 3.7, and its
//! erratum E7): the channel objects a device holds publications without.
//!
//! A reader whose history of a channel starts at a grant anchor
//! (`FROM_GRANT`) never fetches the object of a publication created before
//! it: whatever serves it -- a topic pull, a `WantOps` answer, a gossip push
//! -- omits those objects, since the serving device knows the reader's
//! entitlement from its own governance ([`ObjectEntitlement`]). Admission
//! stores such a publication without its object, as it stores any whose
//! object did not come: "object absent by entitlement". Nothing shows or
//! decrypts a publication this device is not entitled to.
//!
//! Every publication this device stores without its object is listed, by
//! channel topic and creation time, in the per-device table
//! `room_scoped_objectless` ([`objectless_rows`]): written in the admission
//! transaction that stores the publication, and left in the one that stores
//! its object. When the local account's history in a channel widens -- an
//! Admin appointment, an `ALL_RETAINED` grant, an earlier anchor -- the
//! list names the publications it now reads without their objects, the gap
//! a leave and a rejoin left included, and sync fetches them with an
//! objects-only topic pull ([`objectless_from`], `super::sync`'s "Topic
//! pulls"). The list shrinks as the objects arrive.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::{ChannelPublicationKind, decode_scoped_channel_publication},
    ids::{
        AccountId, ChannelObjectCommitmentDigest, DeviceId, RoomChannelId, RoomId, RoomOperationId,
        RoomScopeId,
    },
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{RoomScopedTopicPullTip, derive_room_scoped_gossip_topic},
};
use hub_room::ScopedChannelHistory;
use hub_store::{
    OBJECTLESS_KEY_BYTES, RoomScopedAdmissionObject, RoomScopedIndexDelta, RoomScopedIndexTable,
    Store, objectless_key,
};

use super::{ScopedRoomError, governance};
use crate::HubApp;

/// The bytes of an objectless row's value: the publication's lane scope,
/// device, generation and sequence.
const OBJECTLESS_VALUE_BYTES: usize = 32 + 32 + 4 + 8;

fn corrupt() -> ScopedRoomError {
    hub_store::StoreError::Corrupt("room scoped objectless row").into()
}

/// The object `operation` names and the topic it travels on, when it is a
/// writer-lane publication whose commitment decodes. An attachment origin
/// names none (SW-24): its commitment names a blob, which no device stores
/// as a channel object, so it never joins the objectless list.
fn publication_object(
    operation: &SignedRoomScopedOperation,
) -> Option<(ChannelObjectCommitmentDigest, RoomScopeId)> {
    let body = &operation.unsigned.id_body;
    if body.operation_kind != RoomOperationKind::MESSAGE
        || body.scope.kind != RoomScopeKind::WRITER_LANE
    {
        return None;
    }
    let publication = decode_scoped_channel_publication(operation).ok()?;
    if publication.kind == ChannelPublicationKind::ATTACHMENT {
        return None;
    }
    let digest = derive_channel_object_commitment_digest(&publication.commitment).ok()?;
    let topic = derive_room_scoped_gossip_topic(&body.scope)
        .ok()
        .flatten()?;
    Some((digest, topic))
}

/// The key of `operation`'s objectless row, a publication of `topic`.
fn objectless_key_of(
    room_id: RoomId,
    topic: RoomScopeId,
    operation: &SignedRoomScopedOperation,
) -> [u8; OBJECTLESS_KEY_BYTES] {
    objectless_key(
        room_id,
        topic,
        operation.unsigned.id_body.created_at_ms,
        operation.unsigned.operation_id,
    )
}

/// The objectless list's writes of one admission (see the module doc):
/// every publication it newly stores whose object neither comes with it
/// (`objects`) nor is stored already joins the list, and every publication
/// it admits -- newly, or again as a duplicate that brought its object --
/// whose object `objects` stores leaves it. `admitted` is every operation
/// the admission admits, `newly_admitted` the ones it newly stores. An
/// object `withheld` names -- content a moderation rule leaves without
/// effect (P-MODERATION-SCALE) -- is never wanted, so it joins no list.
pub(super) fn objectless_rows(
    store: &Store,
    room_id: RoomId,
    admitted: &BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
    newly_admitted: &[SignedRoomScopedOperation],
    objects: &[RoomScopedAdmissionObject],
    withheld: &BTreeSet<ChannelObjectCommitmentDigest>,
) -> Result<RoomScopedIndexDelta, ScopedRoomError> {
    let stored_now: BTreeSet<ChannelObjectCommitmentDigest> = objects
        .iter()
        .filter_map(|object| derive_channel_object_commitment_digest(&object.commitment).ok())
        .collect();
    let newly: BTreeSet<RoomOperationId> = newly_admitted
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    let mut delta = RoomScopedIndexDelta::for_room(room_id);
    for (operation_id, operation) in admitted {
        let Some((digest, topic)) = publication_object(operation) else {
            continue;
        };
        let key = objectless_key_of(room_id, topic, operation);
        let is_new = newly.contains(operation_id);
        if stored_now.contains(&digest) {
            if !is_new {
                delta.delete(RoomScopedIndexTable::Objectless, &key);
            }
        } else if is_new
            && !withheld.contains(&digest)
            && !store.room_scoped_object_exists(digest)?
        {
            delta.put(
                RoomScopedIndexTable::Objectless,
                &key,
                &objectless_value(operation)?,
            );
        }
    }
    Ok(delta)
}

/// An objectless row's value for `operation`: its lane scope, device,
/// generation and sequence.
fn objectless_value(operation: &SignedRoomScopedOperation) -> Result<Vec<u8>, ScopedRoomError> {
    let body = &operation.unsigned.id_body;
    let lane_scope = derive_room_scope_id(&body.scope)?;
    let mut value = Vec::with_capacity(OBJECTLESS_VALUE_BYTES);
    value.extend_from_slice(lane_scope.as_bytes());
    value.extend_from_slice(body.author_device_id.as_bytes());
    value.extend_from_slice(&body.author_device_generation.to_be_bytes());
    value.extend_from_slice(&body.author_seq.to_be_bytes());
    Ok(value)
}

/// One objectless row: its key and value.
pub(super) type ObjectlessRow = ([u8; OBJECTLESS_KEY_BYTES], Vec<u8>);

/// Space flood #1: the objectless row that lists `operation`, a stored
/// publication whose object this device no longer holds and wants again --
/// an edit that is its message's current revision once more -- so sync
/// fetches it on its own. `None` for an operation with no channel object.
pub(super) fn objectless_row(
    room_id: RoomId,
    operation: &SignedRoomScopedOperation,
) -> Result<Option<ObjectlessRow>, ScopedRoomError> {
    let Some((_, topic)) = publication_object(operation) else {
        return Ok(None);
    };
    Ok(Some((
        objectless_key_of(room_id, topic, operation),
        objectless_value(operation)?,
    )))
}

/// The publications `admitted` holds again -- stored before without their
/// objects, so not among `newly_admitted` -- whose objects `objects` now
/// stores: the content the decrypt worker could not derive before
/// (`super::derived`), which it must be queued for again.
pub(super) fn objects_arriving(
    admitted: &BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
    newly_admitted: &[SignedRoomScopedOperation],
    objects: &[RoomScopedAdmissionObject],
) -> Vec<RoomOperationId> {
    if objects.is_empty() {
        return Vec::new();
    }
    let stored_now: BTreeSet<ChannelObjectCommitmentDigest> = objects
        .iter()
        .filter_map(|object| derive_channel_object_commitment_digest(&object.commitment).ok())
        .collect();
    let newly: BTreeSet<RoomOperationId> = newly_admitted
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    admitted
        .iter()
        .filter(|(operation_id, _)| !newly.contains(operation_id))
        .filter(|(_, operation)| {
            publication_object(operation).is_some_and(|(digest, _)| stored_now.contains(&digest))
        })
        .map(|(operation_id, _)| *operation_id)
        .collect()
}

/// One publication of the objectless list: when it was created, and where
/// it lies, as an objects-only topic pull names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Objectless {
    pub(super) created_at_ms: u64,
    pub(super) tip: RoomScopedTopicPullTip,
}

/// At most `limit` of the publications of `topic` this device holds without
/// their objects, created at `from_ms` or later, oldest first: one range
/// read of the objectless list.
pub(super) fn objectless_from(
    store: &Store,
    room_id: RoomId,
    topic: RoomScopeId,
    from_ms: u64,
    limit: usize,
) -> Result<Vec<Objectless>, ScopedRoomError> {
    let start = objectless_key(
        room_id,
        topic,
        from_ms,
        RoomOperationId::from_bytes([0; 32]),
    );
    let end = objectless_key(
        room_id,
        topic,
        u64::MAX,
        RoomOperationId::from_bytes([u8::MAX; 32]),
    );
    let rows =
        store.room_scoped_index_range(RoomScopedIndexTable::Objectless, &start, &end, limit)?;
    let mut listed = Vec::with_capacity(rows.len());
    for (key, value) in rows {
        let key_bytes: [u8; OBJECTLESS_KEY_BYTES] = key.try_into().map_err(|_| corrupt())?;
        let value_bytes: [u8; OBJECTLESS_VALUE_BYTES] = value.try_into().map_err(|_| corrupt())?;
        let id = |bytes: &[u8]| -> Result<[u8; 32], ScopedRoomError> {
            bytes.try_into().map_err(|_| corrupt())
        };
        let created_at_ms =
            u64::from_be_bytes(key_bytes[64..72].try_into().map_err(|_| corrupt())?);
        listed.push(Objectless {
            created_at_ms,
            tip: RoomScopedTopicPullTip {
                chain: RoomScopeId::from_bytes(id(&value_bytes[..32])?),
                device_id: DeviceId::from_bytes(id(&value_bytes[32..64])?),
                device_generation: u32::from_be_bytes(
                    value_bytes[64..68].try_into().map_err(|_| corrupt())?,
                ),
                seq: u64::from_be_bytes(value_bytes[68..76].try_into().map_err(|_| corrupt())?),
                operation_id: RoomOperationId::from_bytes(id(&key_bytes[72..])?),
            },
        });
    }
    Ok(listed)
}

/// The earliest creation time whose channel objects `account_id` reads in
/// `channel_id` by this device's governance (design section 3.7, O3): 0 for
/// the owner, an Admin and a reader of every retained epoch, the anchor's
/// floor ([`hub_room::ScopedHistoryAnchor::floor_ms`]) for a `FROM_GRANT` reader, and `None` without access.
pub(super) fn channel_objects_from(
    app: &HubApp,
    room_id: RoomId,
    account_id: AccountId,
    channel_id: RoomChannelId,
) -> Result<Option<u64>, ScopedRoomError> {
    let state = governance::state(app, room_id)?;
    Ok(match state.channel_history(account_id, channel_id) {
        Some(ScopedChannelHistory::AllRetained) => Some(0),
        Some(ScopedChannelHistory::FromAnchor(anchor)) => Some(anchor.floor_ms()),
        None => None,
    })
}

/// Which channel objects one peer may be sent (see the module doc): per
/// channel, [`channel_objects_from`] for the peer, read from this device's
/// governance once per channel for as long as the entitlement lives -- one
/// answer, one push.
pub(super) struct ObjectEntitlement {
    peer_account_id: AccountId,
    from: BTreeMap<RoomChannelId, Option<u64>>,
}

impl ObjectEntitlement {
    pub(super) fn new(peer_account_id: AccountId) -> Self {
        Self {
            peer_account_id,
            from: BTreeMap::new(),
        }
    }

    /// Whether the peer may be sent the object of `operation`, a
    /// publication: it reads `operation`'s channel from before its creation.
    pub(super) fn sends(
        &mut self,
        app: &HubApp,
        room_id: RoomId,
        operation: &SignedRoomScopedOperation,
    ) -> Result<bool, ScopedRoomError> {
        let body = &operation.unsigned.id_body;
        let Some(channel_id) = body.scope.channel_id else {
            return Ok(false);
        };
        let from = match self.from.get(&channel_id) {
            Some(from) => *from,
            None => {
                let from = channel_objects_from(app, room_id, self.peer_account_id, channel_id)?;
                self.from.insert(channel_id, from);
                from
            }
        };
        Ok(from.is_some_and(|from| body.created_at_ms >= from))
    }
}
