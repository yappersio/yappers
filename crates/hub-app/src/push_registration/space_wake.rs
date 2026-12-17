//! Member-side Space push (#170): decides the WAKE grant revisions and sealed
//! registrations one phone keeps for each Space, from its existing wake
//! interests and the wakers currently online. Pure planning only; the caller
//! publishes grants and sends frames, then stores [`SpaceWakePlan::state`].
//!
//! A grant lives 30 days and is renewed every 7 (both sides of the stable id),
//! so a phone that never returns stops being woken after 30 days. At most two
//! wakers are used, mirrors first, exactly as the design says.

use hub_core::{
    bounded::BoundedVec,
    ids::{AccountId, DeviceId, IrohEndpointId, RoomId},
    mailbox::ids::{AllocationId, GrantId, SlotId, StoreId},
    space_wake::{
        SPACE_WAKE_CHANNELS, SPACE_WAKE_STORES, SpaceWakeChannel, SpaceWakeChannelState,
        SpaceWakeLevel, SpaceWakeMailboxRoute, SpaceWakeRegistration, SpaceWakeRegistrationExt,
        SpaceWakeStore, waker_order_key,
    },
    wire::X25519PublicKey,
};
use hub_store::{
    SpaceWakeChannelChoice, SpaceWakeMemberRecord, SpaceWakeRegistrationRecord,
    SpaceWakeWakerRecord,
};
use std::collections::BTreeSet;

/// How many waker rows and registrations one member record may hold, as the store validates.
const SPACE_WAKE_MAX_WAKER_ROWS: usize = 4;
const SPACE_WAKE_MAX_REGISTRATIONS: usize = 2;

/// A WAKE grant's absolute lifetime.
pub const SPACE_WAKE_GRANT_LIFETIME_MS: u64 = 30 * 24 * 60 * 60 * 1_000;
/// How often a grant and registration are renewed.
pub const SPACE_WAKE_REFRESH_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
/// The grant's hourly budget, as the design specifies.
pub const SPACE_WAKE_GRANT_WAKES_PER_HOUR: u16 = 30;
/// How many wakers one member registration names at most.
pub const SPACE_WAKE_MAX_WAKERS: usize = 2;

/// One mailbox store this phone can be woken at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceWakeMailbox {
    pub store: StoreId,
    pub allocation: AllocationId,
    /// How a waker dials this mailbox and which push route names it.
    pub mailbox: SpaceWakeMailboxRoute,
    pub slot: SlotId,
}

/// One online device that may act as a waker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpaceWakeWaker {
    pub endpoint: IrohEndpointId,
    pub account: AccountId,
    pub device: DeviceId,
    pub generation: u32,
    pub available_since_ms: u64,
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

impl SpaceWakeSettings {
    pub(crate) fn disabled() -> Self {
        Self {
            enabled: false,
            level: SpaceWakeLevel::MENTIONS,
            channels: Vec::new(),
        }
    }

    fn mutes_fit(&self) -> bool {
        self.channels
            .iter()
            .filter(|choice| !choice.all)
            .nth(SPACE_WAKE_CHANNELS)
            .is_none()
    }
}

/// Everything one plan needs; membership and waker permission are already decided.
#[derive(Clone)]
pub struct SpaceWakeInput<'a> {
    pub room: RoomId,
    pub membership: bool,
    pub mailboxes: &'a [SpaceWakeMailbox],
    pub settings: SpaceWakeSettings,
    pub wakers: &'a [SpaceWakeWaker],
    /// Existing wakers whose account lost `grants_mirror` or membership: they
    /// are revoked even while offline. Others stay through short absences.
    pub lost_standing: &'a [IrohEndpointId],
    /// Absence observed for these exact devices since this presence book started.
    pub observed_absences: &'a [IrohEndpointId],
    /// The account's secret-keyed grant id for (store, allocation, waker), or
    /// `None` when the caller could not derive it. The planner never sees the
    /// mailbox secret.
    pub grant_id: &'a dyn Fn(StoreId, AllocationId, IrohEndpointId) -> Option<GrantId>,
    pub now_ms: u64,
}

