//! The member planner keeps two wakers, stable grant ids, seven-day renewal
//! and a revocation for every waker or Space it stops using.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use hub_core::{codec::decode_canonical_body, ids::RoomChannelId};

const NOW: u64 = 1_800_000_000_000;

fn account(byte: u8) -> AccountId {
    AccountId::from_bytes([byte; 32])
}

fn room() -> RoomId {
    RoomId::from_bytes([9; 32])
}

fn mailbox(allocation: u8, route: u8) -> SpaceWakeMailbox {
    SpaceWakeMailbox {
        store: hub_core::mailbox::ids::StoreId::from_bytes([allocation; 16]),
        allocation: AllocationId::from_bytes([allocation; 32]),
        route: [route; 8],
        slot: SlotId::from_bytes([route; 16]),
    }
}

fn waker(endpoint: u8, mirror: bool) -> SpaceWakeWaker {
    SpaceWakeWaker {
        endpoint: IrohEndpointId::from_bytes([endpoint; 32]),
        account: account(endpoint + 10),
        device: DeviceId::from_bytes([endpoint + 20; 32]),
        encryption_key: X25519PublicKey::from_bytes([endpoint + 30; 32]),
        mirror,
    }
}

fn settings(all: bool) -> SpaceWakeSettings {
    SpaceWakeSettings {
        enabled: true,
        level: if all {
            SpaceWakeLevel::ALL
        } else {
            SpaceWakeLevel::MENTIONS
        },
        channels: vec![
            SpaceWakeChannelChoice {
                channel: RoomChannelId::from_bytes([4; 32]),
                all: true,
            },
            SpaceWakeChannelChoice {
                channel: RoomChannelId::from_bytes([3; 32]),
                all: false,
            },
        ],
    }
}

fn state() -> SpaceWakeMemberRecord {
    SpaceWakeMemberRecord {
        route: [7; 8],
        ..Default::default()
    }
}

fn input<'a>(
    mailboxes: &'a [SpaceWakeMailbox],
    wakers: &'a [SpaceWakeWaker],
    settings: &'a SpaceWakeSettings,
    now_ms: u64,
) -> SpaceWakeInput<'a> {
    SpaceWakeInput {
        room: room(),
        membership: true,
        mailboxes,
        settings: settings.clone(),
        wakers,
        now_ms,
    }
}

fn grants(plan: &SpaceWakePlan) -> Vec<(AllocationId, IrohEndpointId, WakeGrant)> {
    plan.actions
        .iter()
        .filter_map(|action| match action {
            SpaceWakeAction::Grant {
                allocation,
                endpoint,
                update,
            } => {
                let (update, unknown) = update.decode_preserving_unknown().unwrap();
                assert!(unknown.is_none());
                Some((
                    *allocation,
                    *endpoint,
                    decode_canonical_body(update.payload.as_slice()).unwrap(),
                ))
            }
            _ => None,
        })
        .collect()
}

