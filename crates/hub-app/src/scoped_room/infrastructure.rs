//! Signed Space relay pins and the account's bounded transport preference.
use super::{ScopedRoomError, ScopedRoomUseCases, authoring, governance, local_space_directory};
use crate::{HubApp, StateInvalidationScope};
use hub_core::{
    bounded::{BoundedString, BoundedVec},
    ids::{RoomId, RoomOperationId},
    room_scoped_control::RoomScopedControlAction,
    space_infrastructure::{RoomSpaceInfrastructureSetAction, space_relay_url},
    wire::WireVersion,
};
use hub_net::RelayChoice;

impl ScopedRoomUseCases {
    pub fn set_space_relays(
        &self,
        device: &hub_crypto::DeviceKeyBundle,
        room_id: RoomId,
        relays: &[String],
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let action = RoomSpaceInfrastructureSetAction {
            version: WireVersion::new(),
            relays: BoundedVec::new(
                relays
                    .iter()
                    .cloned()
                    .map(BoundedString::new)
                    .collect::<Result<Vec<_>, _>>()?,
            )?,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_infrastructure_set(&action)?;
        self.author_space_setting(
            device,
            room_id,
            &control,
            vec![StateInvalidationScope::Space { room_id }],
            now_ms,
        )
    }

    pub fn space_relays(&self, room_id: RoomId) -> Result<Vec<String>, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, self.local_account_id()?)?;
        Ok(state.infrastructure().map_or_else(Vec::new, |pin| {
            pin.relays
                .as_slice()
                .iter()
                .map(|url| url.as_str().to_owned())
                .collect()
        }))
    }
}

pub(crate) fn space_relay_choice(
    app: &HubApp,
    configured: &RelayChoice,
) -> Result<RelayChoice, ScopedRoomError> {
    space_relay_choice_with(app, configured, |room| {
        governance::committed_state(app, room)
    })
}

pub(super) fn space_relay_choice_with(
    app: &HubApp,
    configured: &RelayChoice,
    read: impl Fn(RoomId) -> Result<std::sync::Arc<hub_room::GovernanceState>, ScopedRoomError>,
) -> Result<RelayChoice, ScopedRoomError> {
    let account = app.scoped_room_runtime.local_account_id(app.store())?;
    let directory = local_space_directory(app)?;
    let mut entries: Vec<_> = directory.entries().iter().collect();
    entries.sort_by_key(|entry| (entry.joined_at_ms, entry.room_id));
    let urls = entries
        .into_iter()
        .filter_map(|entry| {
            let state = read(entry.room_id).ok()?;
            if state.is_archived()
                || state.membership(account) != Some(entry.membership_operation_id)
            {
                return None;
            }
            let pin = state.infrastructure()?;
            pin.validate_shape().ok()?;
            Some(
                pin.relays
                    .as_slice()
                    .iter()
                    .filter_map(|url| {
                        space_relay_url(url.as_str())
                            .ok()?
                            .as_str()
                            .parse::<iroh::RelayUrl>()
                            .ok()
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .flatten();
    Ok(configured.with_space_relays(urls))
}

pub(crate) fn space_relay_wakes(
    app: &HubApp,
) -> (
    tokio::sync::watch::Receiver<u64>,
    tokio::sync::watch::Receiver<u64>,
) {
    (
        app.scoped_room_runtime.relay_pin_changes().subscribe(),
        app.scoped_room_runtime.membership_changes().subscribe(),
    )
}
