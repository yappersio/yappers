//! Space generators: an owner device and a member device ("the reader", the
//! device most scenarios measure) in one or more Spaces, each with N
//! members, C channels and message history, built through the public APIs
//! as fast as they allow: the generated members join in groups and are
//! admitted in one import per group, and the reader catches up in chunks.
//!
//! Every Space starts the same way: the owner creates it, the reader joins
//! first through the ordinary invite path, then the generated members join
//! ([`PoolMember::accept`]), then the owner creates the channels (each
//! sealed to every member device) and authors the history, and the reader
//! imports everything the owner holds.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

use hub_app::HubApp;
use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeKind, derive_room_scope_generation_id, derive_room_scope_id},
    room_scoped_governance::decode_governance_record,
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_writer::{decode_room_scoped_writer_anchored, decode_room_scoped_writer_opened},
};
use hub_room::AcceptedRoomAccountAuthority;
use hub_store::RoomScopedAdmissionObject;

use crate::{
    LabClock, LabContext, LabError, LabResult,
    device::LabDevice,
    disk,
    member::{self, PoolMember},
};

/// How many members join at once: every acceptance of a group stays a head
/// of the Space scope until the owner's next record names it, and a record
/// names at most 32 causal parents.
const JOIN_GROUP: usize = 30;

/// Operations one import hands admission at once, within its pending bound
/// of 256.
const IMPORT_CHUNK: usize = 200;

/// The bound the lab's own reads of the owner's history run under: the lab
/// copies whole scopes, which may exceed the app's own per-read limit.
const LAB_WORK_LIMIT: u64 = 100_000_000;

/// What one Space holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpaceSpec {
    /// Members, the owner and the reader included; at least 2.
    pub members: usize,
    pub channels: usize,
    /// Messages the owner writes in every channel.
    pub messages_per_channel: usize,
}

/// One Space of a fixture.
pub struct LabSpace {
    pub room_id: RoomId,
    pub channels: Vec<RoomChannelId>,
    /// The generated members, in join order.
    pub members: Vec<Arc<PoolMember>>,
    /// Every member's authority in this Space: the owner's, the reader's,
    /// then the generated members'.
    pub authorities: Vec<Arc<AcceptedRoomAccountAuthority>>,
}

/// An owner and a reader in one or more Spaces.
pub struct SpaceFixture {
    pub clock: LabClock,
    pub owner: LabDevice,
    pub reader: LabDevice,
    pub spaces: Vec<LabSpace>,
    /// How long building every Space took.
    pub build_time: Duration,
}

/// An operation and the channel object it publishes, if any.
pub type Carried = (SignedRoomScopedOperation, Option<RoomScopedAdmissionObject>);

impl SpaceFixture {
    /// A fresh owner and reader, in no Space yet.
    pub fn new(label: &str) -> LabResult<Self> {
        Ok(Self {
            clock: LabClock::new(1_000_000),
            owner: LabDevice::create(&format!("{label}-owner"))?,
            reader: LabDevice::create(&format!("{label}-reader"))?,
            spaces: Vec::new(),
            build_time: Duration::ZERO,
        })
    }

    /// A fresh owner and reader in one Space of `spec`.
    pub fn build(label: &str, spec: SpaceSpec) -> LabResult<Self> {
        let mut fixture = Self::new(label)?;
        fixture.add_space(spec)?;
        Ok(fixture)
    }

    /// Builds one more Space of `spec` with this owner and reader.
    pub fn add_space(&mut self, spec: SpaceSpec) -> LabResult<()> {
        if spec.members < 2 {
            return Err(LabError::new("a lab Space needs the owner and the reader"));
        }
        let start = Instant::now();
        let space = build_space(&self.clock, &self.owner, &self.reader, spec)?;
        self.build_time += start.elapsed();
        disk::sample_peak();
        self.spaces.push(space);
        Ok(())
    }

    /// The first Space.
    pub fn space(&self) -> LabResult<&LabSpace> {
        self.spaces
            .first()
            .ok_or_else(|| LabError::new("the fixture holds no Space"))
    }

