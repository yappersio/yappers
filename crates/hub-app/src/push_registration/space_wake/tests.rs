//! The member planner keeps two wakers, a stable grant per member device and
//! a revocation for every waker or Space it stops using. The account ledger
//! owns the revisions; the planner only names the decision.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::runtime::record_stored_registration;
use super::*;
use hub_core::ids::RoomChannelId;

const NOW: u64 = 1_800_000_000_000;

fn account(byte: u8) -> AccountId {
    AccountId::from_bytes([byte; 32])
}

fn room() -> RoomId {
    RoomId::from_bytes([9; 32])
}

fn mailbox(allocation: u8, route: u8) -> SpaceWakeMailbox {
    SpaceWakeMailbox {
        store: StoreId::from_bytes([allocation; 16]),
        allocation: AllocationId::from_bytes([allocation; 32]),
        mailbox: SpaceWakeMailboxRoute {
            store: StoreId::from_bytes([allocation; 16]),
            endpoint: [allocation; 32],
            relay_hint: hub_core::bounded::BoundedBytes::new(vec![route; 8]).unwrap(),
        },
        slot: SlotId::from_bytes([route; 16]),
    }
}

fn waker(endpoint: u8, mirror: bool) -> SpaceWakeWaker {
    SpaceWakeWaker {
        endpoint: IrohEndpointId::from_bytes([endpoint; 32]),
        account: account(endpoint + 10),
        device: DeviceId::from_bytes([endpoint + 20; 32]),
        generation: 1,
        available_since_ms: 0,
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

fn waker_row(endpoint: u8, allocation: u8) -> SpaceWakeWakerRecord {
    SpaceWakeWakerRecord {
        endpoint: [endpoint; 32],
        allocation: AllocationId::from_bytes([allocation; 32]),
        grant_id: GrantId::from_bytes([endpoint; 16]),
        not_after_ms: NOW + SPACE_WAKE_GRANT_LIFETIME_MS,
        mailbox_endpoint: [allocation; 32],
        relay_hint: Vec::new(),
        last_seen_ms: 0,
        revision: 1,
        active: true,
    }
}

fn registration_row(endpoint: u8) -> SpaceWakeRegistrationRecord {
    SpaceWakeRegistrationRecord {
        endpoint: [endpoint; 32],
        account: account(endpoint + 10),
        device: [endpoint + 20; 32],
        encryption_key: [endpoint + 30; 32],
        revision: 1,
        issued_at_ms: NOW,
    }
}

/// M7: the planner must never compose a member record the store refuses: retained offline rows
/// plus the selected wakers stay inside the store's caps, and the registration
/// retains mutes ahead of optional All overrides.
#[test]
fn a_plan_never_exceeds_the_store_caps() {
    let endpoints = [5, 6];
    let state = SpaceWakeMemberRecord {
        wakers: vec![
            waker_row(5, 1),
            waker_row(5, 2),
            waker_row(6, 1),
            waker_row(6, 2),
        ],
        registrations: endpoints
            .iter()
            .map(|endpoint| registration_row(*endpoint))
            .collect(),
        ..state()
    };
    let mailboxes = [mailbox(1, 21), mailbox(2, 22)];
    let wakers = [waker(7, true)];
    let mut settings = settings(false);
    settings.channels = (1..=70)
        .map(|index| SpaceWakeChannelChoice {
            channel: RoomChannelId::from_bytes([u8::try_from(index).unwrap(); 32]),
            all: index != 70,
        })
        .collect();
    let plan = plan(&state, &input(&mailboxes, &wakers, &settings, NOW));
    assert!(grants(&plan).iter().any(|(_, _, active, _, _)| !active));
    assert!(registrations(&plan).iter().any(|(_, reg)| reg.is_clear()));
    assert!(
        plan.state.wakers.len() <= 4,
        "the store accepts four waker rows"
    );
    assert!(
        plan.state.registrations.len() <= 2,
        "the store accepts two registration rows"
    );
    assert!(
        plan.state.channels.len() <= SPACE_WAKE_CHANNELS,
        "the store accepts the registration's channel cap"
    );
    assert!(plan.state.channels.iter().any(|choice| !choice.all));
    assert!(
        plan.state.wakers.iter().any(|row| row.endpoint == [7; 32]),
        "the selected waker keeps its grants"
    );
    assert!(
        plan.state
            .registrations
            .iter()
            .any(|row| row.endpoint == [7; 32]),
        "the selected waker keeps its registration"
    );
    let (_, sent) = registrations(&plan).pop().unwrap();
    let mut lost_replacement = plan.state;
    super::runtime::rearm_unacknowledged(
        &state,
        &mut lost_replacement,
        wakers[0].endpoint.into_bytes(),
    );
    let next = super::plan(
        &lost_replacement,
        &input(&mailboxes, &wakers, &settings, NOW + 3),
    );
    assert!(
        registrations(&next)
            .iter()
            .any(|(_, reg)| !reg.is_clear() && reg.revision > sent.revision)
    );
}

/// The test's stand-in for the secret-keyed id: deterministic and device-blind.
fn grant_id_for(
    store: StoreId,
    allocation: AllocationId,
    endpoint: IrohEndpointId,
) -> Option<GrantId> {
    let tag = blake3::derive_key(
        "hub.test-space-wake-grant-id.v1",
        &[
            store.as_bytes().as_slice(),
            allocation.as_bytes().as_slice(),
            endpoint.as_bytes().as_slice(),
        ]
        .concat(),
    );
    hub_core::mailbox::allocation_binding::grant_id(allocation, &tag).ok()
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
        lost_standing: &[],
        observed_absences: &[],
        grant_id: &grant_id_for,
        now_ms,
    }
}

fn grants(plan: &SpaceWakePlan) -> Vec<(AllocationId, IrohEndpointId, bool, u64, u32)> {
    plan.actions
        .iter()
        .filter_map(|action| match action {
            SpaceWakeAction::Grant {
                allocation,
                endpoint,
                active,
                not_after_ms,
                revision,
            } => Some((*allocation, *endpoint, *active, *not_after_ms, *revision)),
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
fn registration_003_saved_policy_survives_unknown() {
    let mailboxes = [mailbox(1, 21)];
    let online = [waker(2, true)];
    let original = settings(true);
    let first = plan(&state(), &input(&mailboxes, &online, &original, NOW));
    let (endpoint, registration) = registrations(&first).pop().unwrap();
    let mut saved = first.state;
    record_stored_registration(
        &mut saved,
        endpoint,
        online[0].account,
        online[0].device,
        online[0].encryption_key,
        &registration,
        registration.revision,
    );

    let mut changed = original;
    changed.channels[0].all = false;
    for (routes, wakers) in [(&[][..], &online[..]), (&mailboxes[..], &[][..])] {
        let pending = plan(&saved, &input(routes, wakers, &changed, NOW + 1));
        assert!(pending.actions.is_empty());
        assert_eq!(pending.state, saved, "startup must retain the ACKed policy");
    }

    let recovered = plan(&saved, &input(&mailboxes, &online, &changed, NOW + 30_000));
    let (_, registration) = registrations(&recovered).pop().unwrap();
    assert!(!registration.is_clear());
    assert!(registration.revision > saved.revision);
    let mut lost_ack = recovered.state;
    super::runtime::rearm_unacknowledged(&saved, &mut lost_ack, endpoint.into_bytes());
    assert_eq!(
        lost_ack.registrations[0].revision,
        saved.registrations[0].revision
    );
    let retry_at = NOW + 59_000;
    let retry = plan(&lost_ack, &input(&mailboxes, &online, &changed, retry_at));
    let (_, retried_registration) = registrations(&retry).pop().unwrap();
    assert!(retried_registration.revision > registration.revision);
    assert!(!retried_registration.is_clear());

    for (enabled, membership) in [(false, true), (true, false)] {
        let mut off = input(&mailboxes, &[], &changed, NOW + 31_000);
        off.settings.enabled = enabled;
        off.membership = membership;
        let cleared = plan(&saved, &off);
        assert!(grants(&cleared).iter().all(|grant| !grant.2));
        assert!(registrations(&cleared)[0].1.is_clear());
    }
}

#[test]
fn registration_003_review_lost_acks_survive_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let account = account(1);
    let routes = [mailbox(1, 21)];
    let online = [waker(2, true), waker(3, true)];
    let original = settings(true);
    let saved = plan(&state(), &input(&routes, &online, &original, NOW)).state;
    let endpoint = online[0].endpoint.into_bytes();
    let mut changed = settings(false);
    for enabled in [true, false] {
        changed.enabled = enabled;
        let planned = plan(&saved, &input(&routes, &online[..1], &changed, NOW + 1));
        let (_, sent) = registrations(&planned)
            .into_iter()
            .find(|(waker, _)| waker.into_bytes() == endpoint)
            .unwrap();
        let mut next = planned.state;
        super::runtime::rearm_unacknowledged(&saved, &mut next, endpoint);
        {
            let app = crate::HubApp::open(Some(directory.path())).unwrap();
            app.store()
                .set_space_wake_member(account, room(), &next)
                .unwrap();
        }
        let reopened = crate::HubApp::open(Some(directory.path())).unwrap();
        let reloaded = reopened
            .store()
            .space_wake_member(account, room())
            .unwrap()
            .unwrap();
        assert_eq!(
            reloaded
                .registrations
                .iter()
                .find(|row| row.endpoint == endpoint)
                .unwrap()
                .issued_at_ms,
            NOW,
            "v1 readers must see the actual issue time of the last ACK"
        );
        let retry = plan(&reloaded, &input(&routes, &online, &changed, NOW + 2));
        let (_, retried) = registrations(&retry)
            .into_iter()
            .find(|(waker, _)| waker.into_bytes() == endpoint)
            .unwrap();
        assert_eq!(retried.is_clear(), !enabled);
        assert!(retried.revision > sent.revision);
    }
}

#[test]
fn registration_003_review_replacement_accounts_for_every_displaced_grant() {
    let routes = [mailbox(1, 21), mailbox(2, 22)];
    let before = [waker(2, true), waker(3, true)];
    let after = [waker(4, true)];
    let policy = settings(true);
    let saved = plan(&state(), &input(&routes, &before, &policy, NOW)).state;
    let replaced = plan(&saved, &input(&routes, &after, &policy, NOW + 1));
    for previous in saved.wakers.iter().filter(|row| row.active) {
        let retained = replaced.state.wakers.iter().any(|row| {
            row.endpoint == previous.endpoint && row.allocation == previous.allocation && row.active
        });
        let revoked = grants(&replaced)
            .iter()
            .any(|(allocation, endpoint, active, _, _)| {
                *allocation == previous.allocation
                    && endpoint.into_bytes() == previous.endpoint
                    && !active
            });
        assert!(
            retained || revoked,
            "replacement silently dropped an active grant"
        );
    }
}

#[test]
fn registration_003_policy_overflow_suppresses_a_saved_all_subscription() {
    let mailboxes = [mailbox(1, 21)];
    let online = [waker(2, true)];
    let mut policy = settings(true);
    let saved = plan(&state(), &input(&mailboxes, &online, &policy, NOW)).state;
    policy.channels = (1..=SPACE_WAKE_CHANNELS + 1)
        .map(|index| SpaceWakeChannelChoice {
            channel: RoomChannelId::from_bytes([u8::try_from(index).unwrap(); 32]),
            all: false,
        })
        .collect();
    let suppressed = plan(&saved, &input(&mailboxes, &online, &policy, NOW + 1));
    assert!(suppressed.policy_pending);
    assert!(registrations(&suppressed)[0].1.is_clear());
    assert_eq!(grants(&suppressed).len(), 1);
    assert!(!grants(&suppressed)[0].2);
    assert_eq!(policy.channels.len(), SPACE_WAKE_CHANNELS + 1);

    policy.channels.pop();
    let restored = plan(
        &suppressed.state,
        &input(&mailboxes, &online, &policy, NOW + 2),
    );
    let (_, registration) = registrations(&restored).pop().unwrap();
    assert_eq!(registration.level, SpaceWakeLevel::ALL);
    assert_eq!(registration.channels.len(), SPACE_WAKE_CHANNELS);
    assert!(!restored.policy_pending);
    let directory = tempfile::tempdir().unwrap();
    let app = crate::HubApp::open(Some(directory.path())).unwrap();
    app.store()
        .set_space_wake_member(account(1), room(), &restored.state)
        .unwrap();
}

#[test]
fn a_stored_clear_leaves_no_registration_row() {
    let endpoint = IrohEndpointId::from_bytes([1; 32]);
    let mut state = SpaceWakeMemberRecord {
        revision: 4,
        registrations: vec![SpaceWakeRegistrationRecord {
            endpoint: endpoint.into_bytes(),
            account: account(1),
            device: [2; 32],
            encryption_key: [3; 32],
            revision: 4,
            issued_at_ms: NOW,
        }],
        ..state()
    };
    let clear = clear_registration(room(), 5, NOW);
    record_stored_registration(
        &mut state,
        endpoint,
        account(1),
        DeviceId::from_bytes([2; 32]),
        X25519PublicKey::from_bytes([3; 32]),
        &clear,
        5,
    );
    assert!(
        state.registrations.is_empty(),
        "a stored clear is done and leaves no row to clear again"
    );
    assert_eq!(state.revision, 5);
}

/// M9: a policy change updates the wakers online now; a retained offline row is marked due so
/// it receives the new policy when it returns instead of keeping the old one until renewal.
#[test]
fn a_policy_change_marks_a_retained_offline_registration_due() {
    let state = SpaceWakeMemberRecord {
        level: SpaceWakeLevel::MENTIONS.0,
        wakers: vec![waker_row(5, 1)],
        registrations: vec![registration_row(5)],
        ..state()
    };
    let mailboxes = [mailbox(1, 21), mailbox(2, 22)];
    let wakers = [waker(7, true)];
    let plan = plan(&state, &input(&mailboxes, &wakers, &settings(true), NOW));
    let retained = plan
        .state
        .registrations
        .iter()
        .find(|row| row.endpoint == [5; 32])
        .expect("the offline waker's row is retained");
    assert_eq!(retained.issued_at_ms, NOW, "retain the original issue time");
    let mut returned = waker(5, true);
    returned.available_since_ms = NOW + 1;
    let after = super::plan(
        &plan.state,
        &input(&mailboxes, &[returned, wakers[0]], &settings(true), NOW + 2),
    );
    assert!(
        registrations(&after)
            .iter()
            .any(|(target, reg)| *target == returned.endpoint && reg.level == SpaceWakeLevel::ALL)
    );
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
    for (_, endpoint, active, not_after, _) in &grants {
        assert!(*active);
        assert_eq!(*not_after, NOW + SPACE_WAKE_GRANT_LIFETIME_MS);
        assert!(
            plan.state
                .wakers
                .iter()
                .any(|row| row.endpoint == endpoint.into_bytes())
        );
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
        for store in registration.stores.as_slice() {
            let mailbox = mailboxes
                .iter()
                .find(|mailbox| mailbox.mailbox.store == store.mailbox.store)
                .unwrap();
            assert_eq!(
                store.grant_id,
                grant_id_for(mailbox.store, mailbox.allocation, endpoint).unwrap()
            );
            assert_eq!(store.slot, mailbox.slot);
        }
    }
}

/// Item 2: the member side and the waker election use one order, mirror
/// first and then the device id (never the endpoint).
#[test]
fn three_wakers_rank_by_mirror_then_device_id_not_endpoint() {
    let mailboxes = [mailbox(1, 21)];
    let mut first = waker(1, true);
    first.device = DeviceId::from_bytes([60; 32]);
    let mut second = waker(2, true);
    second.device = DeviceId::from_bytes([20; 32]);
    let mut third = waker(3, true);
    third.device = DeviceId::from_bytes([40; 32]);
    let wakers = [first, second, third];
    let plan = plan(&state(), &input(&mailboxes, &wakers, &settings(false), NOW));
    let selected: Vec<u8> = registrations(&plan)
        .into_iter()
        .map(|(endpoint, _)| endpoint.into_bytes()[0])
        .collect();
    assert_eq!(selected, [2, 3]);
}

#[test]
fn seven_days_renews_the_same_grant_at_the_same_id() {
    let mailboxes = [mailbox(1, 21), mailbox(2, 22)];
    let wakers = [waker(2, true), waker(3, true)];
    let settings = settings(false);
    let first = plan(&state(), &input(&mailboxes, &wakers, &settings, NOW));
    let first_ids: Vec<_> = first.state.wakers.iter().map(|row| row.grant_id).collect();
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
    assert!(grants.iter().all(|(_, _, active, not_after, _)| {
        *active && *not_after == NOW + SPACE_WAKE_REFRESH_MS + 1 + SPACE_WAKE_GRANT_LIFETIME_MS
    }));
    let later_ids: Vec<_> = later.state.wakers.iter().map(|row| row.grant_id).collect();
    assert_eq!(first_ids, later_ids);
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

/// S1: the first tick after an app start has an empty presence book; it
/// writes no grant decision to the ledger.
#[test]
fn an_empty_presence_book_on_startup_writes_nothing_to_the_ledger() {
    let mailboxes = [mailbox(1, 21), mailbox(2, 22)];
    let all = [waker(2, true), waker(3, true)];
    let settings = settings(false);
    let first = plan(&state(), &input(&mailboxes, &all, &settings, NOW));
    let startup = plan(&first.state, &input(&mailboxes, &[], &settings, NOW + 1));
    assert!(grants(&startup).is_empty());
    assert_eq!(startup.state.wakers.len(), 4);
    assert_eq!(startup.state, first.state);
}

/// S1: a waker that merely leaves presence keeps its grant and registration.
/// Only lost standing revokes at once; seven days of absence (the renewal
/// window) revokes the rest.
#[test]
fn an_offline_waker_keeps_its_grant_until_standing_is_lost_or_seven_days_pass() {
    let mailboxes = [mailbox(1, 21), mailbox(2, 22)];
    let all = [waker(2, true), waker(3, true)];
    let settings = settings(false);
    let first = plan(&state(), &input(&mailboxes, &all, &settings, NOW));

    let offline = plan(&first.state, &input(&mailboxes, &[], &settings, NOW + 1));
    assert!(grants(&offline).is_empty());
    assert!(registrations(&offline).is_empty());
    assert_eq!(offline.state.wakers.len(), 4);
    assert_eq!(offline.state.registrations.len(), 2);

    let lost = [IrohEndpointId::from_bytes([2; 32])];
    let mut losing = input(&mailboxes, &[], &settings, NOW + 2);
    losing.lost_standing = &lost;
    let losing = plan(&first.state, &losing);
    let revoked: Vec<_> = grants(&losing)
        .into_iter()
        .filter(|(_, _, active, _, _)| !*active)
        .collect();
    assert_eq!(revoked.len(), 2);
    assert!(
        revoked
            .iter()
            .all(|(_, endpoint, _, _, _)| endpoint.as_bytes()[0] == 2)
    );
    let cleared = registrations(&losing);
    assert_eq!(cleared.len(), 1);
    assert_eq!(cleared[0].0.into_bytes()[0], 2);
    assert!(cleared[0].1.is_clear());
    assert_eq!(losing.state.wakers.len(), 4);
    assert_eq!(
        losing.state.wakers.iter().filter(|row| !row.active).count(),
        2,
        "the revoked waker keeps its high-water rows"
    );
    assert_eq!(losing.state.registrations.len(), 1);

    let mut gone_input = input(&mailboxes, &[], &settings, NOW + SPACE_WAKE_REFRESH_MS + 1);
    assert!(
        plan(&first.state, &gone_input).actions.is_empty(),
        "startup has no evidence about these devices"
    );
    let observed = all.map(|waker| waker.endpoint);
    gone_input.observed_absences = &observed;
    let gone = plan(&first.state, &gone_input);
    assert_eq!(grants(&gone).len(), 4);
    assert!(grants(&gone).iter().all(|(_, _, active, _, _)| !*active));
    assert_eq!(gone.state.wakers.len(), 4);
    assert!(gone.state.wakers.iter().all(|row| !row.active));
    assert_eq!(gone.state.registrations.len(), 0);
}

#[test]
fn a_reactivation_uses_the_waker_rows_high_water_revision() {
    let mailboxes = [mailbox(1, 21)];
    let all = [waker(2, true)];
    let settings = settings(false);
    let first = plan(&state(), &input(&mailboxes, &all, &settings, NOW));
    assert_eq!(first.state.wakers.len(), 1);
    assert_eq!(first.state.wakers[0].revision, 1);

    // The runtime stored the composed revoke at revision 2; the ledger row
    // then retired. The local row keeps the high-water and the account.
    let mut revoked_state = first.state.clone();
    revoked_state.wakers[0].active = false;
    revoked_state.wakers[0].revision = 2;
    revoked_state.registrations.clear();

    let again = plan(&revoked_state, &input(&mailboxes, &all, &settings, NOW + 1));
    let grants = grants(&again);
    assert_eq!(grants.len(), 1);
    assert!(grants[0].2, "the grant is active again");
    assert_eq!(
        grants[0].4, 3,
        "the re-activation continues above the revoked revision"
    );
    assert_eq!(again.state.wakers[0].revision, 3);
    assert!(again.state.wakers[0].active);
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
        let grants = grants(&later);
        assert_eq!(grants.len(), 1);
        assert!(!grants[0].2);
        assert!(registrations(&later)[0].1.is_clear());
        assert_eq!(later.state.wakers.len(), 1);
        assert!(!later.state.wakers[0].active);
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

/// Item 11: the same allocation with a moved mailbox endpoint or relay hint
/// re-registers the waker; it is not mistaken for an unchanged route.
#[test]
fn a_moved_mailbox_endpoint_or_relay_re_registers_the_same_waker() {
    let mailboxes = [mailbox(1, 21)];
    let all = [waker(2, true)];
    let settings = settings(false);
    let first = plan(&state(), &input(&mailboxes, &all, &settings, NOW));

    let mut moved = mailboxes[0].clone();
    moved.mailbox.endpoint = [99; 32];
    let endpoint = plan(
        &first.state,
        &input(&[moved.clone()], &all, &settings, NOW + 1),
    );
    assert!(grants(&endpoint).is_empty());
    let sent = registrations(&endpoint);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1.revision, 2);
    assert_eq!(sent[0].1.stores.as_slice()[0].mailbox.endpoint, [99; 32]);

    let mut relayed = moved;
    relayed.mailbox.relay_hint =
        hub_core::bounded::BoundedBytes::new(b"https://relay.example".to_vec()).unwrap();
    let relay = plan(
        &endpoint.state,
        &input(&[relayed], &all, &settings, NOW + 2),
    );
    assert!(grants(&relay).is_empty());
    let sent = registrations(&relay);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1.revision, 3);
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

#[test]
fn registration_003_review_returned_waker_is_immediately_due() {
    let routes = [mailbox(1, 21)];
    let original = settings(true);
    let mut online = [waker(2, true)];
    let initial = plan(&state(), &input(&routes, &online, &original, NOW));
    let (_, first_registration) = registrations(&initial).pop().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let waker_app = crate::HubApp::open(Some(directory.path())).unwrap();
    let remote = waker_app.store();
    let member = account(1);
    let device = DeviceId::from_bytes([9; 32]);
    remote
        .set_space_wake_registration(room(), member, device, &first_registration)
        .unwrap();
    remote.clear_space_wake_registrations(room()).unwrap();
    assert!(
        remote
            .space_wake_registration(room(), member, device)
            .unwrap()
            .is_none()
    );
    let saved = initial.state;
    online[0].available_since_ms = NOW + 5_000;
    let retry = plan(&saved, &input(&routes, &online, &original, NOW + 5_001));
    let (endpoint, registration) = registrations(&retry).pop().unwrap();
    assert!(registration.issued_at_ms - NOW < 60_000);
    assert_eq!(
        remote
            .set_space_wake_registration(room(), member, device, &registration)
            .unwrap(),
        registration.revision,
    );
    assert_eq!(
        remote
            .space_wake_registration(room(), member, device)
            .unwrap(),
        Some(registration.clone())
    );
    let mut acked = retry.state;
    record_stored_registration(
        &mut acked,
        endpoint,
        online[0].account,
        online[0].device,
        online[0].encryption_key,
        &registration,
        registration.revision,
    );
    assert!(
        plan(&acked, &input(&routes, &online, &original, NOW + 15_000))
            .actions
            .is_empty()
    );
}

#[test]
fn registration_003_space_wake_two_refused_clears_leave_capacity_after_reopen() {
    let routes = [mailbox(1, 21), mailbox(2, 22)];
    let before = [waker(2, true), waker(3, true)];
    let policy = settings(true);
    let saved = plan(&state(), &input(&routes, &before, &policy, NOW)).state;
    let lost = before.map(|w| w.endpoint);
    let mut cleanup = input(&routes, &[], &policy, NOW + 1);
    cleanup.lost_standing = &lost;
    let mut waiting = plan(&saved, &cleanup).state;
    assert!(waiting.wakers.iter().all(|row| !row.active));
    for endpoint in lost {
        runtime::rearm_unacknowledged(&saved, &mut waiting, endpoint.into_bytes());
    }
    let directory = tempfile::tempdir().unwrap();
    {
        let app = crate::HubApp::open(Some(directory.path())).unwrap();
        app.store()
            .set_space_wake_member(account(1), room(), &waiting)
            .unwrap();
    }
    let app = crate::HubApp::open(Some(directory.path())).unwrap();
    let held = app
        .store()
        .space_wake_member(account(1), room())
        .unwrap()
        .unwrap();
    let replacement = waker(4, true);
    let online = [replacement];
    let mut ready = input(&routes, &online, &policy, NOW + 5_000);
    ready.lost_standing = &lost;
    let next = plan(&held, &ready);
    let (_, sent) = registrations(&next)
        .into_iter()
        .find(|(target, reg)| *target == replacement.endpoint && !reg.is_clear())
        .expect("revoked grants must free active capacity");
    let mut committing = next.state;
    for endpoint in lost {
        runtime::rearm_unacknowledged(&held, &mut committing, endpoint.into_bytes());
    }
    record_stored_registration(
        &mut committing,
        replacement.endpoint,
        replacement.account,
        replacement.device,
        replacement.encryption_key,
        &sent,
        sent.revision,
    );
    app.store()
        .set_space_wake_member(account(1), room(), &committing)
        .unwrap();
    assert!(
        committing
            .wakers
            .iter()
            .any(|row| row.active && row.endpoint == replacement.endpoint.into_bytes())
    );
}
