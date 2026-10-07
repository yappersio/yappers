//! The step 1 scenarios on today's code (`P-SCALE-LAB.md`, "Scenarios").
//! Each builds its own fixture and returns what one event cost the device
//! it measures; the tests compare two sizes under the budget rule and the
//! reports keep every number.
//!
//! Not here, for want of a public API (the proposal lists exactly which):
//! one presence state received (A-8) and member cards (A-13), whose
//! admission happens only inside the session runtime, and the Space
//! mailbox fan-out batch (A-2), which only the fan-out runtime builds.

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use hub_app::{HubApp, ScopedRoleLook};
use hub_core::{
    ids::{RoomChannelId, RoomId, RoomOperationId},
    room_permissions::RoomPermissions,
};

use crate::{
    LabClock, LabContext, LabError, LabResult,
    device::LabDevice,
    dm::DmFixture,
    measure::{EVENTS, EventCost, Timed, measure_events, measure_starts, timed},
    member::{self, PoolMember},
    report::Report,
    space::{self, Carried, SpaceFixture, SpaceSpec},
};

/// Channels of the member-scaling Spaces.
pub const CHANNELS: usize = 3;

/// Messages per channel in the member-scaling Spaces.
pub const HISTORY: usize = 10;

/// Messages per channel at 1x history; 10x is ten times as many.
pub const HISTORY_UNIT: usize = 50;

/// DMs at 1x account history, half sent and half received.
pub const DM_HISTORY_UNIT: usize = 40;

/// Members of the small Spaces a device in many Spaces joins.
pub const SMALL_SPACE_MEMBERS: usize = 5;

/// The member count the history scenarios use.
pub const HISTORY_MEMBERS: usize = crate::NORMAL_SIZES[0];

/// Starts a start scenario measures.
pub const STARTS: usize = 4;

/// A scenario's name, which names its report file, and what it measures.
#[derive(Clone, Copy, Debug)]
pub struct Scenario {
    pub name: &'static str,
    pub summary: &'static str,
}

impl Scenario {
    #[must_use]
    pub fn report(self, suffix: &str) -> Report {
        Report::new(format!("{}{suffix}", self.name), self.summary)
    }
}

pub const MESSAGE_APPLIED: Scenario = Scenario {
    name: "message-applied",
    summary: "One Space message applied on a member device: the reader admits the owner's \
              message and its channel object. Part `author`: the owner's send. Must be O(1) \
              in members.",
};

pub const JOIN: Scenario = Scenario {
    name: "join",
    summary: "A join applied on a member device: the reader admits a new member's invite and \
              acceptance. Part `owner admits`: the owner's invite and admission of the \
              acceptance. Must be O(1) in members.",
};

pub const KICK: Scenario = Scenario {
    name: "kick-with-rotation",
    summary: "A kick including key rotation: the owner kicks a member, then sends one message \
              in every channel, which rotates the channel's epoch key to every remaining \
              device (A-15), after a denial that reads the whole Space scope (A-11). Rows \
              `owner`: what the owner writes; rows `reader`: what a member device admits.",
};

pub const ROLE_CHANGE: Scenario = Scenario {
    name: "role-change",
    summary: "A role change applied on a member device: the owner assigns an existing role to \
              one member and the reader admits it. Part `author`: the owner's assignment. \
              Must be O(1) in members (one record by reference).",
};

pub const MESSAGE_SENT: Scenario = Scenario {
    name: "message-sent",
    summary: "One Space message sent, on the author's device: the send and its mailbox \
              fan-out queue row. The fan-out batch itself, one entry and one sealed key slot \
              per member device (A-2), is built by the fan-out runtime, which no public API \
              runs; this measures only what the store level allows.",
};

pub const CHANNEL_LIST: Scenario = Scenario {
    name: "channel-list-per-message",
    summary: "One incoming message and the channel list the client refetches for it (A-7): \
              the reader admits the message (part `import`) and reads `channels()` (part \
              `channel list`), at 1x and 10x channel history. Must not grow with history.",
};

