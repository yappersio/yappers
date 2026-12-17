//! Inputs the member-side Space push planner reads from the running Space
//! runtime: this device, its wake interests, its mailboxes and the wakers
//! currently online. Keep it beside the other Space use cases; nothing here
//! signs or stores anything.

use super::{ScopedRoomUseCases, governance};
use crate::push_registration::{SpaceWakeMailbox, SpaceWakeSettings, SpaceWakeWaker};
use crate::sibling_wake::SpaceWakeRegistrationChange;
use crate::space_waker::RoomRegistrationIndex;
use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    mailbox::ids::StoreId,
    room_permissions::RoomPermissions,
    space_wake::{
        SealedSpaceWakeRegistration, SpaceWakeChannelState, SpaceWakeLevel,
        SpaceWakeRegisteredState,
    },
};
use hub_crypto::{DeviceKeyBundle, mailbox::MailboxSecret};
use hub_room::GovernanceState;
use hub_store::SpaceWakeWakerRegistration;
use std::{collections::BTreeSet, sync::Arc};

use super::projection::SpaceWakeMessageFacts;

/// What one waker answered a member's sealed registration (#170).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpaceWakeAck {
    /// The waker holds the sent revision.
    Stored { revision: u32 },
    /// The waker holds a newer revision for this device; re-base above it.
    Stale { current: u32 },
    /// The waker refused the registration.
    Refused,
}

/// One member account a message wakes, why, and which of its registered devices (#170, #69).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SpaceWakeTarget {
    pub(crate) account: AccountId,
    pub(crate) class: SpaceWakeTargetClass,
    /// The registered devices to wake: not live, and whose own choice for the channel wants
    /// this message.
    pub(crate) devices: BTreeSet<DeviceId>,
}

/// Why one member is a wake target of one message (#170).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpaceWakeTargetClass {
    /// A typed person/role reference or the reply's author.
    Mention,
    /// Every live message in a channel the member chose as ALL.
    All,
}

/// What a waker answers one `WakeRegister` (#170).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SpaceWakeRegisterAnswer {
    /// The revision the member sent.
    pub revision: u32,
    /// The revision this waker holds for the device (zero on a refusal).
    pub current: u32,
    pub state: SpaceWakeRegisteredState,
}

fn known_membership(state: &GovernanceState, account: AccountId) -> Option<bool> {
    if state.is_member(account) {
        return Some(true);
    }
    // A partial room can contain its genesis before it has the join. A
    // previously admitted join distinguishes that from a confirmed removal.
    state.founded_here(account).then_some(false)
}

impl ScopedRoomUseCases {
    /// #170: whether this device is `room_id`'s active waker now.
    pub(crate) fn space_wake_active_waker(
        &self,
        room_id: RoomId,
        device: DeviceId,
        now_ms: u64,
    ) -> bool {
        self.space_wake_standing_wakers(room_id, now_ms, false)
            .is_some_and(|wakers| wakers.first().is_some_and(|waker| waker.device == device))
    }

    /// #170: whether `account` still holds the standing a waker needs: a
    /// current member whose role mask passes `grants_mirror`.
    pub(crate) fn space_wake_waker_permitted(
        &self,
        room_id: RoomId,
        account: AccountId,
    ) -> Option<bool> {
        let state = governance::state(&self.app, room_id).ok()?;
        known_membership(&state, account).map(|member| member && state.may_mirror(account))
    }

    /// #170: announces or clears this device's waker hint in one Space.
    pub(crate) fn set_space_waker_hint(&self, room_id: RoomId, waker: bool) {
        super::space_presence::waker_changed(&self.app, room_id, waker);
    }

    /// #170: indexes one room's registrations once, with the roles their
    /// accounts hold, so a message only looks up its own targets.
    pub(crate) fn space_wake_registration_index(
        &self,
        room_id: RoomId,
        rows: Vec<SpaceWakeWakerRegistration>,
    ) -> RoomRegistrationIndex {
        RoomRegistrationIndex::build(rows, |account| {
            self.space_wake_account_roles(room_id, account)
        })
    }

