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
    room_scope::{RoomScopeKind, derive_room_scope_id},
    room_scoped_control::RoomChannelType,
};

use super::{ScopedRoomError, governance};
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
    let mut deleted = 0;
    // Space flood #1: each object this store held credits its author's budgets.
    let mut credits = super::index::IndexBatch::new(app, room_id);
    for scope in store.room_scoped_known_scopes(room_id)? {
        if scope.kind != RoomScopeKind::WRITER_LANE
            || !scope
                .channel_id
                .is_some_and(|channel_id| unopened.contains(&channel_id))
        {
            continue;
        }
        // The lane is walked in bounded pages of one read, never read whole: a busy room's
        // lanes hold far more than a closure read may (`SCOPED_ROOM_WORK_LIMIT`).
        let reader = store.room_scoped_durable_scope_reader(derive_room_scope_id(&scope)?)?;
        let mut after = None;
        loop {
            let page = reader.operations_page(after, DROP_PAGE_OPERATIONS)?;
            let Some(last) = page.last() else {
                break;
            };
            after = Some(last.unsigned.operation_id);
            for operation in &page {
                if let Some((digest, bytes)) = app_update_object(operation) {
                    if let Some(channel_id) = operation.unsigned.id_body.scope.channel_id
                        && store.room_scoped_object_exists(digest)?
                    {
                        credits.credit_object(super::index::flood::ObjectCharge {
                            topic: super::index::channel_topic(room_id, channel_id)?,
                            account: operation.unsigned.id_body.author_account_id,
                            bytes,
                        })?;
                    }
                    objects.push(digest);
                }
            }
            // Deleted a page's worth at a time, so the list held stays bounded too.
            if objects.len() >= DROP_PAGE_OPERATIONS {
                deleted += store.delete_room_scoped_objects(&objects)?;
                objects.clear();
            }
        }
    }
    deleted += store.delete_room_scoped_objects(&objects)?;
    store.commit_room_scoped_index(&credits.into_delta()?)?;
    Ok(deleted)
}

/// How many lane operations one page of the walk reads.
const DROP_PAGE_OPERATIONS: usize = 512;

/// The update object `operation` publishes, when it is an app update, with
/// its ciphertext's declared length.
fn app_update_object(
    operation: &hub_core::room_scoped_operation::SignedRoomScopedOperation,
) -> Option<(hub_core::ids::ChannelObjectCommitmentDigest, u64)> {
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
        return None;
    }
    let publication = decode_scoped_channel_publication(operation).ok()?;
    if publication.kind != ChannelPublicationKind::APP_UPDATE {
        return None;
    }
    let digest = derive_channel_object_commitment_digest(&publication.commitment).ok()?;
    Some((digest, publication.commitment.binding.ciphertext_bytes))
}
