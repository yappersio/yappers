//! Member-side Space push (#170): decides the WAKE grant revisions and sealed
//! registrations one phone keeps for each Space, from its existing wake
//! interests and the wakers currently online. Pure planning only; the caller
//! publishes grants and sends frames, then stores [`SpaceWakePlan::state`].
//!
//! A grant lives 30 days and is renewed every 7 (both sides of the stable id),
//! so a phone that never returns stops being woken after 30 days. At most two
//! wakers are used, mirrors first, exactly as the design says.

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    ids::{AccountId, DeviceId, IrohEndpointId, RoomId},
    mailbox::{
        allocation_binding::{AllocationBindingExtensions, grant_id},
        grants::{GrantKind, GrantState, GrantUpdate, WakeGrant},
        ids::{AllocationId, GrantId, SlotId, StoreId},
    },
    space_wake::{
        SPACE_WAKE_CHANNELS, SPACE_WAKE_STORES, SpaceWakeChannel, SpaceWakeChannelState,
        SpaceWakeLevel, SpaceWakeRegistration, SpaceWakeRegistrationExt, SpaceWakeStore,
    },
    wire::X25519PublicKey,
};
use hub_store::{
    SpaceWakeChannelChoice, SpaceWakeMemberRecord, SpaceWakeRegistrationRecord,
    SpaceWakeWakerRecord,
};

/// A WAKE grant's absolute lifetime.
pub const SPACE_WAKE_GRANT_LIFETIME_MS: u64 = 30 * 24 * 60 * 60 * 1_000;
/// How often a grant and registration are renewed.
pub const SPACE_WAKE_REFRESH_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
/// The grant's hourly budget, as the design specifies.
pub const SPACE_WAKE_GRANT_WAKES_PER_HOUR: u16 = 30;
/// How many wakers one member registration names at most.
pub const SPACE_WAKE_MAX_WAKERS: usize = 2;

/// The grant-tag domain: one stable tag per room and waker endpoint.
const GRANT_TAG_CONTEXT: &str = "hub.space-wake-grant-tag.v1";

/// One mailbox store this phone can be woken at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpaceWakeMailbox {
    pub store: StoreId,
    pub allocation: AllocationId,
    pub route: [u8; 8],
    pub slot: SlotId,
}

/// One online device that may act as a waker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpaceWakeWaker {
    pub endpoint: IrohEndpointId,
    pub account: AccountId,
    pub device: DeviceId,
    pub encryption_key: X25519PublicKey,
    pub mirror: bool,
}

/// This device's existing Space notification policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceWakeSettings {
    pub enabled: bool,
    pub level: SpaceWakeLevel,
    pub channels: Vec<SpaceWakeChannelChoice>,
}

/// Everything one plan needs; membership and waker permission are already decided.
#[derive(Clone, Debug)]
pub struct SpaceWakeInput<'a> {
    pub room: RoomId,
    pub membership: bool,
    pub mailboxes: &'a [SpaceWakeMailbox],
    pub settings: SpaceWakeSettings,
    pub wakers: &'a [SpaceWakeWaker],
    pub now_ms: u64,
}

/// One side effect the caller must carry out before storing the next state.
#[derive(Clone, PartialEq, Eq)]
pub enum SpaceWakeAction {
    /// Publish one exact grant decision at its own mailbox.
    Grant {
        allocation: AllocationId,
        endpoint: IrohEndpointId,
        update: CanonicalBytes<GrantUpdate, 219>,
    },
    /// Seal and send one registration to its waker.
    Register {
        endpoint: IrohEndpointId,
        account: AccountId,
        device: DeviceId,
        encryption_key: X25519PublicKey,
        registration: SpaceWakeRegistration,
    },
}

/// The next durable state and the actions that justify it.
#[derive(Clone, PartialEq, Eq)]
pub struct SpaceWakePlan {
    pub state: SpaceWakeMemberRecord,
    pub actions: Vec<SpaceWakeAction>,
}

