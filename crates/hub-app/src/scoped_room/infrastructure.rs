//! Signed Space relay pins and the account's bounded transport preference.
//!
//! R7-4 (owner decision 2026-10-25): in privacy mode the relay sees the device's IP
//! address, so a Space's pin, which its admin chose, joins the relay choice only once the
//! user trusted that very relay for that Space
//! ([`ScopedRoomUseCases::set_relay_trusted_spaces`], a device-local choice, off by
//! default). Trust names the relays the user saw: a pin the admin sets later is not
//! trusted until the user says so again ([`SpaceRelayTrust::Changed`]). Every other mode
//! takes every joined Space's pins as before. hub-net keeps a privacy endpoint off every
//! relay outside that choice (`hub_net::trust_relay_choice`).
use std::collections::{BTreeMap, BTreeSet};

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
/// The most relays one Space's trust names: more than a pin holds.
const MAX_TRUSTED_RELAYS_PER_SPACE: usize = 8;

/// R7-4: how this device trusts one Space's relays in privacy mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpaceRelayTrust {
    /// Not trusted: privacy mode uses none of its relays.
    Off,
    /// Every relay the Space pins now is one the user trusted.
    Trusted,
    /// The user trusted its relays, but it pins another one now: privacy mode uses only
    /// the ones the user saw until the user trusts the new pins too.
    Changed,
}

/// The relays a pin's raw entries name, canonical, as the relay choice takes them.
fn pinned_relay_urls<'a>(entries: impl IntoIterator<Item = &'a str>) -> Vec<iroh::RelayUrl> {
    entries
        .into_iter()
        .filter_map(|url| {
            space_relay_url(url)
                .ok()?
                .as_str()
                .parse::<iroh::RelayUrl>()
                .ok()
        })
        .collect()
}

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

    /// R7-4: the relays `room` pins now, canonical, as trust names them; for a member
    /// only, like [`Self::space_relays`].
    pub fn space_relay_pins(&self, room_id: RoomId) -> Result<Vec<String>, ScopedRoomError> {
        let pins = self.space_relays(room_id)?;
        Ok(pinned_relay_urls(pins.iter().map(String::as_str))
            .into_iter()
            .map(|url| url.to_string())
            .collect())
    }

    /// R7-4: the relays this device trusts in privacy mode, per Space: the pins the user saw
    /// when trusting it, a device-local choice the native layer persists and hands over at
    /// start and on every change. The zero id, Spaces without a relay that parses, and
    /// entries past the bounds are left out. A change wakes the relay plan, which takes or
    /// drops the pins at once.
    pub fn set_relay_trusted_spaces(&self, trusted: BTreeMap<RoomId, Vec<String>>) {
        let trusted: BTreeMap<RoomId, BTreeSet<iroh::RelayUrl>> = trusted
            .into_iter()
            .filter(|(room, _)| *room.as_bytes() != [0; 32])
            .filter_map(|(room, relays)| {
                let relays: BTreeSet<_> = pinned_relay_urls(relays.iter().map(String::as_str))
                    .into_iter()
                    .take(MAX_TRUSTED_RELAYS_PER_SPACE)
                    .collect();
                (!relays.is_empty()).then_some((room, relays))
            })
            .take(MAX_RELAY_TRUSTED_SPACES)
            .collect();
        let runtime = &self.app.scoped_room_runtime;
        let changed = {
            let mut current = runtime
                .relay_trusted_spaces()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let changed = *current != trusted;
            *current = trusted;
            changed
        };
        if changed {
            runtime
                .relay_pin_changes()
                .send_modify(|generation| *generation = generation.wrapping_add(1));
        }
    }

    /// R7-4: how this device trusts `room`'s relays now, against what it pins now.
    pub fn space_relay_trust(&self, room_id: RoomId) -> Result<SpaceRelayTrust, ScopedRoomError> {
        let trusted = self
            .app
            .scoped_room_runtime
            .relay_trusted_spaces()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&room_id)
            .cloned();
        let Some(trusted) = trusted else {
            return Ok(SpaceRelayTrust::Off);
        };
        let pins = self.space_relays(room_id)?;
        let all_seen = pinned_relay_urls(pins.iter().map(String::as_str))
            .iter()
            .all(|url| trusted.contains(url));
        Ok(if all_seen {
            SpaceRelayTrust::Trusted
        } else {
            SpaceRelayTrust::Changed
        })
    }
}

/// `configured` with the pins of the joined Spaces an endpoint of `mode` may use: in
/// privacy mode only the pins the user trusted for that Space (see the module doc).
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
        .filter_map(|entry| {
            // Privacy mode: an untrusted Space gives nothing, a trusted one what was seen.
            let seen = match &trusted {
                Some(trusted) => Some(trusted.get(&entry.room_id)?),
                None => None,
            };
            let state = read(entry.room_id).ok()?;
            if state.is_archived()
                || state.membership(account) != Some(entry.membership_operation_id)
            {
                return None;
            }
            let pin = state.infrastructure()?;
            pin.validate_shape().ok()?;
            let mut urls = pinned_relay_urls(pin.relays.as_slice().iter().map(|url| url.as_str()));
            if let Some(seen) = seen {
                urls.retain(|url| seen.contains(url));
            }
            Some(urls)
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