pub const SPACE_START: Scenario = Scenario {
    name: "space-start",
    summary: "A start of a member device at 1x and 10x Space history: the store's open plus \
              the Space list, the first read a start shows. Part `unlock`: the vault's \
              Argon2id, a fixed cost. Must not grow with history.",
};

pub const MANY_SPACES: Scenario = Scenario {
    name: "many-spaces",
    summary: "A device in 10 and in 50 small Spaces: one message applied in one of them, and \
              a start (open plus the Space list, which lists every Space by design and is \
              reported, not judged). Sessions, gossip and presence across the Spaces are \
              step 2.",
};

pub const DM: Scenario = Scenario {
    name: "dm",
    summary: "One DM sent and one received, and a start (open plus the conversation's newest \
              page), at 1x and 10x account history (A-5: every DM appends to the account log \
              and rebuilds the whole account view). Must not grow with history.",
};

fn members_label(members: usize) -> String {
    format!("members={members}")
}

fn history_label(factor: usize) -> String {
    format!("history={factor}x")
}

fn member_spec(members: usize) -> SpaceSpec {
    SpaceSpec {
        members,
        channels: CHANNELS,
        messages_per_channel: HISTORY,
    }
}

fn first_channel(fixture: &SpaceFixture) -> LabResult<(RoomId, RoomChannelId)> {
    let space = fixture.space()?;
    let channel_id = *space
        .channels
        .first()
        .ok_or_else(|| LabError::new("the Space has no channel"))?;
    Ok((space.room_id, channel_id))
}

/// The generated members `offset..offset + EVENTS` of the first Space, the
/// subjects of one run: runs on one fixture take disjoint subjects.
fn subjects(fixture: &SpaceFixture, offset: usize) -> LabResult<Vec<Arc<PoolMember>>> {
    fixture
        .space()?
        .members
        .get(offset..offset + EVENTS)
        .map(<[Arc<PoolMember>]>::to_vec)
        .ok_or_else(|| LabError::new("the Space has too few members for this run"))
}

/// The owner sends one message; returns the send's time.
fn send(
    owner: &LabDevice,
    clock: &LabClock,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
) -> LabResult<Duration> {
    let rooms = owner.app()?.scoped_rooms();
    let (_, elapsed) = timed(|| {
        rooms
            .send_text(owner.signing(), room_id, channel_id, text, clock.now())
            .lab("send a message")
    })?;
    Ok(elapsed)
}

/// Imports `delta` into `app`; returns the import's time.
fn time_import(app: &Arc<HubApp>, room_id: RoomId, delta: Vec<Carried>) -> LabResult<Duration> {
    timed(|| space::import(app, room_id, delta)).map(|((), elapsed)| elapsed)
}

/// Scenario 1 on `fixture`: one message sent in the first channel of the
/// first Space and applied on the reader, per event.
pub fn message_applied_on(fixture: &mut SpaceFixture, label: String) -> LabResult<EventCost> {
    let authorities = fixture.authorities();
    let (room_id, channel_id) = first_channel(fixture)?;
    let SpaceFixture {
        clock,
        owner,
        reader,
        ..
    } = fixture;
    measure_events(reader, &authorities, label, EVENTS, |reader_app, index| {
        let author = send(
            owner,
            clock,
            room_id,
            channel_id,
            &format!("measured {index}"),
        )?;
        let delta = space::missing(owner.app()?, reader_app, room_id)?;
        let import = time_import(reader_app, room_id, delta)?;
        Ok(Timed::from(import).with("author", author))
    })
}

/// Scenario 1: one Space message applied on a member device.
pub fn message_applied(members: usize) -> LabResult<EventCost> {
    let mut fixture = SpaceFixture::build(&format!("message-{members}"), member_spec(members))?;
    message_applied_on(&mut fixture, members_label(members))
}