/// The stable grant tag for `room_id` and one waker endpoint.
#[must_use]
pub fn space_wake_grant_tag(room_id: RoomId, endpoint: IrohEndpointId) -> [u8; 32] {
    let fields = [
        room_id.as_bytes().as_slice(),
        endpoint.as_bytes().as_slice(),
    ]
    .concat();
    blake3::derive_key(GRANT_TAG_CONTEXT, &fields)
}

/// The stable grant id at `allocation` for `room_id` and one waker endpoint.
#[must_use]
pub fn space_wake_grant_id(
    allocation: AllocationId,
    room_id: RoomId,
    endpoint: IrohEndpointId,
) -> GrantId {
    grant_id(allocation, &space_wake_grant_tag(room_id, endpoint))
        .expect("a bounded grant tag always derives")
}

/// Plans the next grants and registrations for one Space.
#[must_use]
pub fn plan(state: &SpaceWakeMemberRecord, input: &SpaceWakeInput<'_>) -> SpaceWakePlan {
    let mut next = state.clone();
    let mut actions = Vec::new();
    if next.route == [0; 8] || input.mailboxes.is_empty() {
        return SpaceWakePlan {
            state: next,
            actions,
        };
    }

    let settings = normalized_settings(&input.settings);
    let selected = if input.membership && settings.enabled {
        choose_wakers(input.wakers)
    } else {
        Vec::new()
    };
    let selected_pairs: Vec<(IrohEndpointId, AllocationId)> = selected
        .iter()
        .flat_map(|waker| {
            input
                .mailboxes
                .iter()
                .map(move |mailbox| (waker.endpoint, mailbox.allocation))
        })
        .collect();
    let selected_endpoints: Vec<IrohEndpointId> =
        selected.iter().map(|waker| waker.endpoint).collect();

    // Retire every grant for a waker this plan no longer uses. A mailbox this
    // device no longer configures is unreachable: its grant goes with it, no
    // publish is possible or needed.
    for waker in state.wakers.iter() {
        let endpoint = IrohEndpointId::from_bytes(waker.endpoint);
        if !selected_pairs.contains(&(endpoint, waker.allocation)) {
            if input
                .mailboxes
                .iter()
                .any(|mailbox| mailbox.allocation == waker.allocation)
            {
                let revision = waker.grant_revision.saturating_add(1);
                actions.push(SpaceWakeAction::Grant {
                    allocation: waker.allocation,
                    endpoint,
                    update: grant_update(
                        input.room,
                        endpoint,
                        waker.grant_id,
                        revision,
                        GrantState::REVOKED,
                        input.now_ms,
                    ),
                });
            }
            next.wakers.retain(|row| {
                !(row.endpoint == waker.endpoint && row.allocation == waker.allocation)
            });
        }
    }

    // Clear every registration of a waker this plan no longer uses, and every
    // one when waking is off or membership ended.
    for registration in state.registrations.iter() {
        let endpoint = IrohEndpointId::from_bytes(registration.endpoint);
        if !selected_endpoints.contains(&endpoint) {
            let revision = next.revision.saturating_add(1);
            actions.push(SpaceWakeAction::Register {
                endpoint,
                account: registration.account,
                device: DeviceId::from_bytes(registration.device),
                encryption_key: X25519PublicKey::from_bytes(registration.encryption_key),
                registration: clear_registration(input.room, revision, input.now_ms),
            });
            next.revision = revision;
            next.registrations
                .retain(|row| row.endpoint != registration.endpoint);
        }
    }

    if selected.is_empty() {
        next.level = 0;
        next.channels.clear();
        return SpaceWakePlan {
            state: next,
            actions,
        };
    }

    for waker in selected {
        let mut refreshed = false;
        let mut earliest_expiry = u64::MAX;
        for mailbox in input.mailboxes {
            let id = space_wake_grant_id(mailbox.allocation, input.room, waker.endpoint);
            let existing = state.wakers.iter().find(|row| {
                row.endpoint == waker.endpoint.into_bytes() && row.allocation == mailbox.allocation
            });
            let due = existing.is_none_or(|row| {
                row.grant_id != id
                    || input
                        .now_ms
                        .saturating_add(SPACE_WAKE_GRANT_LIFETIME_MS - SPACE_WAKE_REFRESH_MS)
                        >= row.not_after_ms
            });
            if due {
                let revision = existing.map_or(1, |row| row.grant_revision.saturating_add(1));
                let not_after = input.now_ms.saturating_add(SPACE_WAKE_GRANT_LIFETIME_MS);
                actions.push(SpaceWakeAction::Grant {
                    allocation: mailbox.allocation,
                    endpoint: waker.endpoint,
                    update: grant_update(
                        input.room,
                        waker.endpoint,
                        id,
                        revision,
                        GrantState::ACTIVE,
                        not_after,
                    ),
                });
                upsert_waker(
                    &mut next.wakers,
                    SpaceWakeWakerRecord {
                        endpoint: waker.endpoint.into_bytes(),
                        allocation: mailbox.allocation,
                        grant_id: id,
                        grant_revision: revision,
                        not_after_ms: not_after,
                    },
                );
                refreshed = true;
                earliest_expiry = earliest_expiry.min(not_after);
            } else if let Some(row) = existing {
                earliest_expiry = earliest_expiry.min(row.not_after_ms);
            }
        }

        let settings_changed =
            next.level != level_code(settings.level) || next.channels != settings.channels;
        let mailboxes_changed = {
            let before: std::collections::BTreeSet<AllocationId> = state
                .wakers
                .iter()
                .filter(|row| row.endpoint == waker.endpoint.into_bytes())
                .map(|row| row.allocation)
                .collect();
            let now: std::collections::BTreeSet<AllocationId> = input
                .mailboxes
                .iter()
                .map(|mailbox| mailbox.allocation)
                .collect();
            before != now
        };
        let last = state
            .registrations
            .iter()
            .find(|row| row.endpoint == waker.endpoint.into_bytes());
        let due = last.is_none_or(|row| {
            settings_changed
                || mailboxes_changed
                || refreshed
                || input.now_ms >= row.issued_at_ms.saturating_add(SPACE_WAKE_REFRESH_MS)
        });
        if due {
            let revision = next.revision.saturating_add(1);
            let registration = SpaceWakeRegistration {
                version: hub_core::wire::WireVersion::new(),
                room: input.room,
                stores: registration_stores(input.mailboxes, input.room, waker.endpoint),
                level: settings.level,
                channels: registration_channels(&settings.channels),
                revision,
                issued_at_ms: input.now_ms,
                not_after_ms: earliest_expiry
                    .min(input.now_ms.saturating_add(SPACE_WAKE_GRANT_LIFETIME_MS)),
                ext: SpaceWakeRegistrationExt::default(),
            };
            actions.push(SpaceWakeAction::Register {
                endpoint: waker.endpoint,
                account: waker.account,
                device: waker.device,
                encryption_key: waker.encryption_key,
                registration,
            });
            next.revision = revision;
            upsert_registration(
                &mut next.registrations,
                SpaceWakeRegistrationRecord {
                    endpoint: waker.endpoint.into_bytes(),
                    account: waker.account,
                    device: waker.device.into_bytes(),
                    encryption_key: waker.encryption_key.as_bytes().to_owned(),
                    revision,
                    issued_at_ms: input.now_ms,
                },
            );
        }
    }
    next.level = level_code(settings.level);
    next.channels = settings.channels;
    SpaceWakePlan {
        state: next,
        actions,
    }
}

