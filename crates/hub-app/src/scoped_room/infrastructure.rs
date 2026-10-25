//! Signed Space relay pins and the account's bounded transport preference.
//!
//! R7-4 (owner decision 2026-10-25): in privacy mode the relay sees the device's IP
//! address, so a Space's pin, which its admin chose, joins the relay choice only for a
//! Space the user said to trust ([`ScopedRoomUseCases::set_relay_trusted_spaces`], a
//! device-local choice, off by default). Every other mode takes every joined Space's pins
//! as before. hub-net keeps a privacy endpoint off every relay outside that choice
//! (`hub_net::trust_relay_choice`).
use std::collections::BTreeSet;

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, governance, local_space_directory};
use crate::{HubApp, StateInvalidationScope};
use hub_core::{
    bounded::{BoundedString, BoundedVec},
    ids::{RoomId, RoomOperationId},
    room_scoped_control::RoomScopedControlAction,
    space_infrastructure::{RoomSpaceInfrastructureSetAction, space_relay_url},
    wire::WireVersion,
};
use hub_net::{EndpointMode, RelayChoice};

/// The most Spaces whose relays one device trusts: more than it may join.
const MAX_RELAY_TRUSTED_SPACES: usize = 256;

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

    /// R7-4: the Spaces whose relays this device trusts in privacy mode, a device-local
    /// choice the native layer persists and hands over at start and on every change.
    /// The zero id and entries past `MAX_RELAY_TRUSTED_SPACES` are left out. A change
    /// wakes the relay plan, which takes or drops the pins at once.
    pub fn set_relay_trusted_spaces(&self, rooms: BTreeSet<RoomId>) {
        let rooms: BTreeSet<RoomId> = rooms
            .into_iter()
            .filter(|room| *room.as_bytes() != [0; 32])
            .take(MAX_RELAY_TRUSTED_SPACES)
            .collect();
        let runtime = &self.app.scoped_room_runtime;
        let changed = {
            let mut trusted = runtime
                .relay_trusted_spaces()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let changed = *trusted != rooms;
            *trusted = rooms;
            changed
        };
        if changed {
            runtime
                .relay_pin_changes()
                .send_modify(|generation| *generation = generation.wrapping_add(1));
        }
    }

    /// Whether this device trusts `room`'s relays in privacy mode.
    #[must_use]
    pub fn is_relay_trusted(&self, room: RoomId) -> bool {
        self.app
            .scoped_room_runtime
            .relay_trusted_spaces()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&room)
    }
}

/// `configured` with the pins of the joined Spaces an endpoint of `mode` may use: in
/// privacy mode those of the trusted Spaces alone (see the module doc).
pub(crate) fn space_relay_choice(
    app: &HubApp,
    configured: &RelayChoice,
    mode: EndpointMode,
) -> Result<RelayChoice, ScopedRoomError> {
    space_relay_choice_with(app, configured, mode, |room| {
        governance::committed_state(app, room)
    })
}

pub(super) fn space_relay_choice_with(
    app: &HubApp,
    configured: &RelayChoice,
    mode: EndpointMode,
    read: impl Fn(RoomId) -> Result<std::sync::Arc<hub_room::GovernanceState>, ScopedRoomError>,
) -> Result<RelayChoice, ScopedRoomError> {
    let account = app.scoped_room_runtime.local_account_id(app.store())?;
    let directory = local_space_directory(app)?;
    let trusted = (mode == EndpointMode::RelayOnly).then(|| {
        app.scoped_room_runtime
            .relay_trusted_spaces()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    });
    let mut entries: Vec<_> = directory.entries().iter().collect();
    entries.sort_by_key(|entry| (entry.joined_at_ms, entry.room_id));
    let urls = entries
        .into_iter()
        .filter(|entry| {
            trusted
                .as_ref()
                .is_none_or(|trusted| trusted.contains(&entry.room_id))
        })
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