/// Scenario 2 on `fixture`: a join applied on the reader, per event; the
/// newcomers are the pool members after the Space's own.
pub fn join_on(fixture: &mut SpaceFixture, label: String) -> LabResult<EventCost> {
    let room = fixture.space()?.room_id;
    let live = fixture
        .owner
        .app()?
        .scoped_rooms()
        .space_members_page(room, None, 0)
        .lab("read live count for join measurement")?
        .total;
    if live >= hub_core::limits::MAX_SPACE_MEMBERS {
        return join_refused_on(fixture, label);
    }
    let authorities = fixture.authorities();
    let room_id = fixture.space()?.room_id;
    let joined = fixture.space()?.members.len();
    let newcomers = member::pool(joined + EVENTS)?.split_off(joined);
    let SpaceFixture {
        clock,
        owner,
        reader,
        spaces,
        ..
    } = fixture;
    let lab_space = spaces
        .first_mut()
        .ok_or_else(|| LabError::new("the fixture holds no Space"))?;
    measure_events(reader, &authorities, label, EVENTS, |reader_app, index| {
        let newcomer = &newcomers[index];
        let owner_part = space::join_member(clock, owner, &mut *lab_space, newcomer)?;
        reader_app
            .scoped_rooms()
            .register_account_authority(newcomer.authority(room_id)?);
        let delta = space::missing(owner.app()?, reader_app, room_id)?;
        let import = time_import(reader_app, room_id, delta)?;
        Ok(Timed::from(import).with("owner admits", owner_part))
    })
}

/// Full-space action cost, not an applied join. All full-history evidence reads
/// are outside the measured probe batch; the event times only public invite.
pub fn join_refused_on(fixture: &mut SpaceFixture, label: String) -> LabResult<EventCost> {
    let room = fixture.space()?.room_id;
    let authorities = fixture.authorities();
    let joined = fixture.space()?.members.len();
    let newcomers = member::pool(joined + EVENTS)?.split_off(joined);
    let before = space::room_storage_snapshot(fixture.owner.app()?, room)?;
    let revision = fixture
        .owner
        .app()?
        .store()
        .room_scoped_revision(room)
        .lab("full join revision before")?;
    let SpaceFixture { clock, owner, .. } = fixture;
    let signing = Arc::clone(owner.signing());
    let cost = measure_events(
        owner,
        &authorities,
        format!("join refused (full), {label}"),
        EVENTS,
        |app, index| {
            let began = std::time::Instant::now();
            let result = app.scoped_rooms().invite(
                &signing,
                room,
                newcomers[index].account_id(),
                clock.now(),
            );
            let elapsed = began.elapsed();
            match result {
                Err(hub_app::ScopedRoomError::Rejected(
                    hub_room::ScopedRejectReason::SpaceFull,
                )) => {}
                Err(error) => {
                    return Err(LabError::new(format!(
                        "full join returned unexpected typed error: {error}"
                    )));
                }
                Ok(_) => return Err(LabError::new("full join unexpectedly signed an invite")),
            }
            Ok(Timed::from(elapsed))
        },
    )?;
    assert!(cost.events > 0);
    if owner
        .app()?
        .store()
        .room_scoped_revision(room)
        .lab("full join revision after")?
        != revision
        || space::room_storage_snapshot(owner.app()?, room)? != before
    {
        return Err(LabError::new(
            "full refusal changed signed room history or heads",
        ));
    }
    if cost.rows_per_event != 0.0 || cost.stored_bytes_per_event != 0.0 || !cost.tables.is_empty() {
        return Err(LabError::new("full refusal changed stored rows or bytes"));
    }
    Ok(cost)
}

/// Scenario 2: a join applied on a member device.
pub fn join(members: usize) -> LabResult<EventCost> {
    let mut fixture = SpaceFixture::build(&format!("join-{members}"), member_spec(members))?;
    join_on(&mut fixture, members_label(members))
}