fn choose_wakers(wakers: &[SpaceWakeWaker]) -> Vec<SpaceWakeWaker> {
    let mut ordered = wakers.to_vec();
    ordered.sort_by(|left, right| {
        right
            .mirror
            .cmp(&left.mirror)
            .then_with(|| left.endpoint.as_bytes().cmp(right.endpoint.as_bytes()))
    });
    let mut seen = std::collections::BTreeSet::new();
    ordered.retain(|waker| seen.insert(waker.endpoint));
    ordered.truncate(SPACE_WAKE_MAX_WAKERS);
    ordered
}

fn normalized_settings(settings: &SpaceWakeSettings) -> SpaceWakeSettings {
    let mut channels = settings.channels.clone();
    channels.sort_by_key(|choice| choice.channel);
    channels.dedup_by_key(|choice| choice.channel);
    SpaceWakeSettings {
        enabled: settings.enabled,
        level: settings.level,
        channels,
    }
}

fn grant_update(
    room_id: RoomId,
    endpoint: IrohEndpointId,
    id: GrantId,
    revision: u32,
    state: GrantState,
    not_after_ms: u64,
) -> CanonicalBytes<GrantUpdate, 219> {
    let grant = WakeGrant {
        id,
        waker_endpoint: endpoint.into_bytes(),
        revision,
        wakes_per_hour: SPACE_WAKE_GRANT_WAKES_PER_HOUR,
        not_after_ms,
        state,
        ext: Default::default(),
    };
    CanonicalBytes::from_value(&GrantUpdate {
        kind: GrantKind::WAKE,
        id,
        payload: BoundedBytes::new(encode_canonical_body(&grant).expect("a WAKE grant fits"))
            .expect("a WAKE grant fits"),
        ext: AllocationBindingExtensions::new(space_wake_grant_tag(room_id, endpoint)),
    })
    .expect("a WAKE grant update fits")
}

