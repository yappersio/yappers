//! Yapps lane 2 (review 5.4): what a mirror pulled of app rooms it never opened goes once
//! mirroring of the Space is off.
//!
//! A mirror pulls every app room's lanes without opening it
//! (`super::app_room::app_room_lanes_deferred`). Once this device no longer mirrors the
//! Space, a room it never opened is deferred again, and the update objects it pulled for it
//! are deleted: the app's state is the bulk of a busy room. The signed lane operations stay
//! as chain evidence, as a purge keeps them. A room this device opened keeps everything, and
//! opening a room later fetches its objects again.
//!
//! No index row needs changing: a room never opened was never materialized here, and its
//! update queue reads a missing object as "later".

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::{ChannelPublicationKind, decode_scoped_channel_publication},
    ids::RoomId,
    room_operation::RoomOperationKind,
    room_scope::RoomScopeKind,
    room_scoped_control::RoomChannelType,
};

use super::{ScopedRoomError, authoring, governance};
use crate::HubApp;

/// Deletes the update objects of every live app room of `room_id` this device never opened,
/// unless it mirrors the Space again. Returns how many objects went.
pub(super) fn drop_unopened_app_room_objects(
    app: &std::sync::Arc<HubApp>,
    room_id: RoomId,
) -> Result<usize, ScopedRoomError> {
    if app.scoped_rooms().is_mirrored(room_id) {
        return Ok(0);
    }
    let state = governance::state(app, room_id)?;
    let store = app.store();
    let webxdc = store.webxdc_state();
    let mut unopened = Vec::new();
    for (channel_id, _) in state.channels() {
        if state.channel_type(channel_id) == Some(RoomChannelType::APP)
            && !webxdc.app_room_opened(room_id, channel_id)?
        {
            unopened.push(channel_id);
        }
    }
    if unopened.is_empty() {
        return Ok(0);
    }
    let mut objects = Vec::new();
    for scope in store.room_scoped_known_scopes(room_id)? {
        if scope.kind != RoomScopeKind::WRITER_LANE
            || !scope
                .channel_id
                .is_some_and(|channel_id| unopened.contains(&channel_id))
        {
            continue;
        }
        for operation in authoring::fetch_scope_operations(store, scope)? {
            if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
                continue;
            }
            let Ok(publication) = decode_scoped_channel_publication(&operation) else {
                continue;
            };
            if publication.kind != ChannelPublicationKind::APP_UPDATE {
                continue;
            }
            if let Ok(digest) = derive_channel_object_commitment_digest(&publication.commitment) {
                objects.push(digest);
            }
        }
    }
    Ok(store.delete_room_scoped_objects(&objects)?)
}