    /// Every authority of every Space, for a reopened device to register.
    #[must_use]
    pub fn authorities(&self) -> Vec<Arc<AcceptedRoomAccountAuthority>> {
        self.spaces
            .iter()
            .flat_map(|space| space.authorities.iter().cloned())
            .collect()
    }

    /// Imports everything the reader lacks of `room_id`.
    pub fn sync_reader(&self, room_id: RoomId) -> LabResult<()> {
        let reader = self.reader.app()?;
        import(
            reader,
            room_id,
            missing(self.owner.app()?, reader, room_id)?,
        )
    }
}

/// Joins the generated `member` to `space` through `owner`: an invite and
/// the member's own acceptance, which the owner admits. Returns the owner's
/// part, the invite and the admission, without the member's signing.
pub fn join_member(
    clock: &LabClock,
    owner: &LabDevice,
    space: &mut LabSpace,
    member: &Arc<PoolMember>,
) -> LabResult<Duration> {
    let owner_app = owner.app()?;
    let rooms = owner_app.scoped_rooms();
    let authority = member.authority(space.room_id)?;
    rooms.register_account_authority(Arc::clone(&authority));
    let start = Instant::now();
    let ticket = rooms
        .invite(
            owner.signing(),
            space.room_id,
            member.account_id(),
            clock.now(),
        )
        .lab("invite a member")?;
    let invited = start.elapsed();
    let acceptance = member.accept(&ticket, clock.now())?;
    let start = Instant::now();
    import(owner_app, space.room_id, vec![(acceptance, None)])?;
    let admitted = start.elapsed();
    space.authorities.push(authority);
    space.members.push(Arc::clone(member));
    Ok(invited + admitted)
}

fn build_space(
    clock: &LabClock,
    owner: &LabDevice,
    reader: &LabDevice,
    spec: SpaceSpec,
) -> LabResult<LabSpace> {
    let (room_id, mut authorities) = create_space(clock, owner, "Lab Space")?;
    join_device(clock, owner, reader, room_id, &mut authorities)?;
    let members = member::pool(spec.members - 2)?;
    join_generated(clock, owner, room_id, &members, &mut authorities)?;
    let channels = author_channels(
        clock,
        owner,
        room_id,
        spec.channels,
        spec.messages_per_channel,
    )?;
    reader.register(&authorities)?;
    let reader_app = reader.app()?;
    import(
        reader_app,
        room_id,
        missing(owner.app()?, reader_app, room_id)?,
    )?;
    Ok(LabSpace {
        room_id,
        channels,
        members,
        authorities,
    })
}

/// `owner` creates a Space named `name`; returns it and the owner's
/// authority in it, the first of the Space's authorities.
pub fn create_space(
    clock: &LabClock,
    owner: &LabDevice,
    name: &str,
) -> LabResult<(RoomId, Vec<Arc<AcceptedRoomAccountAuthority>>)> {
    let rooms = owner.app()?.scoped_rooms();
    let room_id = rooms
        .create_space(owner.signing(), name, clock.now())
        .lab("create a Space")?
        .room_id;
    let authority = rooms
        .local_account_authority(room_id)
        .lab("the owner's authority")?;
    Ok((room_id, vec![authority]))
}

/// The real device `joiner` joins `room_id` through the ordinary invite
/// path: `owner` invites it, it imports the Space so far and accepts, and
/// `owner` admits the acceptance. `authorities`, every member's so far, is
/// registered with `joiner` and gains its own.
pub fn join_device(
    clock: &LabClock,
    owner: &LabDevice,
    joiner: &LabDevice,
    room_id: RoomId,
    authorities: &mut Vec<Arc<AcceptedRoomAccountAuthority>>,
) -> LabResult<()> {
    let owner_app = owner.app()?;
    let joiner_app = joiner.app()?;
    let owner_rooms = owner_app.scoped_rooms();
    let joiner_rooms = joiner_app.scoped_rooms();
    let authority = joiner_rooms
        .local_account_authority(room_id)
        .lab("a joiner's authority")?;
    owner_rooms.register_account_authority(Arc::clone(&authority));
    authorities.push(authority);
    joiner.register(authorities)?;
    let ticket = owner_rooms
        .invite(owner.signing(), room_id, joiner.account_id(), clock.now())
        .lab("invite a device")?;
    import(
        joiner_app,
        room_id,
        missing(owner_app, joiner_app, room_id)?,
    )?;
    let request = joiner_rooms
        .request_join(joiner.signing(), &ticket, clock.now())
        .lab("a joiner's join request")?;
    let acceptance = joiner_rooms
        .accept_join(joiner.signing(), &ticket, request, clock.now())
        .lab("a joiner accepts")?;
    import(owner_app, room_id, vec![(acceptance, None)])
}