    /// #170: the roles one registered account holds in the room now.
    pub(crate) fn space_wake_account_roles(
        &self,
        room_id: RoomId,
        account: AccountId,
    ) -> BTreeSet<RoomOperationId> {
        governance::state(&self.app, room_id)
            .map(|state| state.member_roles(account))
            .unwrap_or_default()
    }

    /// #170: the member accounts one message should wake, and why. A
    /// registration is considered only if its account still reads the
    /// channel, is not the author, its own device has not muted the channel
    /// and that device is not seen online. Only the mention refs, the reply
    /// author, the role holders and the channel's ALL set are looked up.
    ///
    /// #69 (owner decision 2026-12-14): a sleeping phone is woken whether or not
    /// another device of the same account is online; that phone, once awake,
    /// shows only what is still unread on the account (read positions sync
    /// between the account's devices). Each device's registration answers for
    /// itself: another phone's ALL never wakes a phone that muted the channel.
    pub(crate) fn space_wake_targets(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        facts: &SpaceWakeMessageFacts,
        index: &RoomRegistrationIndex,
        now_ms: u64,
    ) -> Vec<SpaceWakeTarget> {
        let mut candidates: BTreeSet<AccountId> = facts.member_refs.iter().copied().collect();
        candidates.extend(facts.reply_author);
        for role in &facts.role_refs {
            candidates.extend(index.role_accounts(*role).iter().copied());
        }
        candidates.extend(index.all_accounts(channel_id));
        if candidates.is_empty() {
            return Vec::new();
        }
        let Ok(state) = governance::state(&self.app, room_id) else {
            return Vec::new();
        };
        let presence = self.app.scoped_room_runtime.space_presence();
        let mut targets: Vec<SpaceWakeTarget> = Vec::new();
        for account in candidates {
            // Point reads per candidate: neither the channel's reader set nor
            // every online account is materialised for one message.
            if account == facts.author || state.channel_lane_basis(channel_id, account).is_none() {
                continue;
            }
            let direct = facts.member_refs.contains(&account)
                || facts.reply_author == Some(account)
                || facts
                    .role_refs
                    .iter()
                    .any(|role| state.member_roles(account).contains(role));
            let mut class: Option<SpaceWakeTargetClass> = None;
            let mut devices = BTreeSet::new();
            for row in index.rows_for(account) {
                let registration = &row.registration;
                if registration.not_after_ms <= now_ms
                    || presence.device_online(room_id, account, row.device, now_ms)
                {
                    continue;
                }
                let choice = registration
                    .channels
                    .as_slice()
                    .iter()
                    .find(|choice| choice.channel == channel_id)
                    .map(|choice| choice.state)
                    .filter(|state| state.is_known());
                if choice == Some(SpaceWakeChannelState::MUTED) {
                    continue;
                }
                let all = choice == Some(SpaceWakeChannelState::ALL)
                    || (choice.is_none() && registration.level == SpaceWakeLevel::ALL);
                if direct {
                    class = Some(SpaceWakeTargetClass::Mention);
                } else if all {
                    class.get_or_insert(SpaceWakeTargetClass::All);
                } else {
                    continue;
                }
                devices.insert(row.device);
            }
            if let Some(class) = class {
                targets.push(SpaceWakeTarget {
                    account,
                    class,
                    devices,
                });
            }
        }
        targets
    }