fn registrations(plan: &SpaceWakePlan) -> Vec<(IrohEndpointId, SpaceWakeRegistration)> {
    plan.actions
        .iter()
        .filter_map(|action| match action {
            SpaceWakeAction::Register {
                endpoint,
                registration,
                ..
            } => Some((*endpoint, registration.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn the_first_plan_uses_two_mirrors_first_and_names_both_mailboxes() {
    let mailboxes = [mailbox(1, 21), mailbox(2, 22)];
    let wakers = [waker(1, false), waker(2, true), waker(3, true)];
    let settings = settings(true);
    let plan = plan(&state(), &input(&mailboxes, &wakers, &settings, NOW));

    let endpoints: Vec<_> = registrations(&plan)
        .into_iter()
        .map(|(endpoint, _)| endpoint.into_bytes()[0])
        .collect();
    assert_eq!(endpoints, [2, 3]);
    assert_eq!(plan.state.wakers.len(), 4);
    assert_eq!(plan.state.registrations.len(), 2);
    let grants = grants(&plan);
    assert_eq!(grants.len(), 4);
    for (allocation, endpoint, grant) in grants {
        assert_eq!(grant.state, GrantState::ACTIVE);
        assert_eq!(grant.revision, 1);
        assert_eq!(grant.wakes_per_hour, 30);
        assert_eq!(grant.not_after_ms, NOW + SPACE_WAKE_GRANT_LIFETIME_MS);
        assert_eq!(grant.waker_endpoint, endpoint.into_bytes());
        assert_eq!(grant.id, space_wake_grant_id(allocation, room(), endpoint));
    }
    for (endpoint, registration) in registrations(&plan) {
        assert_eq!(registration.room, room());
        assert_eq!(registration.stores.len(), 2);
        assert_eq!(registration.level, SpaceWakeLevel::ALL);
        assert_eq!(
            registration
                .channels
                .as_slice()
                .iter()
                .map(|choice| (choice.channel, choice.state))
                .collect::<Vec<_>>(),
            [
                (
                    RoomChannelId::from_bytes([3; 32]),
                    SpaceWakeChannelState::MUTED
                ),
                (
                    RoomChannelId::from_bytes([4; 32]),
                    SpaceWakeChannelState::ALL
                ),
            ]
        );
        assert_eq!(
            registration.not_after_ms,
            NOW + SPACE_WAKE_GRANT_LIFETIME_MS
        );
        assert!(
            registration
                .stores
                .as_slice()
                .iter()
                .all(|store| store.grant_id
                    == space_wake_grant_id(
                        if store.route == [21; 8] {
                            mailboxes[0].allocation
                        } else {
                            mailboxes[1].allocation
                        },
                        room(),
                        endpoint
                    ))
        );
    }
}

#[test]
fn seven_days_renews_the_same_grant_ids_at_higher_revisions() {
    let mailboxes = [mailbox(1, 21), mailbox(2, 22)];
    let wakers = [waker(2, true), waker(3, true)];
    let settings = settings(false);
    let first = plan(&state(), &input(&mailboxes, &wakers, &settings, NOW));
    let later = plan(
        &first.state,
        &input(
            &mailboxes,
            &wakers,
            &settings,
            NOW + SPACE_WAKE_REFRESH_MS + 1,
        ),
    );
    let grants = grants(&later);
    assert_eq!(grants.len(), 4);
    assert!(grants.iter().all(|(_, _, grant)| grant.revision == 2));
    assert!(grants.iter().all(|(allocation, endpoint, grant)| {
        grant.id == space_wake_grant_id(*allocation, room(), *endpoint)
    }));
    let mut revisions: Vec<u32> = registrations(&later)
        .iter()
        .map(|(_, registration)| registration.revision)
        .collect();
    revisions.sort_unstable();
    assert_eq!(revisions, [3, 4]);

    let six_days = plan(
        &first.state,
        &input(
            &mailboxes,
            &wakers,
            &settings,
            NOW + SPACE_WAKE_REFRESH_MS - 1,
        ),
    );
    assert!(six_days.actions.is_empty());
}

#[test]
fn a_waker_that_leaves_is_revoked_and_cleared() {
    let mailboxes = [mailbox(1, 21), mailbox(2, 22)];
    let all = [waker(2, true), waker(3, true)];
    let settings = settings(false);
    let first = plan(&state(), &input(&mailboxes, &all, &settings, NOW));
    let still = [waker(2, true)];
    let later = plan(&first.state, &input(&mailboxes, &still, &settings, NOW + 1));
    let revoked: Vec<_> = grants(&later)
        .into_iter()
        .filter(|(_, _, grant)| grant.state == GrantState::REVOKED)
        .collect();
    assert_eq!(revoked.len(), 2);
    assert!(revoked.iter().all(|(_, _, grant)| grant.revision == 2));
    let cleared = registrations(&later);
    assert_eq!(cleared.len(), 1);
    assert_eq!(cleared[0].0.into_bytes()[0], 3);
    assert!(cleared[0].1.is_clear());
    assert_eq!(later.state.wakers.len(), 2);
    assert_eq!(later.state.registrations.len(), 1);
}

#[test]
fn disabled_or_removed_membership_revokes_and_clears_everything() {
    let mailboxes = [mailbox(1, 21)];
    let all = [waker(2, true)];
    let settings = settings(false);
    let first = plan(&state(), &input(&mailboxes, &all, &settings, NOW));
    for (enabled, membership) in [(false, true), (true, false)] {
        let mut input = input(&mailboxes, &all, &settings, NOW + 1);
        input.membership = membership;
        if !enabled {
            input.settings.enabled = false;
        }
        let later = plan(&first.state, &input);
        assert_eq!(grants(&later).len(), 1);
        assert_eq!(grants(&later)[0].2.state, GrantState::REVOKED);
        assert!(registrations(&later)[0].1.is_clear());
        assert!(later.state.wakers.is_empty());
        assert!(later.state.registrations.is_empty());
        assert_eq!(later.state.level, 0);
    }
}

#[test]
fn a_channel_override_change_only_raises_the_registration_revision() {
    let mailboxes = [mailbox(1, 21)];
    let all = [waker(2, true)];
    let first = plan(&state(), &input(&mailboxes, &all, &settings(false), NOW));
    let mut changed = settings(false);
    changed.channels[0].all = false;
    let later = plan(&first.state, &input(&mailboxes, &all, &changed, NOW + 1));
    assert!(grants(&later).is_empty());
    let registrations = registrations(&later);
    assert_eq!(registrations.len(), 1);
    assert_eq!(registrations[0].1.revision, 2);
    assert_eq!(
        registrations[0].1.channels.as_slice()[1].state,
        SpaceWakeChannelState::MUTED
    );
}

#[test]
fn adding_or_removing_a_mailbox_re_registers_the_same_waker() {
    let all = [waker(2, true)];
    let settings = settings(false);
    let one = [mailbox(1, 21)];
    let two = [mailbox(1, 21), mailbox(2, 22)];
    let first = plan(&state(), &input(&one, &all, &settings, NOW));
    let added = plan(&first.state, &input(&two, &all, &settings, NOW + 1));
    assert_eq!(grants(&added).len(), 1);
    assert_eq!(grants(&added)[0].0, two[1].allocation);
    assert_eq!(registrations(&added).len(), 1);
    assert_eq!(registrations(&added)[0].1.stores.len(), 2);
    let removed = plan(&added.state, &input(&one, &all, &settings, NOW + 2));
    assert!(grants(&removed).is_empty());
    assert_eq!(registrations(&removed).len(), 1);
    assert_eq!(registrations(&removed)[0].1.stores.len(), 1);
}

#[test]
fn a_mailbox_no_longer_configured_drops_its_grant_without_publishing() {
    let mailboxes = [mailbox(1, 21)];
    let all = [waker(2, true)];
    let settings = settings(false);
    let first = plan(&state(), &input(&mailboxes, &all, &settings, NOW));
    let other = [mailbox(2, 22)];
    let later = plan(&first.state, &input(&other, &[], &settings, NOW + 1));
    assert!(grants(&later).is_empty());
    assert!(later.state.wakers.is_empty());
    assert_eq!(registrations(&later).len(), 1);
    assert!(registrations(&later)[0].1.is_clear());
}

#[test]
fn no_route_or_no_mailbox_never_changes_anything() {
    let mailboxes = [mailbox(1, 21)];
    let all = [waker(2, true)];
    let settings = settings(false);
    let plan_without_route = plan(
        &SpaceWakeMemberRecord::default(),
        &input(&mailboxes, &all, &settings, NOW),
    );
    assert!(plan_without_route.actions.is_empty());
    let plan_without_mailbox = plan(&state(), &input(&[], &all, &settings, NOW));
    assert!(plan_without_mailbox.actions.is_empty());
}