/// The generated `members` join `room_id` through `owner`, [`JOIN_GROUP`]
/// at a time, each group admitted in one import. `authorities` gains
/// theirs.
pub fn join_generated(
    clock: &LabClock,
    owner: &LabDevice,
    room_id: RoomId,
    members: &[Arc<PoolMember>],
    authorities: &mut Vec<Arc<AcceptedRoomAccountAuthority>>,
) -> LabResult<()> {
    let owner_app = owner.app()?;
    let rooms = owner_app.scoped_rooms();
    for group in members.chunks(JOIN_GROUP) {
        let mut acceptances = Vec::with_capacity(group.len());
        for joiner in group {
            let authority = joiner.authority(room_id)?;
            rooms.register_account_authority(Arc::clone(&authority));
            authorities.push(authority);
            let ticket = rooms
                .invite(owner.signing(), room_id, joiner.account_id(), clock.now())
                .lab("invite a member")?;
            acceptances.push((joiner.accept(&ticket, clock.now())?, None));
        }
        import(owner_app, room_id, acceptances)?;
    }
    Ok(())
}

/// `owner` creates `channels` channels in `room_id`, each sealed to every
/// member device, opens its writer lane in each and writes
/// `messages_per_channel` messages in each; returns the channels.
pub fn author_channels(
    clock: &LabClock,
    owner: &LabDevice,
    room_id: RoomId,
    channels: usize,
    messages_per_channel: usize,
) -> LabResult<Vec<RoomChannelId>> {
    let rooms = owner.app()?.scoped_rooms();
    let mut created = Vec::with_capacity(channels);
    for index in 0..channels {
        let channel_id = rooms
            .create_channel(
                owner.signing(),
                room_id,
                &format!("lab-{index}"),
                clock.now(),
            )
            .lab("create a channel")?;
        rooms
            .ensure_writer_lane(owner.signing(), room_id, channel_id, clock.now())
            .lab("open the owner's writer lane")?;
        created.push(channel_id);
    }
    // A live session discovers the membership sources after admission.
    // Do this once per fixture room, before authoring any history.
    rooms
        .lab_discover_bundle_sources(room_id)
        .lab("discover the room's key bundle sources")?;
    for channel_id in &created {
        for index in 0..messages_per_channel {
            rooms
                .send_text(
                    owner.signing(),
                    room_id,
                    *channel_id,
                    &format!("lab message {index}"),
                    clock.now(),
                )
                .lab("send a history message")?;
        }
    }
    Ok(created)
}

/// Every operation of `room_id` that `from` holds and `to` does not, with
/// the channel objects they publish, in causal order. Reads whole scopes:
/// harness work, never timed.
pub fn missing(from: &HubApp, to: &HubApp, room_id: RoomId) -> LabResult<Vec<Carried>> {
    let from_store = from.store();
    let to_store = to.store();
    let mut carried = Vec::new();
    for scope in from_store
        .room_scoped_known_scopes(room_id)
        .lab("list the room's scopes")?
    {
        let scope_id = derive_room_scope_id(&scope).lab("derive a scope id")?;
        let generation_id = derive_room_scope_generation_id(&member::genesis_generation(&scope)?)
            .lab("derive a genesis generation id")?;
        let operations = from_store
            .room_scoped_admission_operations(scope_id, generation_id, LAB_WORK_LIMIT)
            .lab("read a scope's operations")?;
        for operation in operations {
            let held = to_store
                .room_scoped_durable_operation(scope_id, operation.unsigned.operation_id)
                .lab("look an operation up")?
                .is_some();
            if held {
                continue;
            }
            let object = published_object(from, &operation)?;
            carried.push((operation, object));
        }
    }
    Ok(causal_order(carried))
}

