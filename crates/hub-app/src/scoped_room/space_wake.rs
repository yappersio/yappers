//! Inputs the member-side Space push planner reads from the running Space
//! runtime: this device, its wake interests, its mailboxes and the wakers
//! currently online. Keep it beside the other Space use cases; nothing here
//! signs or stores anything.

use super::{ScopedRoomUseCases, governance};
use crate::push_registration::{SpaceWakeMailbox, SpaceWakeSettings, SpaceWakeWaker};
use hub_core::{
    ids::{AccountId, RoomId},
    mailbox::ids::StoreId,
    room_permissions::RoomPermissions,
    space_wake::SpaceWakeLevel,
};
use hub_crypto::DeviceKeyBundle;
use hub_store::SpaceWakeChannelChoice;
use std::sync::Arc;

impl ScopedRoomUseCases {
    /// Every change of the local account's Space membership, for the member-side
    /// wake runtime's next pass.
    pub(crate) fn space_wake_membership_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.app
            .scoped_room_runtime
            .membership_changes()
            .subscribe()
    }

    /// This device and its account, if the presence task runs.
    pub(crate) fn space_wake_local(&self) -> Option<(Arc<DeviceKeyBundle>, AccountId)> {
        self.app.scoped_room_runtime.space_presence().local_device()
    }

    /// Whether `account` is currently a member of `room_id`.
    pub(crate) fn space_wake_membership(&self, room_id: RoomId, account: AccountId) -> bool {
        governance::state(&self.app, room_id).is_ok_and(|state| state.is_member(account))
    }

    /// The account's existing wake interests for this Space, as a registration policy.
    /// No local state, a muted Space, or a disabled choice sends nothing.
    pub(crate) fn space_wake_settings(
        &self,
        account: AccountId,
        room_id: RoomId,
    ) -> SpaceWakeSettings {
        let Some(local) = self.app.sibling_wake.local(account) else {
            return SpaceWakeSettings {
                enabled: false,
                level: SpaceWakeLevel::MENTIONS,
                channels: Vec::new(),
            };
        };
        if !local.enabled || local.muted_spaces.as_slice().contains(&room_id) {
            return SpaceWakeSettings {
                enabled: false,
                level: SpaceWakeLevel::MENTIONS,
                channels: Vec::new(),
            };
        }
        let mut channels: Vec<SpaceWakeChannelChoice> = local
            .channels
            .as_slice()
            .iter()
            .filter(|channel| channel.room == room_id)
            .map(|channel| SpaceWakeChannelChoice {
                channel: channel.channel,
                all: channel.all,
            })
            .collect();
        channels.sort_by_key(|choice| choice.channel);
        channels.dedup_by_key(|choice| choice.channel);
        let level = if channels.iter().any(|choice| choice.all) {
            SpaceWakeLevel::ALL
        } else {
            SpaceWakeLevel::MENTIONS
        };
        SpaceWakeSettings {
            enabled: true,
            level,
            channels,
        }
    }

    /// Up to two mailbox stores this device can be woken at, with the local
    /// slot and the one stable push route.
    pub(crate) fn space_wake_mailboxes(
        &self,
        account: AccountId,
        device: &DeviceKeyBundle,
    ) -> Vec<SpaceWakeMailbox> {
        let Ok(route) = self.app.store().space_wake_route(account) else {
            return Vec::new();
        };
        let Some(route) = route else {
            return Vec::new();
        };
        let Ok(Some(image)) = self.app.store().mailbox().current_control_image(account) else {
            return Vec::new();
        };
        let Ok(locator) = image.row().own_authority.decode() else {
            return Vec::new();
        };
        let mut mailboxes = Vec::new();
        for bytes in locator.routes.as_slice() {
            let Ok(route_entry) = bytes.decode() else {
                continue;
            };
            let Ok(introduction) = route_entry.store.decode() else {
                continue;
            };
            let store: StoreId = introduction.store_id;
            let Ok(Some(control)) = self.app.store().mailbox().store_control(account, store) else {
                continue;
            };
            let Ok(roster) = control.roster.decode() else {
                continue;
            };
            let Ok(slot_key) = device.derive_mailbox_slot(store, roster.allocation) else {
                continue;
            };
            let Ok(slot) = hub_crypto::mailbox::slot_id(slot_key.public_key(), store) else {
                continue;
            };
            mailboxes.push(SpaceWakeMailbox {
                store,
                allocation: roster.allocation,
                route,
                slot,
            });
            if mailboxes.len() == hub_core::space_wake::SPACE_WAKE_STORES {
                break;
            }
        }
        mailboxes
    }

    /// The online devices that announced the mirror hint and whose account may mirror.
    pub(crate) fn space_wake_wakers(&self, room_id: RoomId, now_ms: u64) -> Vec<SpaceWakeWaker> {
        let Ok(state) = governance::state(&self.app, room_id) else {
            return Vec::new();
        };
        let Some((local_device, _)) = self.space_wake_local() else {
            return Vec::new();
        };
        let mut wakers = Vec::new();
        for (account, device) in self
            .app
            .scoped_room_runtime
            .space_presence()
            .mirrored_devices(room_id, now_ms)
        {
            if device == local_device.device_id()
                || !state
                    .permission_of(account)
                    .is_some_and(RoomPermissions::grants_mirror)
            {
                continue;
            }
            let Ok(authority) = self.resolve_authority(room_id, account) else {
                continue;
            };
            let Some(entry) = authority
                .current_manifest()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .find(|entry| entry.device_id == device)
            else {
                continue;
            };
            wakers.push(SpaceWakeWaker {
                endpoint: entry.iroh_endpoint_id,
                account,
                device,
                encryption_key: entry.encryption_public_key,
                mirror: true,
            });
        }
        wakers
    }
}