/// Scenario 3 on `fixture`: a kick including key rotation, measured on the
/// owner and then on the reader; returns both. Kicks the generated members
/// `EVENTS..2 * EVENTS`.
pub fn kick_on(fixture: &mut SpaceFixture, label: &str) -> LabResult<(EventCost, EventCost)> {
    let authorities = fixture.authorities();
    let room_id = fixture.space()?.room_id;
    let channels = fixture.space()?.channels.clone();
    let kicked = subjects(fixture, EVENTS)?;
    let SpaceFixture {
        clock,
        owner,
        reader,
        ..
    } = fixture;
    let signing = Arc::clone(owner.signing());
    let mut seen: BTreeSet<RoomOperationId> = BTreeSet::new();
    let mut deltas: Vec<Vec<Carried>> = Vec::with_capacity(EVENTS);
    let owner_cost = measure_events(
        owner,
        &authorities,
        format!("{label} owner"),
        EVENTS,
        |owner_app, index| {
            let rooms = owner_app.scoped_rooms();
            let subject = kicked[index].account_id();
            let (_, kick) = timed(|| {
                rooms
                    .kick_member(&signing, room_id, subject, clock.now())
                    .lab("kick a member")
            })?;
            let (_, rotation) = timed(|| {
                for channel_id in &channels {
                    rooms
                        .send_text(&signing, room_id, *channel_id, "after a kick", clock.now())
                        .lab("send after a kick")?;
                }
                Ok(())
            })?;
            let delta: Vec<Carried> = space::missing(owner_app, reader.app()?, room_id)?
                .into_iter()
                .filter(|(operation, _)| seen.insert(operation.unsigned.operation_id))
                .collect();
            deltas.push(delta);
            Ok(Timed::from(kick + rotation)
                .with("kick", kick)
                .with("rotation sends", rotation))
        },
    )?;
    let mut deltas = deltas.into_iter();
    let reader_cost = measure_events(
        reader,
        &authorities,
        format!("{label} reader"),
        EVENTS,
        |reader_app, _| {
            let delta = deltas
                .next()
                .ok_or_else(|| LabError::new("a kick without its operations"))?;
            Ok(Timed::from(time_import(reader_app, room_id, delta)?))
        },
    )?;
    Ok((owner_cost, reader_cost))
}

/// Scenario 3: a kick including key rotation; the owner's cost and a member
/// device's.
pub fn kick_with_rotation(members: usize) -> LabResult<(EventCost, EventCost)> {
    let mut fixture = SpaceFixture::build(&format!("kick-{members}"), member_spec(members))?;
    kick_on(&mut fixture, &members_label(members))
}

/// Scenario 4 on `fixture`: the owner defines a role, then assigns it to
/// one member per event, which the reader applies. Assigns to the
/// generated members `0..EVENTS`.
pub fn role_change_on(fixture: &mut SpaceFixture, label: String) -> LabResult<EventCost> {
    let authorities = fixture.authorities();
    let room_id = fixture.space()?.room_id;
    let holders = subjects(fixture, 0)?;
    let role_id = fixture
        .owner
        .app()?
        .scoped_rooms()
        .define_role(
            fixture.owner.signing(),
            room_id,
            "lab-role",
            RoomPermissions::INVITE,
            ScopedRoleLook::default(),
            fixture.clock.now(),
        )
        .lab("define a role")?;
    fixture.sync_reader(room_id)?;
    let SpaceFixture {
        clock,
        owner,
        reader,
        ..
    } = fixture;
    measure_events(reader, &authorities, label, EVENTS, |reader_app, index| {
        let rooms = owner.app()?.scoped_rooms();
        let subject = holders[index].account_id();
        let (_, author) = timed(|| {
            rooms
                .assign_role(owner.signing(), room_id, role_id, subject, clock.now())
                .lab("assign a role")
        })?;
        let delta = space::missing(owner.app()?, reader_app, room_id)?;
        let import = time_import(reader_app, room_id, delta)?;
        Ok(Timed::from(import).with("author", author))
    })
}