/// The channel object `operation` publishes, when it is a message whose
/// object `app` holds.
fn published_object(
    app: &HubApp,
    operation: &SignedRoomScopedOperation,
) -> LabResult<Option<RoomScopedAdmissionObject>> {
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
        return Ok(None);
    }
    let Ok(publication) = decode_scoped_channel_publication(operation) else {
        return Ok(None);
    };
    let object_id = derive_channel_object_commitment_digest(&publication.commitment)
        .lab("derive an object id")?;
    app.store()
        .room_scoped_object(object_id)
        .lab("read a channel object")
}

/// Admits `carried` into `app` in the order given, [`IMPORT_CHUNK`] at a
/// time and never two scope tiers in one import: an operation's anchor
/// (P-SPACE-AUTHZ rule 1) names Space-scope heads the device must already
/// hold, so a Space-scope record and the channel or lane operation anchored
/// on it never share a batch. Every operation must be admitted.
pub fn import(app: &Arc<HubApp>, room_id: RoomId, carried: Vec<Carried>) -> LabResult<()> {
    let rooms = app.scoped_rooms();
    let mut carried = carried.into_iter().peekable();
    while let Some((first, _)) = carried.peek() {
        let tier = scope_tier(first);
        let mut operations = Vec::with_capacity(IMPORT_CHUNK);
        let mut objects = Vec::new();
        while operations.len() < IMPORT_CHUNK
            && let Some((operation, object)) =
                carried.next_if(|(operation, _)| scope_tier(operation) == tier)
        {
            operations.push(operation);
            objects.extend(object);
        }
        let mut report = rooms
            .import_operations(room_id, operations, objects)
            .lab("import operations")?;
        // Synchronous fixtures drive the same bounded work a live room's worker does.
        // This stays inside the measured import, including any reconciliation cost.
        for _ in 0..128 {
            if report.pending.is_empty() || !report.rejected.is_empty() {
                break;
            }
            match rooms.channels(room_id) {
                Ok(_)
                | Err(hub_app::ScopedProjectionError::Room(hub_app::ScopedRoomError::Pending {
                    ..
                })) => {}
                result => {
                    result.lab("advance pending index work")?;
                }
            }
            report = rooms
                .import_operations(room_id, Vec::new(), Vec::new())
                .lab("retry pending operations")?;
        }
        if !report.rejected.is_empty() || !report.pending.is_empty() {
            return Err(LabError::new(format!(
                "an import did not admit everything: {report:?}"
            )));
        }
    }
    Ok(())
}

/// The order scope tiers are admitted in: the Space scope, then channel
/// authority scopes, then writer lanes.
fn scope_tier(operation: &SignedRoomScopedOperation) -> u8 {
    let kind = operation.unsigned.id_body.scope.kind;
    if kind == RoomScopeKind::SPACE_GOVERNANCE {
        0
    } else if kind == RoomScopeKind::CHANNEL_AUTHORITY {
        1
    } else {
        2
    }
}

/// The heads `operation`'s anchor names (P-SPACE-AUTHZ): an `OPENED` or
/// `ANCHORED` writer-lane operation's, or a governance record's. Empty for
/// any other operation.
fn anchor_heads(operation: &SignedRoomScopedOperation) -> Vec<RoomOperationId> {
    let kind = operation.unsigned.id_body.operation_kind;
    let anchor = if kind == RoomOperationKind::WRITER_LANE_CONTROL {
        match decode_room_scoped_writer_anchored(operation) {
            Ok(action) => Some(action.anchor),
            Err(_) => decode_room_scoped_writer_opened(operation)
                .ok()
                .and_then(|action| action.ext.anchor),
        }
    } else if kind == RoomOperationKind::GOVERNANCE {
        decode_governance_record(operation)
            .ok()
            .and_then(|record| record.action.anchor().cloned())
    } else {
        None
    };
    anchor.map_or_else(Vec::new, |anchor| {
        let mut heads = anchor.space.as_slice().to_vec();
        heads.extend(anchor.channel.as_slice());
        heads
    })
}