    /// #170: opens one member device's sealed registration, verifies its
    /// signature against that device's active manifest key, and stores or
    /// clears its row. A device that is not a current member, or a waker that
    /// no longer passes `grants_mirror`, is refused.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn answer_space_wake_register(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        peer_account: AccountId,
        peer_device: (DeviceId, u32),
        revision: u32,
        sealed: &SealedSpaceWakeRegistration,
        now_ms: u64,
    ) -> SpaceWakeRegisterAnswer {
        let refused = SpaceWakeRegisterAnswer {
            revision,
            current: 0,
            state: SpaceWakeRegisteredState::REFUSED,
        };
        let Ok(state) = governance::state(&self.app, room_id) else {
            return refused;
        };
        let Ok(local_account) = self.local_account_id() else {
            return refused;
        };
        if !state.is_member(local_account)
            || !state
                .permission_of(local_account)
                .is_some_and(RoomPermissions::grants_mirror)
            || !self.is_waker(room_id)
        {
            return refused;
        }
        let Ok(authority) = self.resolve_authority(room_id, peer_account) else {
            return refused;
        };
        let Some(entry) = authority
            .current_manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| (entry.device_id, entry.device_generation) == peer_device)
        else {
            return refused;
        };
        let signer = entry.signing_public_key;
        if hub_crypto::space_wake::verify_space_wake_registration(signer, sealed).is_err() {
            return refused;
        }
        let Ok(registration) = hub_crypto::space_wake::open_space_wake_registration(
            device,
            room_id,
            peer_device.0,
            device.device_id(),
            sealed,
        ) else {
            return refused;
        };
        if registration.room != room_id || registration.revision != revision {
            return refused;
        }
        // A former member's clear is still valid: the device signature above proves it owned
        // the registration, and refusing the clear leaves its row and our room entry forever.
        if !registration.is_clear() && !state.is_member(peer_account) {
            return refused;
        }
        if !registration.is_clear()
            && (registration.not_after_ms <= now_ms
                || registration.issued_at_ms
                    > now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS))
        {
            return refused;
        }
        let store = self.app.store();
        let held = store
            .space_wake_registration(room_id, peer_account, peer_device.0)
            .ok()
            .flatten();
        if let Some(held) = &held
            && held.revision >= registration.revision
        {
            let state = if held.revision == registration.revision && held == &registration {
                SpaceWakeRegisteredState::STORED
            } else {
                SpaceWakeRegisteredState::STALE
            };
            return SpaceWakeRegisterAnswer {
                revision: registration.revision,
                current: held.revision,
                state,
            };
        }
        let registration_revision = registration.revision;
        let accepted = if registration.is_clear() {
            store.clear_space_wake_registration(
                room_id,
                peer_account,
                peer_device.0,
                registration.revision,
            )
        } else {
            store.set_space_wake_registration(room_id, peer_account, peer_device.0, &registration)
        };
        match accepted {
            Ok(current) => {
                // Index the row the store actually holds, not merely the one
                // this attempt sent: a racing newer revision wins locally too.
                let change =
                    match store.space_wake_registration(room_id, peer_account, peer_device.0) {
                        Ok(Some(stored)) => Some(SpaceWakeRegistrationChange::Set(Box::new(
                            SpaceWakeWakerRegistration {
                                room: room_id,
                                account: peer_account,
                                device: peer_device.0,
                                registration: stored,
                            },
                        ))),
                        Ok(None) => Some(SpaceWakeRegistrationChange::Clear {
                            room: room_id,
                            account: peer_account,
                            device: peer_device.0,
                        }),
                        Err(_) => None,
                    };
                match change {
                    Some(change) => self
                        .app
                        .sibling_wake
                        .space_wake_registration_changed(change),
                    // The store could not be re-read; a reload is the safe answer.
                    None => self
                        .app
                        .sibling_wake
                        .space_wake_registration_rebuild(room_id),
                }
                SpaceWakeRegisterAnswer {
                    revision: registration_revision,
                    current,
                    state: SpaceWakeRegisteredState::STORED,
                }
            }
            Err(_) => refused,
        }
    }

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

    /// The sender requires current membership for every wake target.
    pub(crate) fn space_wake_membership(&self, room_id: RoomId, account: AccountId) -> bool {
        governance::state(&self.app, room_id).is_ok_and(|state| state.is_member(account))
    }

    /// Member-side cleanup needs proof of prior standing before clearing.
    pub(crate) fn space_wake_member_membership(
        &self,
        room_id: RoomId,
        account: AccountId,
    ) -> Option<bool> {
        let state = governance::state(&self.app, room_id).ok()?;
        known_membership(&state, account)
    }

    /// The account's existing wake interests for this Space, as a registration policy.
    /// A missing snapshot leaves the current registration pending.
    pub(crate) fn space_wake_settings(
        &self,
        account: AccountId,
        room_id: RoomId,
    ) -> Option<SpaceWakeSettings> {
        self.app.sibling_wake.local_space_settings(account, room_id)
    }

    /// Up to two mailbox stores this device can be woken at, with the local
    /// slot and the route a waker dials.
    pub(crate) fn space_wake_mailboxes(
        &self,
        account: AccountId,
        device: &DeviceKeyBundle,
    ) -> Option<(Vec<SpaceWakeMailbox>, MailboxSecret)> {
        let image = self
            .app
            .store()
            .mailbox()
            .current_control_image(account)
            .ok()??;
        let locator = image.row().own_authority.decode().ok()?;
        let mut mailboxes = Vec::new();
        for bytes in locator.routes.as_slice() {
            let route_entry = bytes.decode().ok()?;
            let introduction = route_entry.store.decode().ok()?;
            let store: StoreId = introduction.store_id;
            let control = self
                .app
                .store()
                .mailbox()
                .store_control(account, store)
                .ok()??;
            let roster = control.roster.decode().ok()?;
            let slot_key = device.derive_mailbox_slot(store, roster.allocation).ok()?;
            let slot = hub_crypto::mailbox::slot_id(slot_key.public_key(), store).ok()?;
            mailboxes.push(SpaceWakeMailbox {
                store,
                allocation: roster.allocation,
                mailbox: hub_core::space_wake::SpaceWakeMailboxRoute {
                    store,
                    endpoint: introduction.endpoint,
                    relay_hint: introduction.relay_hint,
                },
                slot,
            });
            if mailboxes.len() == hub_core::space_wake::SPACE_WAKE_STORES {
                break;
            }
        }
        Some((mailboxes, MailboxSecret::from_bytes(image.row().mrs.into())))
    }

    /// The online devices that announced a waker hint and whose account may
    /// wake, in the one shared waker order.
    pub(crate) fn space_wake_wakers(
        &self,
        room_id: RoomId,
        local_device: DeviceId,
        now_ms: u64,
    ) -> Option<Vec<SpaceWakeWaker>> {
        let mut wakers = self.space_wake_standing_wakers(room_id, now_ms, true)?;
        wakers.retain(|waker| waker.device != local_device);
        Some(wakers)
    }

    /// Every online device with a waker hint whose account passes
    /// `grants_mirror` and whose manifest names that device, this one
    /// included. A raw presence hint from a plain member is ignored here.
    fn space_wake_standing_wakers(
        &self,
        room_id: RoomId,
        now_ms: u64,
        require_authority: bool,
    ) -> Option<Vec<SpaceWakeWaker>> {
        let state = governance::state(&self.app, room_id).ok()?;
        let mut wakers = Vec::new();
        for (account, device, mirror) in self
            .app
            .scoped_room_runtime
            .space_presence()
            .waker_devices(room_id, now_ms, require_authority)?
        {
            if !state
                .permission_of(account)
                .is_some_and(RoomPermissions::grants_mirror)
            {
                continue;
            }
            let Ok(authority) = self.resolve_authority(room_id, account) else {
                if require_authority {
                    return None;
                }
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
                mirror,
            });
        }
        wakers
            .sort_by_key(|waker| hub_core::space_wake::waker_order_key(waker.device, waker.mirror));
        Some(wakers)
    }
}
