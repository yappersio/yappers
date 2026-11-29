//! Labels for locally held authenticated sessions. Transport observation is
//! separate and never depends on presence sharing or advertisements.

use super::{
    ScopedRoomError, ScopedRoomUseCases, governance, member_profiles,
    voice_presence::presence_now_ms,
};
use hub_core::ids::{AccountId, DeviceId, IrohEndpointId, RoomId};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedConnectedPeerIdentity {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub display_name: Option<String>,
    /// The Space whose fresh signed presence says this account is a mirror.
    /// A display label only; membership and mirror authority were checked
    /// against the same current governance state as the identity.
    pub mirror_space_name: Option<String>,
    /// The Spaces whose live session proved this identity, so a reader can
    /// hide a peer it met only through a chat-locked Space.
    pub room_ids: Vec<RoomId>,
}

#[derive(Clone, Debug, Default)]
pub struct ScopedConnectedPeerIdentities {
    pub identities: BTreeMap<IrohEndpointId, ScopedConnectedPeerIdentity>,
    pub revoked_endpoints: BTreeSet<IrohEndpointId>,
}

impl ScopedRoomUseCases {
    /// A Space's current display name, for a local purpose label. Read-only
    /// local state; no membership or authority is inferred from the name.
    #[must_use]
    pub fn space_name(&self, room_id: RoomId) -> Option<String> {
        governance::state(&self.app, room_id)
            .ok()?
            .name()
            .map(|name| name.as_str().to_owned())
    }

    /// A current member's display name in one Space, for the same local label.
    #[must_use]
    pub fn member_display_name(&self, room_id: RoomId, account_id: AccountId) -> Option<String> {
        let state = governance::state(&self.app, room_id).ok()?;
        let local = self.local_account_id().ok()?;
        member_profiles::member_display_name(&self.app, room_id, &state, local, account_id)
    }

    /// Optional current identity for an endpoint already observed by this device.
    /// A live authenticated scoped session proves the account binding; current
    /// authority proves its device. Route hints are never identity evidence.
    /// Unknown/ambiguous labels remain absent. No network or persistent writes.
    pub fn connected_peer_identities(
        &self,
        wanted: &BTreeSet<IrohEndpointId>,
    ) -> Result<ScopedConnectedPeerIdentities, ScopedRoomError> {
        let mut result = ScopedConnectedPeerIdentities::default();
        let mut ambiguous = BTreeSet::new();
        let mut valid = BTreeSet::new();
        let mut names = BTreeMap::new();
        let mut states = BTreeMap::new();
        let local = self.local_account_id()?;
        let now_ms = presence_now_ms();
        for (room, account, endpoint) in self
            .app
            .scoped_room_runtime
            .voice_presence()
            .connected_identity_candidates(1024)
        {
            if !wanted.contains(&endpoint) {
                continue;
            }
            if !states.contains_key(&room) && states.len() >= 32 {
                continue; // Optional identity only; transport rows remain complete.
            }
            let state = match states.entry(room) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(governance::state(&self.app, room)?)
                }
            };
            if !state.is_member(local) || !state.is_member(account) {
                continue;
            }
            let authority = match self.resolve_authority(room, account) {
                Ok(authority) => authority,
                Err(ScopedRoomError::AuthorityUnavailable { .. }) => continue,
                Err(error) => return Err(error),
            };
            let devices = authority
                .current_manifest()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .filter(|device| device.iroh_endpoint_id == endpoint)
                .collect::<Vec<_>>();
            if devices.is_empty() {
                // Missing/conflicting/inactive authority is not a proved revoke.
                if authority
                    .governance()
                    .reduction()
                    .devices
                    .iter()
                    .any(|device| {
                        device.generations.iter().any(|generation| {
                            !generation.freezes.is_empty()
                                && generation
                                    .authorization
                                    .as_ref()
                                    .is_some_and(|authorization| {
                                        authorization.iroh_endpoint_id == endpoint
                                    })
                        })
                    })
                {
                    result.revoked_endpoints.insert(endpoint);
                }
                continue;
            }
            valid.insert(endpoint);
            if devices.len() != 1 {
                ambiguous.insert(endpoint);
                continue;
            }
            let device = devices[0];
            let name = names.entry((room, account)).or_insert_with(|| {
                member_profiles::member_display_name(&self.app, room, state, local, account)
            });
            // The mirror hint is display-only, but it must agree with the
            // current Space standing before it can name a server node.
            let mirror_space_name = now_ms
                .filter(|_| state.may_mirror(account))
                .filter(|now| {
                    self.app
                        .scoped_room_runtime
                        .space_presence()
                        .mirrored_accounts(room, *now)
                        .contains(&account)
                })
                .and_then(|_| state.name().map(|name| name.as_str().to_owned()));
            let identity = ScopedConnectedPeerIdentity {
                account_id: account,
                device_id: device.device_id,
                device_generation: device.device_generation,
                display_name: name.clone(),
                mirror_space_name,
                room_ids: vec![room],
            };
            if result.identities.get(&endpoint).is_some_and(|old| {
                old.account_id != account
                    || old.device_id != device.device_id
                    || old.device_generation != device.device_generation
            }) {
                ambiguous.insert(endpoint);
            } else {
                // One endpoint may be seen in several Spaces; keep a mirror
                // label found in any of them.
                let mirror_space_name = identity.mirror_space_name.clone().or_else(|| {
                    result
                        .identities
                        .get(&endpoint)
                        .and_then(|old| old.mirror_space_name.clone())
                });
                let mut room_ids = result
                    .identities
                    .get(&endpoint)
                    .map(|old| old.room_ids.clone())
                    .unwrap_or_default();
                if !room_ids.contains(&room) {
                    room_ids.push(room);
                }
                result.identities.insert(
                    endpoint,
                    ScopedConnectedPeerIdentity {
                        mirror_space_name,
                        room_ids,
                        ..identity
                    },
                );
            }
        }
        for endpoint in ambiguous {
            result.identities.remove(&endpoint);
        }
        // One endpoint may legitimately authenticate more than one account.
        // A current binding must not be erased by a revoked older namespace.
        result
            .revoked_endpoints
            .retain(|endpoint| !valid.contains(endpoint));
        Ok(result)
    }
}