/// `carried` ordered so each operation comes after every operation of the
/// set it names as its predecessor, a causal parent or an anchor head, and,
/// among those free to go, Space-scope operations first, then channel
/// authority scopes, then writer lanes ([`scope_tier`]).
#[must_use]
pub fn causal_order(carried: Vec<Carried>) -> Vec<Carried> {
    let ids: BTreeSet<RoomOperationId> = carried
        .iter()
        .map(|(operation, _)| operation.unsigned.operation_id)
        .collect();
    let mut waiting: BTreeMap<RoomOperationId, usize> = BTreeMap::new();
    let mut dependents: BTreeMap<RoomOperationId, Vec<RoomOperationId>> = BTreeMap::new();
    let mut by_id: BTreeMap<RoomOperationId, Carried> = BTreeMap::new();
    for item in carried {
        let id = item.0.unsigned.operation_id;
        let body = &item.0.unsigned.id_body;
        let dependencies: BTreeSet<RoomOperationId> = body
            .causal_parents
            .as_slice()
            .iter()
            .copied()
            .chain(body.previous_operation_id)
            .chain(anchor_heads(&item.0))
            .filter(|dependency| *dependency != id && ids.contains(dependency))
            .collect();
        for dependency in &dependencies {
            dependents.entry(*dependency).or_default().push(id);
        }
        waiting.insert(id, dependencies.len());
        by_id.insert(id, item);
    }
    let tier = |id: &RoomOperationId, by_id: &BTreeMap<RoomOperationId, Carried>| {
        by_id
            .get(id)
            .map_or(u8::MAX, |(operation, _)| scope_tier(operation))
    };
    let mut ready: BTreeSet<(u8, RoomOperationId)> = waiting
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|(id, _)| (tier(id, &by_id), *id))
        .collect();
    let mut ordered = Vec::with_capacity(by_id.len());
    while let Some((_, id)) = ready.pop_first() {
        for dependent in dependents.remove(&id).unwrap_or_default() {
            if let Some(count) = waiting.get_mut(&dependent) {
                *count -= 1;
                if *count == 0 {
                    ready.insert((tier(&dependent, &by_id), dependent));
                }
            }
        }
        if let Some(item) = by_id.remove(&id) {
            ordered.push(item);
        }
    }
    // Admitted operations never form a cycle; anything left is appended so
    // the import reports it rather than the lab dropping it.
    ordered.extend(by_id.into_values());
    ordered
}

/// Untimed harness evidence: every scope's exact signed records and heads.
/// Call outside measurement/probe batches, never inside a timed event.
#[expect(
    clippy::type_complexity,
    reason = "Each untimed scope snapshot contains its exact heads and signed record bytes."
)]
pub fn room_storage_snapshot(
    app: &HubApp,
    room: RoomId,
) -> LabResult<
    Vec<(
        hub_core::ids::RoomScopeId,
        Vec<RoomOperationId>,
        Vec<Vec<u8>>,
    )>,
> {
    let mut snapshot = Vec::new();
    for scope in app
        .store()
        .room_scoped_known_scopes(room)
        .lab("snapshot the room's scopes")?
    {
        let scope_id = derive_room_scope_id(&scope).lab("snapshot scope id")?;
        let generation = derive_room_scope_generation_id(&member::genesis_generation(&scope)?)
            .lab("snapshot generation id")?;
        let heads = app
            .store()
            .room_scoped_heads(scope_id, generation)
            .lab("snapshot scope heads")?;
        let mut operations = app
            .store()
            .room_scoped_admission_operations(scope_id, generation, LAB_WORK_LIMIT)
            .lab("snapshot signed records")?;
        operations.sort_unstable_by_key(|operation| operation.unsigned.operation_id);
        let encoded = operations
            .iter()
            .map(|operation| {
                hub_core::codec::encode_canonical_body(operation)
                    .lab("snapshot exact signed record")
            })
            .collect::<LabResult<Vec<_>>>()?;
        snapshot.push((scope_id, heads, encoded));
    }
    snapshot.sort_unstable_by_key(|(scope, _, _)| *scope);
    Ok(snapshot)
}
