use std::convert::Infallible;

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomOperationId},
    limits::{ALLOWED_CLOCK_SKEW_MS, SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS},
};

use super::*;

const SUBJECT: AccountId = AccountId::from_bytes([7; 32]);
const SPARED: AccountId = AccountId::from_bytes([6; 32]);
const CHANNEL: RoomChannelId = RoomChannelId::from_bytes([8; 32]);
const OTHER_CHANNEL: RoomChannelId = RoomChannelId::from_bytes([9; 32]);

fn id(byte: u8) -> RoomOperationId {
    RoomOperationId::from_bytes([byte; 32])
}

fn purge(byte: u8, created_at_ms: u64, since_ms: u64) -> ModerationRecord {
    ModerationRecord::Purge {
        subject_account_id: SUBJECT,
        purge: ModerationPurge {
            operation_id: id(byte),
            created_at_ms,
            since_ms,
        },
    }
}

fn setting(byte: u8, created_at_ms: u64, value: u32) -> ModerationSetting {
    ModerationSetting {
        operation_id: id(byte),
        created_at_ms,
        value,
    }
}

fn not_held(_: RoomOperationId) -> Result<bool, Infallible> {
    Ok(false)
}

/// A purge covers its subject's creates signed in its window and written
/// before it, none signed before the window, and no other account's.
#[test]
fn purge_covers_the_subjects_content_in_the_window_and_before_it() {
    let purge_at = 10_000_000;
    let moderation = SpaceModeration::from_records(&[purge(1, purge_at, purge_at - 3_600_000)]);
    let covered = |at| moderation.purge_covering(SUBJECT, at, not_held).unwrap();
    assert_eq!(covered(purge_at - 3_600_000), Some(id(1)));
    assert_eq!(covered(purge_at - 1), Some(id(1)));
    assert_eq!(covered(purge_at - 3_600_001), None);
    let other = AccountId::from_bytes([3; 32]);
    assert_eq!(
        moderation
            .purge_covering(other, purge_at - 1, not_held)
            .unwrap(),
        None
    );
    // "All": a window from 0 reaches the first message ever signed.
    let all = SpaceModeration::from_records(&[purge(2, purge_at, 0)]);
    assert_eq!(
        all.purge_covering(SUBJECT, 0, not_held).unwrap(),
        Some(id(2))
    );
}

/// Decision D1: a create is before the purge exactly when its anchor does
/// not hold it, whatever its signed time says; one anchored past the purge
/// stays, even backdated into the window, and one dated far past the purge
/// under an anchor that does not hold it is covered all the same.
#[test]
fn content_anchored_past_the_purge_stays() {
    let purge_at = 1_000_000;
    let moderation = SpaceModeration::from_records(&[purge(1, purge_at, 0)]);
    let held = |_: RoomOperationId| -> Result<bool, Infallible> { Ok(true) };
    assert_eq!(moderation.purge_covering(SUBJECT, 5, held).unwrap(), None);
    assert_eq!(
        moderation.purge_covering(SUBJECT, 5, not_held).unwrap(),
        Some(id(1))
    );
    // Anchored before the purge, a create dated past the skew is still its.
    assert_eq!(
        moderation
            .purge_covering(SUBJECT, purge_at + 10 * ALLOWED_CLOCK_SKEW_MS, not_held)
            .unwrap(),
        Some(id(1))
    );
}

/// A prune covers its channel's creates signed before its cutoff, keeps the
/// pins it names, and reaches no other channel.
#[test]
fn prune_covers_content_before_the_cutoff_and_keeps_pins() {
    let moderation = SpaceModeration::from_records(&[ModerationRecord::Prune {
        channel_id: CHANNEL,
        prune: ModerationPrune {
            operation_id: id(5),
            created_at_ms: 9_000,
            before_ms: 5_000,
            kept: vec![id(20), id(30)],
            spared: vec![SPARED],
        },
    }]);
    assert_eq!(
        moderation.prune_covering(CHANNEL, id(21), SUBJECT, 4_999),
        Some(id(5))
    );
    assert_eq!(
        moderation.prune_covering(CHANNEL, id(21), SUBJECT, 5_000),
        None
    );
    assert_eq!(
        moderation.prune_covering(CHANNEL, id(30), SUBJECT, 10),
        None
    );
    assert_eq!(
        moderation.prune_covering(OTHER_CHANNEL, id(21), SUBJECT, 10),
        None
    );
    // Hostile audit GV-1: a spared author's create stays, whatever its time.
    assert_eq!(moderation.prune_covering(CHANNEL, id(22), SPARED, 10), None);
    assert_eq!(moderation.prune_floor(CHANNEL), Some(5_000));
    assert_eq!(moderation.prune_floor(OTHER_CHANNEL), None);
}

