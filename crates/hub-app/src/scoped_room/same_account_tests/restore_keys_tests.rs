//! Audit 2026-12-10 HIGH-1 and HIGH-2: a device restored from the recovery words regains the
//! keys of a Space's history from the members still there, whoever they are.
//!
//! The restored device is a new device of the account; the old one is lost (kept active, as a
//! restore leaves it) or revoked. Every test runs the sweep of the account's devices by hand
//! ([`super::own_devices`], the deferred pass a member's watcher runs once it learns the
//! account's new authority), moves the sealer's lane to the restored device, and reads.

use super::*;

/// What one restore leaves: the Space's founder, a plain member who reads everything, the
/// restored account's lost and new devices, the Space and its channel.
struct Restored {
    founder: Device,
    reader: Device,
    old: Device,
    new: Device,
    room_id: RoomId,
    channel_id: RoomChannelId,
}

/// A Space -- or, for `group`, a group -- `founder` creates with `members`, every one a plain
/// member: no Admin, no role. Returns the room and its text channel. Consumes
/// `base_ms ..= base_ms + 20 + 40 * members.len()`.
fn admin_less_room(
    founder: &Device,
    members: &[&Device],
    group: bool,
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
    if !group {
        let (room_id, channel_id, _) = room_with_members(founder, members, base_ms);
        return (room_id, channel_id);
    }
    let created = founder
        .app
        .scoped_rooms()
        .create_group(&founder.device, "Group", base_ms)
        .expect("create the group");
    let (room_id, channel_id) = (created.room_id, created.text_channel_id);
    for member in members {
        register(founder, member, room_id);
        register(member, founder, room_id);
        for other in members {
            if other.account_id() != member.account_id() {
                register(member, other, room_id);
            }
        }
    }
    let mut step_ms = base_ms + 20;
    for member in members {
        admit(founder, member, room_id, step_ms);
        step_ms += 40;
    }
    for member in members {
        import_room(founder, member, room_id, channel_id);
    }
    (room_id, channel_id)
}

/// `founder` writes in two epochs of the channel, and `reader` and `old` hold both.
fn two_epochs(founder: &Device, holders: &[&Device], room_id: RoomId, channel_id: RoomChannelId) {
    let at = test_now_ms();
    send(founder, room_id, channel_id, "in the first epoch", at);
    rotate(founder, room_id, channel_id, at + 10);
    send(founder, room_id, channel_id, "in the second epoch", at + 20);
    for holder in holders {
        import_room(founder, holder, room_id, channel_id);
        assert_eq!(
            texts(holder, room_id, channel_id),
            vec!["in the first epoch", "in the second epoch"],
            "a member reads both epochs before the restore"
        );
    }
}

/// A new device of `old`'s account, restored from `seed`: it learns the account's governance,
/// `old` still active in it, and nothing of the Space.
async fn restore(tag: &str, seed: &str, old: &Device) -> Device {
    let new = Device::import(&format!("{tag}-new"), seed).await;
    merge_governance(&new, old);
    new
}

/// `new` learns the account authorities of `from` and `others`, takes the Space from `from`,
/// and `from` learns `new`'s account authority, as the restored device's sessions give.
fn meet(
    from: &Device,
    new: &Device,
    others: &[&Device],
    room_id: RoomId,
    channel_id: RoomChannelId,
) {
    for peer in others.iter().copied().chain([from]) {
        register(new, peer, room_id);
    }
    import_room(from, new, room_id, channel_id);
    register(from, new, room_id);
}

/// Every readable message text `device` shows in `channel_id`, oldest first, its index caught
/// up first.
fn texts(device: &Device, room_id: RoomId, channel_id: RoomChannelId) -> Vec<String> {
    super::super::test_support::finish_deferred_index(&device.app, room_id);
    readable_texts(device, room_id, channel_id)
}

/// `sealer`'s sweep of `account`'s devices, run in full, whatever its rank.
fn sweep_devices(sealer: &Device, room_id: RoomId, account: AccountId) {
    sealer
        .app
        .scoped_rooms()
        .sweep_channels(
            &sealer.device,
            room_id,
            &own_devices(account),
            test_now_ms(),
        )
        .expect("sweep the account's devices");
}