/// One side effect the caller must carry out before storing the next state.
#[derive(Clone, PartialEq, Eq)]
pub enum SpaceWakeAction {
    /// Publish one exact grant decision through the account grant ledger.
    Grant {
        allocation: AllocationId,
        endpoint: IrohEndpointId,
        /// Active, or revoked.
        active: bool,
        /// The absolute expiry to ask for; ignored on a revoke.
        not_after_ms: u64,
        /// The grant revision this device asks for; a fresh ledger row uses it
        /// and an existing one continues above its own.
        revision: u32,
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
    policy_pending: bool,
    replacement_pending: bool,
}

// Keep the ACK's time and revision in their existing row. The high bit is
// outside the Unix millisecond range of the wire clock and marks local retry.
const REGISTRATION_DUE: u64 = 1 << 63;

fn mark_registration_due(row: &mut SpaceWakeRegistrationRecord) {
    row.issued_at_ms |= REGISTRATION_DUE;
}

/// Plans the next grants and registrations for one Space.
#[must_use]
pub fn plan(state: &SpaceWakeMemberRecord, input: &SpaceWakeInput<'_>) -> SpaceWakePlan {
    let mut next = state.clone();
    let mut actions = Vec::new();
    let (settings, policy_pending) = normalized_settings(&input.settings);
    if next.route == [0; 8] || input.mailboxes.is_empty() {
        return SpaceWakePlan {
            state: next,
            actions,
            policy_pending,
            replacement_pending: false,
        };
    }

    // Every id this plan can ask for must derive before any decision is
    // composed; a secret that cannot name one leaves the stored state alone.
    if input.mailboxes.iter().any(|mailbox| {
        input.wakers.iter().any(|waker| {
            (input.grant_id)(mailbox.store, mailbox.allocation, waker.endpoint).is_none()
        })
    }) {
        return SpaceWakePlan {
            state: next,
            actions,
            policy_pending,
            replacement_pending: false,
        };
    }

    let keep_absent = input.membership && settings.enabled;
    let desired = if keep_absent {
        choose_wakers(
            input
                .wakers
                .iter()
                .filter(|waker| !input.lost_standing.contains(&waker.endpoint)),
        )
    } else {
        Vec::new()
    };
    let policy_changed =
        state.level != level_code(settings.level) || state.channels != settings.channels;
    // An unanswered clear still needs its address. Retire the old subscription
    // first if the replacement cannot fit alongside it in the saved record.
    let expired: BTreeSet<_> = state
        .registrations
        .iter()
        .filter_map(|row| {
            let latest_grant_expiry = state
                .wakers
                .iter()
                .filter(|waker| waker.endpoint == row.endpoint)
                .map(|waker| waker.not_after_ms)
                .max()
                .unwrap_or(0);
            let registration_expiry =
                (row.issued_at_ms & !REGISTRATION_DUE).saturating_add(SPACE_WAKE_GRANT_LIFETIME_MS);
            (input.now_ms >= latest_grant_expiry.max(registration_expiry)).then_some(row.endpoint)
        })
        .collect();
    next.registrations
        .retain(|row| !expired.contains(&row.endpoint));
    let mut spare = SPACE_WAKE_MAX_REGISTRATIONS.saturating_sub(next.registrations.len());
    let selected: Vec<_> = desired
        .iter()
        .copied()
        .filter(|waker| {
            if next
                .registrations
                .iter()
                .any(|row| row.endpoint == waker.endpoint.into_bytes())
            {
                return true;
            }
            if spare == 0 {
                return false;
            }
            spare -= 1;
            true
        })
        .collect();
    let replacement_pending = desired.len() != selected.len();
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

    // Judge every grant this plan does not use now. A mailbox this device no
    // longer configures is unreachable: its grant goes with it, no publish is
    // possible or needed. A waker that lost its standing is revoked at once;
    // one that is merely offline keeps its grant through the seven-day renewal
    // window, so an app start with an empty presence book writes nothing to
    // the ledger (S1).
    let mut retained_endpoints: BTreeSet<IrohEndpointId> =
        desired.iter().map(|waker| waker.endpoint).collect();
    if keep_absent {
        for row in &state.wakers {
            let endpoint = IrohEndpointId::from_bytes(row.endpoint);
            let configured = input
                .mailboxes
                .iter()
                .any(|mailbox| mailbox.allocation == row.allocation);
            let observed_old = input.observed_absences.contains(&endpoint)
                && row.last_seen_ms != 0
                && input.now_ms.saturating_sub(row.last_seen_ms) >= SPACE_WAKE_REFRESH_MS;
            if retained_endpoints.len() < SPACE_WAKE_MAX_WAKERS
                && row.active
                && configured
                && !input.lost_standing.contains(&endpoint)
                && !observed_old
                && row.not_after_ms > input.now_ms
            {
                retained_endpoints.insert(endpoint);
            }
        }
    }
    for waker in state.wakers.iter() {
        let endpoint = IrohEndpointId::from_bytes(waker.endpoint);
        if selected_pairs.contains(&(endpoint, waker.allocation)) {
            continue;
        }
        let configured = input
            .mailboxes
            .iter()
            .any(|mailbox| mailbox.allocation == waker.allocation);
        if !configured {
            next.wakers.retain(|row| {
                !(row.endpoint == waker.endpoint && row.allocation == waker.allocation)
            });
            continue;
        }
        if !waker.active {
            // A revoked row keeps this device's revision high-water; it is
            // never a wake target and holds no registration.
            continue;
        }
        if !retained_endpoints.contains(&endpoint) {
            actions.push(SpaceWakeAction::Grant {
                allocation: waker.allocation,
                endpoint,
                active: false,
                not_after_ms: waker.not_after_ms,
                revision: waker.revision.saturating_add(1),
            });
            if let Some(row) = next
                .wakers
                .iter_mut()
                .find(|row| row.endpoint == waker.endpoint && row.allocation == waker.allocation)
            {
                row.active = false;
            }
        } else if waker.last_seen_ms == 0
            && let Some(row) = next
                .wakers
                .iter_mut()
                .find(|row| row.endpoint == waker.endpoint && row.allocation == waker.allocation)
        {
            row.last_seen_ms = input.now_ms;
        }
    }

    // Clear every registration of a waker this plan no longer uses, and every
    // one when waking is off or membership ended. A kept-but-offline waker
    // keeps its registration too.
    for registration in state.registrations.iter() {
        if expired.contains(&registration.endpoint) {
            continue;
        }
        let endpoint = IrohEndpointId::from_bytes(registration.endpoint);
        if !retained_endpoints.contains(&endpoint) {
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
        if !keep_absent {
            next.level = 0;
            next.channels.clear();
        }
        cap_member_rows(&mut next, &selected_endpoints);
        return SpaceWakePlan {
            state: next,
            actions,
            policy_pending,
            replacement_pending,
        };
    }

    for waker in selected {
        let mut refreshed = false;
        let mut earliest_expiry = u64::MAX;
        for mailbox in input.mailboxes {
            let Some(id) = (input.grant_id)(mailbox.store, mailbox.allocation, waker.endpoint)
            else {
                continue;
            };
            let existing = state.wakers.iter().find(|row| {
                row.endpoint == waker.endpoint.into_bytes() && row.allocation == mailbox.allocation
            });
            let due = existing.is_none_or(|row| {
                !row.active
                    || row.grant_id != id
                    || input
                        .now_ms
                        .saturating_add(SPACE_WAKE_GRANT_LIFETIME_MS - SPACE_WAKE_REFRESH_MS)
                        >= row.not_after_ms
            });
            if due {
                let not_after = input.now_ms.saturating_add(SPACE_WAKE_GRANT_LIFETIME_MS);
                let revision = existing
                    .filter(|row| row.grant_id == id)
                    .map_or(1, |row| row.revision.saturating_add(1));
                actions.push(SpaceWakeAction::Grant {
                    allocation: mailbox.allocation,
                    endpoint: waker.endpoint,
                    active: true,
                    not_after_ms: not_after,
                    revision,
                });
                upsert_waker(
                    &mut next.wakers,
                    SpaceWakeWakerRecord {
                        endpoint: waker.endpoint.into_bytes(),
                        allocation: mailbox.allocation,
                        grant_id: id,
                        not_after_ms: not_after,
                        mailbox_endpoint: mailbox.mailbox.endpoint,
                        relay_hint: mailbox.mailbox.relay_hint.as_slice().to_vec(),
                        last_seen_ms: input.now_ms,
                        revision,
                        active: true,
                    },
                );
                refreshed = true;
                earliest_expiry = earliest_expiry.min(not_after);
            } else {
                if let Some(row) = next.wakers.iter_mut().find(|row| {
                    row.endpoint == waker.endpoint.into_bytes()
                        && row.allocation == mailbox.allocation
                }) {
                    row.mailbox_endpoint = mailbox.mailbox.endpoint;
                    row.relay_hint = mailbox.mailbox.relay_hint.as_slice().to_vec();
                    row.last_seen_ms = input.now_ms;
                }
                if let Some(row) = existing {
                    earliest_expiry = earliest_expiry.min(row.not_after_ms);
                }
            }
        }

        let settings_changed =
            next.level != level_code(settings.level) || next.channels != settings.channels;
        // Compare the mailbox route too: a moved endpoint or relay must reach
        // the waker even when the allocation and grant id stand.
        let mailboxes_changed = {
            let mut before: Vec<(AllocationId, [u8; 32], Vec<u8>)> = state
                .wakers
                .iter()
                .filter(|row| row.endpoint == waker.endpoint.into_bytes())
                .map(|row| (row.allocation, row.mailbox_endpoint, row.relay_hint.clone()))
                .collect();
            before.sort();
            let mut now: Vec<(AllocationId, [u8; 32], Vec<u8>)> = input
                .mailboxes
                .iter()
                .map(|mailbox| {
                    (
                        mailbox.allocation,
                        mailbox.mailbox.endpoint,
                        mailbox.mailbox.relay_hint.as_slice().to_vec(),
                    )
                })
                .collect();
            now.sort();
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
                || row.account != waker.account
                || row.device != waker.device.into_bytes()
                || row.encryption_key != *waker.encryption_key.as_bytes()
                || row.issued_at_ms & REGISTRATION_DUE != 0
                || row.issued_at_ms < waker.available_since_ms
                || input.now_ms >= row.issued_at_ms.saturating_add(SPACE_WAKE_REFRESH_MS)
        });
        if due {
            let Some(stores) = registration_stores(input, waker.endpoint) else {
                continue;
            };
            let revision = next.revision.saturating_add(1);
            let registration = SpaceWakeRegistration {
                version: hub_core::wire::WireVersion::new(),
                room: input.room,
                stores,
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
    if policy_changed {
        // A retained offline waker still holds the policy it was sent. Mark its row due so the
        // next time it is online it receives the new one instead of waking on the old policy
        // until its seven-day renewal.
        let selected: std::collections::BTreeSet<[u8; 32]> = selected_endpoints
            .iter()
            .map(|endpoint| endpoint.into_bytes())
            .collect();
        for row in &mut next.registrations {
            if !selected.contains(&row.endpoint) {
                mark_registration_due(row);
            }
        }
    }
    cap_member_rows(&mut next, &selected_endpoints);
    SpaceWakePlan {
        state: next,
        actions,
        policy_pending,
        replacement_pending,
    }
}

/// Keeps the next record inside the store's per-record caps, preferring the wakers this plan
/// selected over rows merely retained for an offline waker.
fn cap_member_rows(state: &mut SpaceWakeMemberRecord, selected: &[IrohEndpointId]) {
    let selected: std::collections::BTreeSet<[u8; 32]> = selected
        .iter()
        .map(|endpoint| endpoint.into_bytes())
        .collect();
    state
        .wakers
        .sort_by_key(|row| (!row.active, !selected.contains(&row.endpoint)));
    state.wakers.truncate(SPACE_WAKE_MAX_WAKER_ROWS);
}

fn choose_wakers<'a>(wakers: impl IntoIterator<Item = &'a SpaceWakeWaker>) -> Vec<SpaceWakeWaker> {
    let rank = |waker: &SpaceWakeWaker| waker_order_key(waker.device, waker.mirror);
    let mut ordered: Vec<SpaceWakeWaker> = Vec::new();
    for waker in wakers {
        if let Some(old) = ordered
            .iter_mut()
            .find(|old| old.endpoint == waker.endpoint)
        {
            if rank(waker) >= rank(old) {
                continue;
            }
            *old = *waker;
        } else {
            ordered.push(*waker);
        }
        ordered.sort_by_key(rank);
        ordered.truncate(SPACE_WAKE_MAX_WAKERS);
    }
    ordered
}

fn normalized_settings(settings: &SpaceWakeSettings) -> (SpaceWakeSettings, bool) {
    if !settings.enabled {
        return (SpaceWakeSettings::disabled(), false);
    }
    let mut channels = settings.channels.clone();
    channels.sort_by_key(|choice| (choice.channel, choice.all));
    channels.dedup_by_key(|choice| choice.channel);
    let muted = channels.iter().filter(|choice| !choice.all).count();
    if muted > SPACE_WAKE_CHANNELS {
        // Even mentions-only admits wakes on an omitted mute. Clear this
        // subscription until its policy fits while keeping the source intact.
        return (SpaceWakeSettings::disabled(), true);
    }
    let policy_pending = channels.len() > SPACE_WAKE_CHANNELS;
    let mut all_left = SPACE_WAKE_CHANNELS - muted;
    channels.retain(|choice| {
        if !choice.all {
            return true;
        }
        let fits = all_left > 0;
        all_left = all_left.saturating_sub(1);
        fits
    });
    (
        SpaceWakeSettings {
            enabled: settings.enabled,
            level: settings.level,
            channels,
        },
        policy_pending,
    )
}

fn registration_stores(
    input: &SpaceWakeInput<'_>,
    endpoint: IrohEndpointId,
) -> Option<BoundedVec<SpaceWakeStore, SPACE_WAKE_STORES>> {
    let stores = input
        .mailboxes
        .iter()
        .take(SPACE_WAKE_STORES)
        .map(|mailbox| {
            Some(SpaceWakeStore {
                mailbox: mailbox.mailbox.clone(),
                grant_id: (input.grant_id)(mailbox.store, mailbox.allocation, endpoint)?,
                slot: mailbox.slot,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    BoundedVec::new(stores).ok()
}

fn registration_channels(
    channels: &[SpaceWakeChannelChoice],
) -> BoundedVec<SpaceWakeChannel, SPACE_WAKE_CHANNELS> {
    BoundedVec::new(
        channels
            .iter()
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
#[cfg(test)]
pub(crate) use runtime::{MemberSessions, WakeMember};
pub use runtime::{SpaceWakeMemberRuntime, SpaceWakeRunError};

#[cfg(test)]
mod tests;