/// Decision D3: of six creates within five seconds the sixth has no effect,
/// and a create once the oldest of its five predecessors left the window
/// has its effect again.
#[test]
fn sixth_create_within_five_seconds_has_no_effect() {
    let previous = [4_000, 3_000, 2_000, 1_000, 500];
    assert!(over_rate_limit(4_100, &previous));
    assert!(over_rate_limit(
        500 + SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS - 1,
        &previous
    ));
    assert!(!over_rate_limit(
        500 + SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS,
        &previous
    ));
    assert!(!over_rate_limit(4_100, &previous[..4]));
    assert_eq!(
        rate_limit_free_at(&previous),
        Some(500 + SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS)
    );
    assert_eq!(rate_limit_free_at(&previous[..4]), None);
}

/// Decision D4: the interval in force for a create is the latest one signed
/// no later than its signed time plus the skew, and a member's create within
/// it after its previous one has no effect.
#[test]
fn slow_mode_in_force_at_signed_time_plus_skew() {
    let set_at = 10_000_000;
    let moderation = SpaceModeration::from_records(&[
        ModerationRecord::SlowMode {
            channel_id: CHANNEL,
            setting: setting(1, set_at, 60),
        },
        ModerationRecord::SlowMode {
            channel_id: CHANNEL,
            setting: setting(2, set_at + 1_000_000, 0),
        },
    ]);
    let before_skew = set_at - ALLOWED_CLOCK_SKEW_MS;
    assert_eq!(moderation.slow_mode_seconds_at(CHANNEL, before_skew - 1), 0);
    assert_eq!(moderation.slow_mode_seconds_at(CHANNEL, before_skew), 60);
    assert_eq!(
        moderation.slow_mode_seconds_at(CHANNEL, set_at + 699_999),
        60
    );
    assert_eq!(
        moderation.slow_mode_seconds_at(CHANNEL, set_at + 700_000),
        0
    );
    assert_eq!(moderation.slow_mode_seconds_at(OTHER_CHANNEL, set_at), 0);
    assert_eq!(moderation.slow_mode_seconds(CHANNEL), 0);
    assert!(within_slow_mode(set_at + 59_999, Some(set_at), 60));
    assert!(!within_slow_mode(set_at + 60_000, Some(set_at), 60));
    assert!(!within_slow_mode(set_at + 1, None, 60));
    assert!(!within_slow_mode(set_at + 1, Some(set_at), 0));
}

/// Decision D7: a create signed within the wait after its author joined has
/// no effect; the wait in force is read at the create's signed time.
#[test]
fn new_member_wait_reads_the_wait_in_force() {
    let moderation = SpaceModeration::from_records(&[ModerationRecord::NewMemberWait(setting(
        1, 1_000_000, 10,
    ))]);
    assert_eq!(moderation.new_member_wait_minutes_at(1_000_000), 10);
    assert_eq!(
        moderation.new_member_wait_minutes_at(1_000_000 - ALLOWED_CLOCK_SKEW_MS - 1),
        0
    );
    assert!(within_new_member_wait(2_000_000 + 599_999, 2_000_000, 10));
    assert!(!within_new_member_wait(2_000_000 + 600_000, 2_000_000, 10));
    assert!(!within_new_member_wait(2_000_000, 2_000_000, 0));
    assert_eq!(new_member_wait_free_at(2_000_000, 10), Some(2_600_000));
}

/// 6e E3: a newcomer's probation lasts a day from its join, and only while
/// the Space keeps a new-member wait.
#[test]
fn newcomer_probation_lasts_a_day_under_a_wait() {
    let joined = 2_000_000;
    assert!(within_newcomer_probation(joined, joined, 10));
    assert!(within_newcomer_probation(
        joined + NEWCOMER_PROBATION_MS - 1,
        joined,
        10
    ));
    assert!(!within_newcomer_probation(
        joined + NEWCOMER_PROBATION_MS,
        joined,
        10
    ));
    assert!(!within_newcomer_probation(joined + 1, joined, 0));
}