fn registration_stores(
    mailboxes: &[SpaceWakeMailbox],
    room_id: RoomId,
    endpoint: IrohEndpointId,
) -> BoundedVec<SpaceWakeStore, SPACE_WAKE_STORES> {
    BoundedVec::new(
        mailboxes
            .iter()
            .take(SPACE_WAKE_STORES)
            .map(|mailbox| SpaceWakeStore {
                route: mailbox.route,
                grant_id: space_wake_grant_id(mailbox.allocation, room_id, endpoint),
                slot: mailbox.slot,
            })
            .collect(),
    )
    .expect("two mailbox stores fit a registration")
}

fn registration_channels(
    channels: &[SpaceWakeChannelChoice],
) -> BoundedVec<SpaceWakeChannel, SPACE_WAKE_CHANNELS> {
    BoundedVec::new(
        channels
            .iter()
            .take(SPACE_WAKE_CHANNELS)
            .map(|choice| SpaceWakeChannel {
                channel: choice.channel,
                state: if choice.all {
                    SpaceWakeChannelState::ALL
                } else {
                    SpaceWakeChannelState::MUTED
                },
            })
            .collect(),
    )
    .expect("sixty-four channel choices fit a registration")
}

fn clear_registration(room_id: RoomId, revision: u32, now_ms: u64) -> SpaceWakeRegistration {
    SpaceWakeRegistration {
        version: hub_core::wire::WireVersion::new(),
        room: room_id,
        stores: BoundedVec::new(Vec::new()).expect("an empty store list fits"),
        level: SpaceWakeLevel::MENTIONS,
        channels: BoundedVec::new(Vec::new()).expect("an empty channel list fits"),
        revision,
        issued_at_ms: now_ms,
        not_after_ms: 0,
        ext: SpaceWakeRegistrationExt::default(),
    }
}

fn level_code(level: SpaceWakeLevel) -> u8 {
    level.0
}

fn upsert_waker(rows: &mut Vec<SpaceWakeWakerRecord>, value: SpaceWakeWakerRecord) {
    if let Some(row) = rows
        .iter_mut()
        .find(|row| row.endpoint == value.endpoint && row.allocation == value.allocation)
    {
        *row = value;
    } else {
        rows.push(value);
    }
}

fn upsert_registration(
    rows: &mut Vec<SpaceWakeRegistrationRecord>,
    value: SpaceWakeRegistrationRecord,
) {
    if let Some(row) = rows.iter_mut().find(|row| row.endpoint == value.endpoint) {
        *row = value;
    } else {
        rows.push(value);
    }
}

mod runtime;
pub use runtime::{SpaceWakeMemberRuntime, SpaceWakeRunError};

#[cfg(test)]
mod tests;
