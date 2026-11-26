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
//! The updates are found through the current epoch's update queue (`index::queued_app_updates`),
//! which a room never opened still holds whole. No index row changes: a room never opened was
//! never materialized here, and its queue reads a missing object as "later". Updates of older
//! epochs are not walked; they go with the room or the Space.

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::{ChannelPublicationKind, decode_scoped_channel_publication},
    ids::RoomId,
    room_scoped_control::RoomChannelType,
};

use super::{ScopedRoomError, governance, index};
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
    // The current epoch's update queue: a room never opened was never materialized, so it
    // still names every update this device holds of the epoch.
    let mut objects = Vec::new();
    for channel_id in unopened {
        let Some((_, pin)) = state.channel_app(channel_id) else {
            continue;
        };
        let lane = super::app_room::app_room_lane_id(room_id, channel_id, pin.state_epoch);
        for (_, operation_id) in index::queued_app_updates(store, lane)? {
            let index::AppUpdateRead::Shown(operation) =
                index::indexed_app_update(store, channel_id, operation_id)?
            else {
                continue;
            };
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