/// Scenario 4: a role change applied on a member device.
pub fn role_change(members: usize) -> LabResult<EventCost> {
    let mut fixture = SpaceFixture::build(&format!("role-{members}"), member_spec(members))?;
    role_change_on(&mut fixture, members_label(members))
}

/// The A-2 budget's reachable part on `fixture`: one message sent, on the
/// author.
pub fn message_sent_on(fixture: &mut SpaceFixture, label: String) -> LabResult<EventCost> {
    let authorities = fixture.authorities();
    let (room_id, channel_id) = first_channel(fixture)?;
    let SpaceFixture { clock, owner, .. } = fixture;
    let signing = Arc::clone(owner.signing());
    measure_events(owner, &authorities, label, EVENTS, |owner_app, index| {
        let text = format!("measured {index}");
        let (_, elapsed) = timed(|| {
            owner_app
                .scoped_rooms()
                .send_text(&signing, room_id, channel_id, &text, clock.now())
                .lab("send a message")
        })?;
        Ok(Timed::from(elapsed))
    })
}

/// The A-2 budget's reachable part: one message sent, on the author.
pub fn message_sent(members: usize) -> LabResult<EventCost> {
    let mut fixture = SpaceFixture::build(&format!("sent-{members}"), member_spec(members))?;
    message_sent_on(&mut fixture, members_label(members))
}

/// A big run at `members`: one Space, and every member-scaling scenario on
/// it in turn (each run's events stay in the Space the next run measures),
/// each with its result or the error that stopped it.
pub fn big_run(members: usize) -> Vec<(Scenario, LabResult<EventCost>)> {
    let label = members_label(members);
    let mut fixture = match SpaceFixture::build(&format!("big-{members}"), member_spec(members)) {
        Ok(fixture) => fixture,
        Err(error) => {
            return [MESSAGE_APPLIED, ROLE_CHANGE, JOIN, MESSAGE_SENT, KICK]
                .into_iter()
                .map(|scenario| {
                    let blocked = LabError::new(format!("{label}: building the Space: {error}"));
                    (scenario, Err(blocked))
                })
                .collect();
        }
    };
    let label = format!(
        "{label} (built in {:.0} s)",
        fixture.build_time.as_secs_f64()
    );
    let mut results = Vec::new();
    let runs: [(Scenario, BigRunStep); 4] = [
        (MESSAGE_APPLIED, message_applied_on),
        (ROLE_CHANGE, role_change_on),
        (JOIN, join_on),
        (MESSAGE_SENT, message_sent_on),
    ];
    for (scenario, run) in runs {
        let result = reopened(&mut fixture).and_then(|()| run(&mut fixture, label.clone()));
        results.push((scenario, blocked_label(result, &label)));
    }
    match reopened(&mut fixture).and_then(|()| kick_on(&mut fixture, &label)) {
        Ok((owner, reader)) => {
            results.push((KICK, Ok(owner)));
            results.push((KICK, Ok(reader)));
        }
        Err(error) => results.push((KICK, blocked_label(Err(error), &label))),
    }
    results
}

type BigRunStep = fn(&mut SpaceFixture, String) -> LabResult<EventCost>;

/// Names the run in an error, so a report row says which size it blocked.
fn blocked_label(result: LabResult<EventCost>, label: &str) -> LabResult<EventCost> {
    result.map_err(|error| LabError::new(format!("{label}: {error}")))
}

/// Opens whichever of the fixture's devices a failed run left closed.
fn reopened(fixture: &mut SpaceFixture) -> LabResult<()> {
    let authorities = fixture.authorities();
    fixture.owner.ensure_open(&authorities)?;
    fixture.reader.ensure_open(&authorities)
}

fn history_spec(factor: usize) -> SpaceSpec {
    SpaceSpec {
        members: HISTORY_MEMBERS,
        channels: CHANNELS,
        messages_per_channel: HISTORY_UNIT * factor,
    }
}