/// Every operation `holder` holds in `author`'s writer lane of `channel_id`.
fn lane_length(
    holder: &Device,
    author: &Device,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> usize {
    let incarnation = space_state(holder, room_id)
        .channel_lane_basis(channel_id, author.account_id())
        .expect("the author reads the channel");
    lane_operations(
        holder,
        room_id,
        channel_id,
        author.account_id(),
        incarnation,
    )
    .len()
}

/// Whether a key of `epoch_id` that counts reaches `device` of `account`, as `holder` sees it.
fn holds_epoch(
    holder: &Device,
    room_id: RoomId,
    epoch_id: hub_core::ids::ChannelKeyEpochId,
    account: AccountId,
    device: DeviceId,
) -> bool {
    let state = space_state(holder, room_id);
    index::counted_key_holders(holder.app.store(), &state, epoch_id)
        .expect("read the holders")
        .into_iter()
        .any(|(held_account, held_device, _)| held_account == account && held_device == device)
}

/// Scenario A: the founder of a room without Admins restores; no other account may rotate.
/// A plain member seals it every epoch it lacks, sealed records needing read access alone,
/// and the restored device reads the whole history.
async fn the_founder_of_an_admin_less_room_regains_its_history_from_a_member(group: bool) {
    let tag = if group { "rk-a-group" } else { "rk-a-space" };
    let seed = fresh_seed();
    let old = Device::import(&format!("{tag}-old"), &seed).await;
    let reader = Device::create(&format!("{tag}-reader")).await;
    let (room_id, channel_id) = admin_less_room(&old, &[&reader], group, test_now_ms());
    two_epochs(&old, &[&reader], room_id, channel_id);

    let new = restore(tag, &seed, &old).await;
    meet(&reader, &new, &[], room_id, channel_id);
    assert!(
        texts(&new, room_id, channel_id).is_empty(),
        "nothing opens yet"
    );
    sweep_devices(&reader, room_id, old.account_id());
    import_room(&reader, &new, room_id, channel_id);
    assert_eq!(
        texts(&new, room_id, channel_id),
        vec!["in the first epoch", "in the second epoch"]
    );
}

#[tokio::test(start_paused = true)]
async fn the_owner_of_an_admin_less_space_regains_its_history_from_a_member() {
    the_founder_of_an_admin_less_room_regains_its_history_from_a_member(false).await;
}

#[tokio::test(start_paused = true)]
async fn the_creator_of_a_group_regains_its_history_from_a_member() {
    the_founder_of_an_admin_less_room_regains_its_history_from_a_member(true).await;
}

/// A Space `founder` created and wrote two epochs in, with `reader` and the account of
/// `old`, a plain member, and the account's restored device, which met `reader`.
async fn restored_member(tag: &str) -> Restored {
    let seed = fresh_seed();
    let founder = Device::create(&format!("{tag}-founder")).await;
    let reader = Device::create(&format!("{tag}-reader")).await;
    let old = Device::import(&format!("{tag}-old"), &seed).await;
    let (room_id, channel_id) = admin_less_room(&founder, &[&reader, &old], false, test_now_ms());
    two_epochs(&founder, &[&reader, &old], room_id, channel_id);
    let new = restore(tag, &seed, &old).await;
    meet(&reader, &new, &[&founder], room_id, channel_id);
    Restored {
        founder,
        reader,
        old,
        new,
        room_id,
        channel_id,
    }
}

/// Scenario B: the owner is gone for good and a member restores. The member it meets answers
/// it as a member and holds no `manage_channels`; it still seals the restored device the
/// current epoch and the history, and the owner authors nothing.
#[tokio::test(start_paused = true)]
async fn a_member_restored_while_the_owner_is_gone_regains_every_key_from_a_member() {
    let Restored {
        reader,
        old,
        new,
        room_id,
        channel_id,
        ..
    } = restored_member("rk-b").await;
    sweep_devices(&reader, room_id, old.account_id());
    import_room(&reader, &new, room_id, channel_id);
    // The second epoch is the current one.
    assert_eq!(
        texts(&new, room_id, channel_id),
        vec!["in the first epoch", "in the second epoch"]
    );
}

/// Scenario C: the lost device stays active, holding every epoch, as a restore leaves it. A
/// `manage_channels` holder counted the account as holding the history and sealed the restored
/// device the current epoch alone; it now seals each active device every epoch of its history
/// it lacks.
#[tokio::test(start_paused = true)]
async fn a_restored_device_beside_its_lost_active_sibling_regains_the_history_from_the_owner() {
    let Restored {
        founder,
        reader,
        old,
        new,
        room_id,
        channel_id,
    } = restored_member("rk-c").await;
    meet(&founder, &new, &[&reader], room_id, channel_id);
    sweep_devices(&founder, room_id, old.account_id());
    import_room(&founder, &new, room_id, channel_id);
    assert_eq!(
        texts(&new, room_id, channel_id),
        vec!["in the first epoch", "in the second epoch"]
    );
    let _ = reader;
}

/// The sweep stays bounded: once one member sealed the restored device, another member's sweep
/// of the same account, holding that seal, authors nothing.
#[tokio::test(start_paused = true)]
async fn a_second_member_seals_nothing_a_first_member_already_sealed() {
    let seed = fresh_seed();
    let founder = Device::create("rk-dedupe-founder").await;
    let first = Device::create("rk-dedupe-first").await;
    let second = Device::create("rk-dedupe-second").await;
    let old = Device::import("rk-dedupe-old", &seed).await;
    let (room_id, channel_id) =
        admin_less_room(&founder, &[&first, &second, &old], false, test_now_ms());
    two_epochs(&founder, &[&first, &second, &old], room_id, channel_id);
    let new = restore("rk-dedupe", &seed, &old).await;
    meet(&first, &new, &[&founder, &second], room_id, channel_id);
    register(&second, &new, room_id);

    sweep_devices(&first, room_id, old.account_id());
    import_room(&first, &second, room_id, channel_id);
    let before = lane_length(&second, &second, room_id, channel_id);
    sweep_devices(&second, room_id, old.account_id());
    assert_eq!(
        lane_length(&second, &second, room_id, channel_id),
        before,
        "the second member seals nothing more"
    );
    import_room(&first, &new, room_id, channel_id);
    assert_eq!(
        texts(&new, room_id, channel_id),
        vec!["in the first epoch", "in the second epoch"]
    );
}

/// The sweep stays ranked: a trigger's first pass never has a plain member seal another
/// account at once -- a `manage_channels` holder's rank 0 goes first -- but defers it.
#[tokio::test(start_paused = true)]
async fn a_member_defers_another_accounts_seals_behind_the_managers() {
    let Restored {
        reader,
        old,
        new,
        room_id,
        channel_id,
        ..
    } = restored_member("rk-rank").await;
    let before = lane_length(&reader, &reader, room_id, channel_id);
    let deferred = reader
        .app
        .scoped_rooms()
        .sweep_channels_in(
            &reader.device,
            room_id,
            &own_devices(old.account_id()),
            super::super::sweep::SweepPass::First { trigger: [0; 32] },
            test_now_ms(),
        )
        .expect("sweep the account's devices");
    assert_eq!(
        lane_length(&reader, &reader, room_id, channel_id),
        before,
        "nothing sealed in the first pass"
    );
    assert!(
        deferred.iter().any(|steps| steps.channel_id == channel_id
            && steps.rank >= 1
            && steps
                .steps
                .contains(super::super::sweep::RankedSteps::DEVICES)),
        "the seals wait for a rank: {deferred:?}"
    );
    let _ = new;
}

/// HIGH-2: a member whose history starts at its join (`FROM_GRANT`) restores. It is sealed the
/// epoch its join reached and every later one, not the current one alone, and never an epoch
/// before its join.
#[tokio::test(start_paused = true)]
async fn a_restored_from_join_member_regains_the_epochs_since_its_join() {
    let seed = fresh_seed();
    let founder = Device::create("rk-h2-founder").await;
    let old = Device::import("rk-h2-old", &seed).await;
    let base = test_now_ms();
    let rooms = founder.app.scoped_rooms();
    let room_id = rooms
        .create_space(&founder.device, "Space", base)
        .expect("create the Space")
        .room_id;
    register(&founder, &old, room_id);
    register(&old, &founder, room_id);
    rooms
        .set_history_policy(
            &founder.device,
            room_id,
            hub_core::room_permissions::RoomHistoryEntitlement::FROM_GRANT,
            base + 1,
        )
        .expect("new members read from their join");
    let channel_id = rooms
        .create_channel(&founder.device, room_id, "general", base + 2)
        .expect("create the channel");
    send(&founder, room_id, channel_id, "before the join", base + 10);
    rotate(&founder, room_id, channel_id, base + 20);
    let joined = current_epoch(&founder, room_id, channel_id);
    admit(&founder, &old, room_id, base + 30);
    // The issuer's seal of the epoch the join reached, as a session's join seals it.
    sweep_devices(&founder, room_id, old.account_id());
    import_room(&founder, &old, room_id, channel_id);
    rotate(&founder, room_id, channel_id, base + 100);
    let later = current_epoch(&founder, room_id, channel_id);
    rotate(&founder, room_id, channel_id, base + 110);
    let current = current_epoch(&founder, room_id, channel_id);
    import_room(&founder, &old, room_id, channel_id);
    let first = space_state(&founder, room_id)
        .channel_key_epochs(channel_id)
        .map(|epoch| epoch.epoch_id)
        .find(|epoch_id| ![joined, later, current].contains(epoch_id))
        .expect("the epoch before the join");
    for epoch_id in [joined, later, current] {
        assert!(holds_epoch(
            &founder,
            room_id,
            epoch_id,
            old.account_id(),
            old.device_id()
        ));
    }
    assert!(!holds_epoch(
        &founder,
        room_id,
        first,
        old.account_id(),
        old.device_id()
    ));

    let new = restore("rk-h2", &seed, &old).await;
    revoke(&new, &old);
    meet(&founder, &new, &[], room_id, channel_id);
    sweep_devices(&founder, room_id, old.account_id());
    for epoch_id in [joined, later] {
        assert!(
            holds_epoch(
                &founder,
                room_id,
                epoch_id,
                old.account_id(),
                new.device_id()
            ),
            "an epoch since the join reaches the restored device"
        );
    }
    assert!(
        !holds_epoch(&founder, room_id, first, old.account_id(), new.device_id()),
        "an epoch before the join never does"
    );
}

/// The channel's current key epoch, as `device` sees it.
fn current_epoch(
    device: &Device,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> hub_core::ids::ChannelKeyEpochId {
    space_state(device, room_id)
        .channel_key_epoch(channel_id)
        .expect("the channel has an epoch")
        .epoch_id
}
