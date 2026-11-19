//! P-FORWARD-COMPAT: the tolerant read of a session frame.
//!
//! A frame carrying operations -- an `OpsPush`, a `GossipPush` or a `HistoryPage` -- that holds
//! one this build does not know (a scope or grant kind, or a critical extension field it does
//! not know) loses that operation alone: the operations it knows are kept, and the read names
//! each one it left out by its own id, so a reader asks for none of them again. A history page
//! also leaves out what follows such an operation on its chain, which could not link, with the
//! floors and objects of what it left out. An object whose identity kind this build does not
//! know is likewise left out alone, and a `JoinAccepted` carrying an unknown operation is left
//! out whole.
//!
//! Unknown is never malformed: a frame that is not canonical, over a bound, or malformed in what
//! it keeps -- an operation left out included -- stays refused, and so does an operation left out
//! whose id is not its own. Any other frame naming something this build does not know is unknown
//! whole, as [`decode_canonical_body`] reports it.

use super::*;
use crate::{
    channel_publication::decode_scoped_channel_publication,
    codec::{decode_canonical_body, decode_canonical_body_preserving_unknown},
};

/// One session frame as [`decode_room_scoped_frame`] read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomScopedFrameRead {
    /// The frame with what this build knows of it; `None` when it carried nothing else, a
    /// `GossipPush` or `JoinAccepted` of unknown operations alone.
    pub frame: Option<RoomScopedFrame>,
    /// The ids of the operations this build does not know that the read left out, in frame
    /// order. They name what the frame carried and confer nothing.
    pub not_understood: Vec<RoomOperationId>,
}

/// Reads one session frame, leaving out each operation it carries that this build does not know
/// (see the module doc). A frame whose kind, or whose own critical field, this build does not
/// know is [`CanonicalWireError::Unknown`].
pub fn decode_room_scoped_frame(bytes: &[u8]) -> Result<RoomScopedFrameRead, CanonicalWireError> {
    let unknown = match decode_canonical_body::<RoomScopedFrame>(bytes) {
        Ok(frame) => {
            return Ok(RoomScopedFrameRead {
                frame: Some(frame),
                not_understood: Vec::new(),
            });
        }
        Err(CanonicalWireError::Unknown(part)) => part,
        Err(error) => return Err(error),
    };
    let whole = || CanonicalWireError::Unknown(unknown);
    let frame = match decode_canonical_body_preserving_unknown::<RoomScopedFrame>(bytes) {
        Ok((frame, Some(_))) => frame,
        // A kind this build does not know ends the read at its tag: the bytes after it are that
        // kind's own.
        Ok((_, None)) | Err(CanonicalWireError::TrailingBytes { .. }) => return Err(whole()),
        Err(error) => return Err(error),
    };
    let mut not_understood = Vec::new();
    let mut dropped_unknown = false;
    let kind = match frame.kind {
        RoomScopedFrameKind::OpsPush { ops, objects, ext } => RoomScopedFrameKind::OpsPush {
            ops: kept(keep_known(ops.into_inner(), &mut not_understood)?)?,
            objects: keep_known_objects(objects, &mut dropped_unknown)?,
            ext,
        },
        RoomScopedFrameKind::GossipPush {
            topic,
            entries,
            objects,
        } => {
            let mut known = Vec::new();
            for entry in entries.into_inner() {
                if entry.operation.unknown_part()?.is_some() {
                    not_understood.push(entry.operation.unsigned.operation_id);
                } else {
                    known.push(entry);
                }
            }
            let objects = keep_known_objects(objects, &mut dropped_unknown)?;
            if known.is_empty() {
                validate_gossip_topic(&topic).map_err(|_| malformed())?;
                return Ok(RoomScopedFrameRead {
                    frame: None,
                    not_understood,
                });
            }
            RoomScopedFrameKind::GossipPush {
                topic,
                entries: kept(known)?,
                objects,
            }
        }
        RoomScopedFrameKind::HistoryPage(page) => RoomScopedFrameKind::HistoryPage(
            keep_known_page(page, &mut not_understood, &mut dropped_unknown)?,
        ),
        RoomScopedFrameKind::JoinAccepted(operation) => {
            if operation.unknown_part()?.is_none() {
                return Err(whole());
            }
            return Ok(RoomScopedFrameRead {
                frame: None,
                not_understood: vec![operation.unsigned.operation_id],
            });
        }
        _ => return Err(whole()),
    };
    if not_understood.is_empty() && !dropped_unknown {
        return Err(whole());
    }
    // What is kept is read again whole: malformed there stays refused, and an unknown part of
    // the frame's own leaves the frame unknown.
    let frame = RoomScopedFrame {
        version: frame.version,
        kind,
    };
    let frame = decode_canonical_body(&encode_canonical_body(&frame)?)?;
    Ok(RoomScopedFrameRead {
        frame: Some(frame),
        not_understood,
    })
}