/// The A-7 budget: one incoming message and the channel list read it
/// triggers, at `factor` times the unit history.
pub fn channel_list_per_message(factor: usize) -> LabResult<EventCost> {
    let mut fixture = SpaceFixture::build(&format!("channels-{factor}x"), history_spec(factor))?;
    let authorities = fixture.authorities();
    let (room_id, channel_id) = first_channel(&fixture)?;
    let SpaceFixture {
        clock,
        owner,
        reader,
        ..
    } = &mut fixture;
    measure_events(
        reader,
        &authorities,
        history_label(factor),
        EVENTS,
        |reader_app, index| {
            send(
                owner,
                clock,
                room_id,
                channel_id,
                &format!("measured {index}"),
            )?;
            let delta = space::missing(owner.app()?, reader_app, room_id)?;
            let import = time_import(reader_app, room_id, delta)?;
            let (_, list) = timed(|| {
                reader_app
                    .scoped_rooms()
                    .channels(room_id)
                    .lab("read the channel list")
            })?;
            Ok(Timed::from(import + list)
                .with("import", import)
                .with("channel list", list))
        },
    )
}

/// The Space list, a start's first read.
fn list_spaces(app: &Arc<HubApp>) -> LabResult<Duration> {
    timed(|| app.scoped_rooms().list_spaces().lab("list the Spaces")).map(|(_, elapsed)| elapsed)
}

/// Scenario 7, a Space member's start at `factor` times the unit history.
pub fn space_start(factor: usize) -> LabResult<EventCost> {
    let mut fixture = SpaceFixture::build(&format!("start-{factor}x"), history_spec(factor))?;
    let authorities = fixture.authorities();
    measure_starts(
        &mut fixture.reader,
        &authorities,
        history_label(factor),
        STARTS,
        list_spaces,
    )
}

/// Scenario 8: a device in `count` small Spaces; returns one message
/// applied in one of them and a start.
pub fn many_spaces(count: usize) -> LabResult<(EventCost, EventCost)> {
    let mut fixture = SpaceFixture::new(&format!("spaces-{count}"))?;
    for _ in 0..count {
        fixture.add_space(SpaceSpec {
            members: SMALL_SPACE_MEMBERS,
            channels: 1,
            messages_per_channel: HISTORY,
        })?;
    }
    let label = format!("spaces={count}");
    let message = message_applied_on(&mut fixture, label.clone())?;
    let authorities = fixture.authorities();
    let start = measure_starts(
        &mut fixture.reader,
        &authorities,
        label,
        STARTS,
        list_spaces,
    )?;
    Ok((message, start))
}

/// What a DM costs at one history: one sent, one received, one start.
pub struct DmCosts {
    pub sent: EventCost,
    pub received: EventCost,
    pub start: EventCost,
}

/// Scenario 6, and the DM half of scenario 7, at `factor` times the unit
/// account history.
pub async fn dm(factor: usize) -> LabResult<DmCosts> {
    let mut fixture = DmFixture::build(&format!("dm-{factor}x"), DM_HISTORY_UNIT * factor).await?;
    let label = format!(
        "{} ({} DMs)",
        history_label(factor),
        DM_HISTORY_UNIT * factor
    );
    let (device, mut sender) = fixture.split();
    let sent = measure_events(device, &[], label.clone(), EVENTS, |app, _| {
        sender.send(app).map(Timed::from)
    })?;
    let received = measure_events(device, &[], label.clone(), EVENTS, |app, _| {
        sender.receive(app).map(Timed::from)
    })?;
    let signing = Arc::clone(device.signing());
    let local = device.account_id();
    let peer = sender.peer_account();
    let start = measure_starts(device, &[], label, STARTS, |app| {
        timed(|| {
            app.message_history()
                .page(&signing, local, peer, None, 50)
                .lab("read the newest DM page")
        })
        .map(|(_, elapsed)| elapsed)
    })?;
    Ok(DmCosts {
        sent,
        received,
        start,
    })
}