/// The moderation built from the same records in two arrival orders is the
/// same, and so is every verdict read off it.
#[test]
fn two_arrival_orders_give_the_same_verdicts() {
    let records = vec![
        purge(1, 50_000, 0),
        purge(2, 40_000, 30_000),
        ModerationRecord::Prune {
            channel_id: CHANNEL,
            prune: ModerationPrune {
                operation_id: id(3),
                created_at_ms: 60_000,
                before_ms: 20_000,
                kept: Vec::new(),
                spared: Vec::new(),
            },
        },
        ModerationRecord::SlowMode {
            channel_id: CHANNEL,
            setting: setting(4, 70_000, 30),
        },
        ModerationRecord::SlowMode {
            channel_id: CHANNEL,
            setting: setting(5, 70_000, 120),
        },
        ModerationRecord::NewMemberWait(setting(6, 80_000, 5)),
    ];
    let forward = SpaceModeration::from_records(&records);
    let reversed: Vec<ModerationRecord> = records.iter().rev().cloned().collect();
    let backward = SpaceModeration::from_records(&reversed);
    assert_eq!(forward, backward);
    // Two settings signed at once: the one of greater id is in force.
    assert_eq!(forward.slow_mode_seconds(CHANNEL), 120);
    assert_eq!(forward.purges_of(SUBJECT)[0].operation_id, id(2));
    assert!(!forward.is_empty());
    assert!(SpaceModeration::default().is_empty());
}

fn timeout(byte: u8, created_at_ms: u64, until_ms: u64) -> ModerationRecord {
    ModerationRecord::Timeout {
        subject_account_id: SUBJECT,
        timeout: ModerationTimeout {
            operation_id: id(byte),
            created_at_ms,
            until_ms,
        },
    }
}

/// Moderation pack: a timeout covers its subject's creates signed while it
/// is in force -- from its own signed time until its end -- and none before
/// or after it, whatever order the versions came in; a lift ends it early,
/// and what was signed during it stays covered. No skew reaches back before
/// either version's signed time (swarm 2026-12-05).
#[test]
fn a_timeout_covers_what_its_subject_signs_while_it_is_in_force() {
    let at = 10_000_000;
    let until = at + 3_600_000;
    let lift_at = at + 1_200_000;
    for records in [
        vec![timeout(1, at, until), timeout(2, lift_at, 0)],
        vec![timeout(2, lift_at, 0), timeout(1, at, until)],
    ] {
        let moderation = SpaceModeration::from_records(&records);
        let covered = |signed| {
            moderation
                .timeout_covering(SUBJECT, signed, not_held)
                .unwrap()
        };
        // Before: anything signed earlier than the timeout, however close.
        assert_eq!(covered(at - ALLOWED_CLOCK_SKEW_MS - 1), None);
        assert_eq!(covered(at - ALLOWED_CLOCK_SKEW_MS), None);
        assert_eq!(covered(at - 1), None);
        // During, from its signed time.
        assert_eq!(covered(at), Some(id(1)));
        assert_eq!(covered(at + 60_000), Some(id(1)));
        // Just before the lift it still lasts; from the lift nothing is.
        assert_eq!(covered(lift_at - 1), Some(id(1)));
        assert_eq!(covered(lift_at), None);
        assert_eq!(covered(lift_at + 1), None);
        assert_eq!(
            moderation.timeout_until_at(SUBJECT, at + 60_000),
            Some(until)
        );
        assert_eq!(moderation.timeout_until_at(SUBJECT, lift_at + 1), None);
        let other = AccountId::from_bytes([3; 32]);
        assert_eq!(
            moderation
                .timeout_covering(other, at + 60_000, not_held)
                .unwrap(),
            None
        );
    }
    // Without a lift, it ends at its end.
    let moderation = SpaceModeration::from_records(&[timeout(1, at, until)]);
    let covered = |signed| {
        moderation
            .timeout_covering(SUBJECT, signed, not_held)
            .unwrap()
    };
    assert_eq!(covered(until - 1), Some(id(1)));
    assert_eq!(covered(until), None);
    assert_eq!(moderation.timeout_until_at(SUBJECT, until), None);
}