/// The operations of `operations` this build knows; the ids of the others go to
/// `not_understood`.
fn keep_known(
    operations: Vec<SignedRoomScopedOperation>,
    not_understood: &mut Vec<RoomOperationId>,
) -> Result<Vec<SignedRoomScopedOperation>, CanonicalWireError> {
    let mut known = Vec::with_capacity(operations.len());
    for operation in operations {
        if operation.unknown_part()?.is_some() {
            not_understood.push(operation.unsigned.operation_id);
        } else {
            known.push(operation);
        }
    }
    Ok(known)
}

/// The objects of `objects` whose identity this build knows. An object of an unknown identity
/// kind is skipped alone and sets `dropped_unknown`; any other invalid object is malformed.
fn keep_known_objects(
    objects: RoomScopedObjectBatch,
    dropped_unknown: &mut bool,
) -> Result<RoomScopedObjectBatch, CanonicalWireError> {
    let mut known = Vec::new();
    for object in objects.into_inner() {
        match object.validate_shape() {
            Ok(()) => known.push(object),
            Err(RoomScopedSessionShapeError::UnknownObject(_)) => *dropped_unknown = true,
            Err(_) => return Err(malformed()),
        }
    }
    kept(known)
}

/// `page` without the operations this build does not know, whose ids go to `not_understood`,
/// nor the operations after one on its chain, which could not link, nor the floors and objects
/// of any operation left out. An object of an unknown identity kind is skipped alone and sets
/// `dropped_unknown`. Its cursor stays: the next page goes on past what was left out.
fn keep_known_page(
    page: RoomScopedHistoryPage,
    not_understood: &mut Vec<RoomOperationId>,
    dropped_unknown: &mut bool,
) -> Result<RoomScopedHistoryPage, CanonicalWireError> {
    let mut stopped: Vec<(RoomScopeIdBody, DeviceId, u32)> = Vec::new();
    let mut left_out = Vec::new();
    let mut known = Vec::with_capacity(page.operations.len());
    for operation in page.operations.into_inner() {
        let unknown = operation.unknown_part()?.is_some();
        let body = &operation.unsigned.id_body;
        let chain = (
            body.scope,
            body.author_device_id,
            body.author_device_generation,
        );
        let id = operation.unsigned.operation_id;
        if unknown {
            not_understood.push(id);
            stopped.push(chain);
            left_out.push(id);
        } else if stopped.contains(&chain) {
            left_out.push(id);
        } else {
            known.push(operation);
        }
    }
    let commitments: Vec<_> = known
        .iter()
        .filter_map(|operation| decode_scoped_channel_publication(operation).ok())
        .map(|publication| publication.commitment)
        .collect();
    let mut objects = Vec::new();
    for object in page.objects.into_inner() {
        if !commitments.contains(&object.commitment) {
            continue;
        }
        match object.validate_shape() {
            Ok(()) => objects.push(object),
            Err(RoomScopedSessionShapeError::UnknownObject(_)) => *dropped_unknown = true,
            Err(_) => return Err(malformed()),
        }
    }
    let floors = page
        .floors
        .into_inner()
        .into_iter()
        .filter(|floor| !left_out.contains(&floor.operation_id))
        .collect();
    // A continuation inside a segment whose position was left out cannot
    // link; the cursor goes on below the anchor instead.
    let mut ext = page.ext;
    if ext
        .within
        .is_some_and(|(_, operation_id)| left_out.contains(&operation_id))
    {
        ext.within = None;
    }
    Ok(RoomScopedHistoryPage {
        topic: page.topic,
        operations: kept(known)?,
        objects: kept(objects)?,
        next: page.next,
        floors: kept(floors)?,
        ext,
    })
}

/// What a tolerant read keeps of a list, never longer than the list it read.
fn kept<T, const N: usize>(items: Vec<T>) -> Result<BoundedVec<T, N>, CanonicalWireError> {
    BoundedVec::new(items).map_err(|_| malformed())
}

fn malformed() -> CanonicalWireError {
    CanonicalWireError::InvalidShape {
        body_name: <RoomScopedFrame as CanonicalBody>::BODY_NAME,
        error: CanonicalShapeError::new("invalid room scoped frame"),
    }
}