/// A create backdated before the timeout stands, unless its lane anchor
/// held the timeout: its author had seen it.
#[test]
fn a_backdated_create_escapes_a_timeout_only_if_its_anchor_did_not_hold_it() {
    let at = 10_000_000;
    let moderation = SpaceModeration::from_records(&[timeout(1, at, at + 600_000)]);
    let backdated = at - ALLOWED_CLOCK_SKEW_MS - 60_000;
    assert_eq!(
        moderation
            .timeout_covering(SUBJECT, backdated, not_held)
            .unwrap(),
        None
    );
    assert_eq!(
        moderation
            .timeout_covering(SUBJECT, backdated, |_| Ok::<_, Infallible>(true))
            .unwrap(),
        Some(id(1))
    );
}

/// A timeout may end at most a week after it was signed, the skew included;
/// a lift always may.
#[test]
fn a_timeout_ends_within_a_week_of_its_signing() {
    let at = 10_000_000;
    let week = hub_core::limits::MEMBER_TIMEOUT_MAX_MS;
    assert!(timeout_until_allowed(0, at));
    assert!(timeout_until_allowed(at + week + ALLOWED_CLOCK_SKEW_MS, at));
    assert!(!timeout_until_allowed(
        at + week + ALLOWED_CLOCK_SKEW_MS + 1,
        at
    ));
}

/// The join guard in force for a record is the latest version signed no
/// later than it plus the skew.
#[test]
fn the_join_guard_in_force_is_the_latest_signed_before_the_record() {
    let guard = |byte, created_at_ms, lockdown| {
        ModerationRecord::JoinGuard(JoinGuardVersion {
            operation_id: id(byte),
            created_at_ms,
            lockdown,
            max_joins: 0,
            per_minutes: 0,
            invite_generation: 0,
        })
    };
    let moderation =
        SpaceModeration::from_records(&[guard(2, 20_000_000, false), guard(1, 10_000_000, true)]);
    assert!(moderation.join_guard_at(9_000_000).is_none());
    assert!(moderation.join_guard_at(15_000_000).unwrap().lockdown);
    assert!(!moderation.join_guard_at(20_000_000).unwrap().lockdown);
    assert!(!moderation.join_guard().unwrap().lockdown);
}

/// Final audit 2026-12-10: a lane step back counts only within the allowed skew, and an honest
/// device's stamp drops a predecessor further ahead, so the two rules always agree.
#[test]
fn a_lane_step_back_from_a_predecessor_past_the_skew_is_the_clock_corrected() {
    const NOW: u64 = 1_760_000_000_000;
    // A small step back is the backdating the rule exists to stop.
    assert!(lane_time_backwards(NOW - 1_000, NOW));
    assert!(lane_time_backwards(NOW, NOW + ALLOWED_CLOCK_SKEW_MS));
    assert!(!lane_time_backwards(NOW, NOW));
    assert!(!lane_time_backwards(NOW + 1, NOW));
    // A predecessor more than the skew ahead was dated by a wrong clock.
    assert!(!lane_time_backwards(NOW, NOW + ALLOWED_CLOCK_SKEW_MS + 1));
    assert!(!lane_time_backwards(NOW, NOW + 365 * 24 * 3_600_000));

    assert_eq!(lane_stamp(NOW, None), NOW);
    assert_eq!(lane_stamp(NOW, Some(NOW - 5_000)), NOW);
    // A clock that stepped back a little still signs after its predecessor.
    assert_eq!(lane_stamp(NOW, Some(NOW + 3_400)), NOW + 3_400);
    assert_eq!(
        lane_stamp(NOW, Some(NOW + ALLOWED_CLOCK_SKEW_MS)),
        NOW + ALLOWED_CLOCK_SKEW_MS
    );
    // A predecessor dated a year ahead no longer drags the stamp with it.
    assert_eq!(lane_stamp(NOW, Some(NOW + 365 * 24 * 3_600_000)), NOW);
    assert_eq!(lane_stamp(u64::MAX, Some(u64::MAX)), u64::MAX);
    // Whatever the predecessor, the stamp is never a step back.
    for previous in [
        0,
        NOW - 1,
        NOW,
        NOW + 1,
        NOW + ALLOWED_CLOCK_SKEW_MS / 2,
        NOW + ALLOWED_CLOCK_SKEW_MS,
        NOW + ALLOWED_CLOCK_SKEW_MS + 1,
        u64::MAX,
    ] {
        assert!(!lane_time_backwards(
            lane_stamp(NOW, Some(previous)),
            previous
        ));
    }
}
