//! Stubs of pruned governance records (P-SPACE-CHECKPOINTS section 5, slice
//! SC4b). A record covered by a final checkpoint that a device may prune
//! leaves a stub: its chain, sequence and depth, the newest losses in its
//! causal past, and the write clock it derived for each subject it wrote.
//! The evaluator takes a stub where it would have read the record's
//! structure:
//!
//! - **Settled**: a record named by a stub is never stored again
//!   ([`super::GovernanceRefusal::Settled`]), and a record naming one counts it as
//!   present once the stub's newest losses are.
//! - **Clocked**: a record naming a stub as a subject head joins the stub's
//!   kept clock for that subject, so every chain the pruned record held stays
//!   in the derived clock instead of falling back to the causal past.
//! - **Leaves**: walks of a causal past stop at a stub. Whether a record lies
//!   in a stub's past is answered by its chain (a chain is taken as linear
//!   below a final checkpoint) and by the stub's newest losses, whose
//!   frontiers hold their pasts: so "is loss L in past(h)" for a pruned
//!   anchor head h is "is L at or below one of h's newest losses".
//! - **Admitted**: a stub stands for a record whose verdict is final, so a
//!   record resting on one rests on an admitted record.
//! - **Dated**: a stub keeps its record's signed time, so a record naming
//!   it is held to ADR 0062 R4 (never dated before a parent it names) as on
//!   a device that kept the record: pruning never changes a verdict.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance_checkpoint::CheckpointStubCommitment,
    ids::{AccountId, ChainRef, DeviceId, RoomOperationId},
    room_scope::RoomScopeIdBody,
    room_scoped_governance::SubjectKey,
};
#[cfg(test)]
use hub_core::{
    room_scoped_governance::{RoomScopedChainRefIdBody, derive_room_scoped_chain_ref},
    wire::WireVersion,
};

#[cfg(test)]
use super::GovernanceInput;
use super::{
    GovernanceEvaluator,
    graph::{Graph, NodeId},
    subject::{DerivedClock, SubjectId},
};

/// The domain of a stub's write-clock digest, which its checkpoint entry
/// commits.
const WRITE_CLOCKS_CONTEXT: &str = "iroh-hub governance checkpoint stub write clocks v1";

/// The canonical digest of a stub's per-subject write clocks: subjects in
/// their canonical encoding's byte order, each behind its length, then its
/// entry count and entries (chain ref and sequence). A checkpoint commits
/// this so a joiner refuses clock data its signed stub entry did not name.
#[must_use]
pub(crate) fn write_clocks_digest(writes: &[(SubjectKey, DerivedClock)]) -> [u8; 32] {
    let mut subjects: Vec<(Vec<u8>, &DerivedClock)> = writes
        .iter()
        .map(|(subject, clock)| (encode_canonical_body(subject).unwrap_or_default(), clock))
        .collect();
    subjects.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    let mut hasher = blake3::Hasher::new_derive_key(WRITE_CLOCKS_CONTEXT);
    hasher.update(&(subjects.len() as u32).to_be_bytes());
    for (subject, clock) in subjects {
        hasher.update(&(subject.len() as u32).to_be_bytes());
        hasher.update(&subject);
        let entries: Vec<(ChainRef, u64)> = clock.entries().collect();
        hasher.update(&(entries.len() as u32).to_be_bytes());
        for (chain, seq) in entries {
            hasher.update(chain.as_bytes());
            hasher.update(&seq.to_be_bytes());
        }
    }
    *hasher.finalize().as_bytes()
}

/// A pruned record's stub as a device stores it: the record's device chain
/// (scope, account, device, generation), its sequence there, its depth among
/// the stored records, its signed time, the newest losses in its causal past,
/// and the write clock it derived for each subject it wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceStub {
    pub scope: RoomScopeIdBody,
    pub account: AccountId,
    pub device: DeviceId,
    pub generation: u32,
    pub seq: u64,
    pub depth: u32,
    /// Original canonical operation-body length, not sealed/container length.
    pub body_bytes: u32,
    /// The record's signed `created_at_ms`, which ADR 0062 R4 reads of a
    /// parent.
    pub created_at_ms: u64,
    pub newest_losses: Vec<RoomOperationId>,
    /// Each subject the pruned record wrote, with the clock it derived there:
    /// a later head naming the stub joins these instead of walking the causal
    /// past for every dot the stub covered.
    pub(crate) writes: Vec<(SubjectKey, DerivedClock)>,
}

/// Keeps each subject's write clock on the stub that is still its head among
/// `stubs`, and on any stub some kept record names for that subject: a later
/// write must derive the same clock from a stub whether its peer kept the
/// record or pruned it. A lagging record can name a stub another one
/// dominates (the dominating record arrived after it), so a clock is only
/// dropped when no kept record reads it. A later join names a head; a
/// non-head stub no kept record names costs only its fixed fields.
#[cfg(test)]
pub(crate) fn retain_head_clocks(
    stubs: &mut BTreeMap<RoomOperationId, GovernanceStub>,
    kept: &[GovernanceInput],
) {
    let chains: BTreeMap<RoomOperationId, ChainRef> = stubs
        .iter()
        .filter_map(|(id, stub)| {
            let chain = derive_room_scoped_chain_ref(&RoomScopedChainRefIdBody {
                version: WireVersion::new(),
                scope: stub.scope,
                account_id: stub.account,
                device_id: stub.device,
                device_generation: stub.generation,
            })
            .ok()?;
            Some((*id, chain))
        })
        .collect();
    let mut dominated: BTreeMap<(SubjectId, RoomOperationId), bool> = BTreeMap::new();
    for (id, stub) in stubs.iter() {
        let Some(own) = chains.get(id) else {
            continue;
        };
        for (subject, clock) in &stub.writes {
            let subject = SubjectId::of(subject);
            for (other_id, other) in stubs.iter() {
                if other_id == id {
                    continue;
                }
                let Some(other_chain) = chains.get(other_id) else {
                    continue;
                };
                let Some((_, other_clock)) = other
                    .writes
                    .iter()
                    .find(|(key, _)| SubjectId::of(key) == subject)
                else {
                    continue;
                };
                let other_holds = other_clock.get(own).is_some_and(|at| at >= stub.seq);
                let own_holds = clock.get(other_chain).is_some_and(|at| at >= other.seq);
                if other_holds && !own_holds {
                    dominated.insert((subject, *id), true);
                    break;
                }
            }
        }
    }
    // Every subject head a kept record derives a clock from: its write's
    // supersedes and its read's seen.
    let mut read: BTreeSet<(SubjectId, RoomOperationId)> = BTreeSet::new();
    for input in kept {
        for write in input.header.writes.as_slice() {
            let subject = SubjectId::of(&write.subject);
            read.extend(
                write
                    .supersedes
                    .as_slice()
                    .iter()
                    .map(|head| (subject, *head)),
            );
        }
        for read_head in input.header.reads.as_slice() {
            let subject = SubjectId::of(&read_head.subject);
            read.extend(
                read_head
                    .seen
                    .as_slice()
                    .iter()
                    .map(|head| (subject, *head)),
            );
        }
    }
    for (id, stub) in stubs.iter_mut() {
        stub.writes.retain(|(subject, _)| {
            let subject = SubjectId::of(subject);
            !dominated.contains_key(&(subject, *id)) || read.contains(&(subject, *id))
        });
    }
}

impl GovernanceStub {
    /// Test-only: the entry count of the widest write clock this stub kept.
    #[cfg(test)]
    pub(crate) fn widest_write_clock(&self) -> usize {
        self.writes
            .iter()
            .map(|(_, clock)| clock.len())
            .max()
            .unwrap_or(0)
    }

    /// The canonical digest of this stub's per-subject write clocks.
    #[must_use]
    pub fn write_clocks_digest(&self) -> [u8; 32] {
        write_clocks_digest(&self.writes)
    }

    /// Whether this stub's write clocks are the ones `commitment` signed.
    #[must_use]
    pub fn clocks_match(&self, commitment: &CheckpointStubCommitment) -> bool {
        self.write_clocks_digest() == commitment.write_clocks
    }

    /// A stub built from a checkpoint's signed commitment and the record's
    /// clock data: every identity field must agree with the commitment and
    /// the write clocks must hash to its digest, else `None`.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn from_commitment(
        scope: RoomScopeIdBody,
        account: AccountId,
        device: DeviceId,
        generation: u32,
        created_at_ms: u64,
        commitment: &CheckpointStubCommitment,
        writes: Vec<(SubjectKey, DerivedClock)>,
    ) -> Option<Self> {
        let chain = derive_room_scoped_chain_ref(&RoomScopedChainRefIdBody {
            version: WireVersion::new(),
            scope,
            account_id: account,
            device_id: device,
            device_generation: generation,
        })
        .ok()?;
        let stub = Self {
            scope,
            account,
            device,
            generation,
            seq: commitment.seq,
            depth: commitment.depth,
            body_bytes: commitment.body_bytes,
            created_at_ms,
            newest_losses: commitment.newest_losses.clone(),
            writes,
        };
        (*chain.as_bytes() == commitment.chain && stub.clocks_match(commitment)).then_some(stub)
    }

    /// The stub's stored form: the scope's canonical encoding behind its
    /// length (2 bytes, big-endian), the account and device (32 each), the
    /// generation (4), the sequence (8), the depth (4), the original body
    /// length (4), the signed time (8), then the newest losses (32 each), then
    /// each written subject's clock, then the digest of those clocks. Every
    /// count and subject length is a four-byte big-endian number; a clock
    /// follows its subject's canonical encoding, its entry count and its
    /// entries (`ChainRef` 32 then sequence 8).
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let scope = encode_canonical_body(&self.scope).unwrap_or_default();
        let length = u16::try_from(scope.len()).unwrap_or(u16::MAX);
        let mut bytes = Vec::with_capacity(2 + scope.len() + 92 + 32 * self.newest_losses.len());
        bytes.extend_from_slice(&length.to_be_bytes());
        bytes.extend_from_slice(&scope);
        bytes.extend_from_slice(self.account.as_bytes());
        bytes.extend_from_slice(self.device.as_bytes());
        bytes.extend_from_slice(&self.generation.to_be_bytes());
        bytes.extend_from_slice(&self.seq.to_be_bytes());
        bytes.extend_from_slice(&self.depth.to_be_bytes());
        bytes.extend_from_slice(&self.body_bytes.to_be_bytes());
        bytes.extend_from_slice(&self.created_at_ms.to_be_bytes());
        bytes.extend_from_slice(&(self.newest_losses.len() as u32).to_be_bytes());
        for loss in &self.newest_losses {
            bytes.extend_from_slice(loss.as_bytes());
        }
        bytes.extend_from_slice(&(self.writes.len() as u32).to_be_bytes());
        for (subject, clock) in &self.writes {
            let subject = encode_canonical_body(subject).unwrap_or_default();
            bytes.extend_from_slice(&(subject.len() as u32).to_be_bytes());
            bytes.extend_from_slice(&subject);
            let entries: Vec<(ChainRef, u64)> = clock.entries().collect();
            bytes.extend_from_slice(&(entries.len() as u32).to_be_bytes());
            for (chain, seq) in entries {
                bytes.extend_from_slice(chain.as_bytes());
                bytes.extend_from_slice(&seq.to_be_bytes());
            }
        }
        bytes.extend_from_slice(&self.write_clocks_digest());
        bytes
    }

    /// A stored stub; `None` for bytes that are not one.
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let length = usize::from(u16::from_be_bytes(bytes.get(..2)?.try_into().ok()?));
        let scope = decode_canonical_body(bytes.get(2..2 + length)?).ok()?;
        let rest = bytes.get(2 + length..)?;
        let id_at = |at: usize| -> Option<[u8; 32]> { rest.get(at..at + 32)?.try_into().ok() };
        let body_bytes = u32::from_be_bytes(rest.get(80..84)?.try_into().ok()?);
        if body_bytes == 0
            || u64::from(body_bytes) > hub_core::limits::ROOM_OPERATION_BODY_BYTES as u64
        {
            return None;
        }
        let created_at_ms = u64::from_be_bytes(rest.get(84..92)?.try_into().ok()?);
        let mut at = 92;
        let read_count = |at: &mut usize| -> Option<usize> {
            let count = u32::from_be_bytes(rest.get(*at..*at + 4)?.try_into().ok()?);
            *at += 4;
            usize::try_from(count).ok()
        };
        let loss_count = read_count(&mut at)?;
        let loss_end = at.checked_add(loss_count.checked_mul(32)?)?;
        let losses = rest.get(at..loss_end)?;
        at = loss_end;
        let loss_ids = losses
            .chunks_exact(32)
            .map(|loss| loss.try_into().ok().map(RoomOperationId::from_bytes))
            .collect::<Option<Vec<_>>>()?;
        let write_count = read_count(&mut at)?;
        if write_count > hub_core::limits::GOVERNANCE_HEADER_WRITES {
            return None;
        }
        let mut writes = Vec::with_capacity(write_count);
        for _ in 0..write_count {
            let subject_length = read_count(&mut at)?;
            let subject_end = at.checked_add(subject_length)?;
            let subject = decode_canonical_body::<SubjectKey>(rest.get(at..subject_end)?).ok()?;
            at = subject_end;
            let entry_count = read_count(&mut at)?;
            let entries_left = rest.len().saturating_sub(at) / (32 + 8);
            if entry_count > entries_left {
                return None;
            }
            let mut entries = BTreeMap::new();
            for _ in 0..entry_count {
                let chain: [u8; 32] = rest.get(at..at + 32)?.try_into().ok()?;
                at += 32;
                let seq = u64::from_be_bytes(rest.get(at..at + 8)?.try_into().ok()?);
                at += 8;
                if entries.insert(ChainRef::from_bytes(chain), seq).is_some() {
                    return None;
                }
            }
            writes.push((subject, DerivedClock::from_entries(entries)));
        }
        let digest: [u8; 32] = rest.get(at..at + 32)?.try_into().ok()?;
        at += 32;
        if at != rest.len() {
            return None;
        }
        let stub = Self {
            scope,
            account: AccountId::from_bytes(id_at(0)?),
            device: DeviceId::from_bytes(id_at(32)?),
            generation: u32::from_be_bytes(rest.get(64..68)?.try_into().ok()?),
            seq: u64::from_be_bytes(rest.get(68..76)?.try_into().ok()?),
            depth: u32::from_be_bytes(rest.get(76..80)?.try_into().ok()?),
            body_bytes,
            created_at_ms,
            newest_losses: loss_ids,
            writes,
        };
        (stub.write_clocks_digest() == digest).then_some(stub)
    }
}

/// A stub indexed against the graph's chains.
pub(super) struct Stub {
    pub(super) chain: usize,
    pub(super) seq: u64,
    pub(super) depth: u32,
    pub(super) body_bytes: u32,
    pub(super) created_at_ms: u64,
    pub(super) newest_losses: Vec<RoomOperationId>,
    /// The write clock of each subject the pruned record wrote, by subject.
    pub(super) writes: BTreeMap<SubjectId, (SubjectKey, DerivedClock)>,
}

impl Graph {
    /// Takes `stubs`, each standing in for the record of its id from now on.
    /// A record stored here keeps standing for itself; a stub whose chain
    /// reference does not derive is left out.
    pub(super) fn seed_stubs(&mut self, stubs: BTreeMap<RoomOperationId, GovernanceStub>) {
        if !stubs.is_empty() {
            // A stub decides whether a version history is a chain, so every
            // derived value of the earlier shape must drop.
            self.shape = self.shape.wrapping_add(1);
            // A stub graph never measures coverage incrementally; drop any
            // covered set measured before the stubs arrived, and the live
            // state, which a fast-path digest must not read without the
            // pruned records.
            self.release_kept_coverage();
            self.live_state_ready = false;
        }
        for (operation_id, stub) in stubs {
            if self.get(operation_id).is_some() {
                continue;
            }
            let Some(chain) = self.chain(stub.scope, stub.account, stub.device, stub.generation)
            else {
                continue;
            };
            if let Some(previous) = self.stubs.remove(&operation_id) {
                self.count_stub(previous.chain, previous.body_bytes, false);
            }
            self.count_stub(chain, stub.body_bytes, true);
            self.stubs.insert(
                operation_id,
                Stub {
                    chain,
                    seq: stub.seq,
                    depth: stub.depth,
                    body_bytes: stub.body_bytes,
                    created_at_ms: stub.created_at_ms,
                    newest_losses: stub.newest_losses,
                    writes: stub
                        .writes
                        .into_iter()
                        .map(|(subject, clock)| (SubjectId::of(&subject), (subject, clock)))
                        .collect(),
                },
            );
        }
    }

    /// Adds to `missing` every newest loss of `stub` that is not present: a
    /// record naming the stub reads them as its past.
    pub(super) fn stub_losses_missing(&self, stub: &Stub, missing: &mut Vec<RoomOperationId>) {
        for loss in &stub.newest_losses {
            let present = self
                .get(*loss)
                .is_some_and(|loss| self.nodes[loss].is_present());
            if !present {
                missing.push(*loss);
            }
        }
    }

    /// The stubs `node`'s causal past continues through in its own scope,
    /// with their ids: as [`Graph::walk_edges`] does for stored records.
    pub(super) fn stub_edges_by_id(
        &self,
        node: NodeId,
    ) -> impl Iterator<Item = (RoomOperationId, &Stub)> + '_ {
        let record = &self.nodes[node];
        let scope = record.body().scope;
        let mut ids = record.parents();
        ids.extend(record.named());
        ids.into_iter()
            .filter_map(move |id| Some((id, self.stubs.get(&id)?)))
            .filter(move |(_, stub)| self.chains[stub.chain].scope == scope)
    }

    /// [`Graph::stub_edges_by_id`] without the ids.
    pub(super) fn stub_edges(&self, node: NodeId) -> impl Iterator<Item = &Stub> + '_ {
        self.stub_edges_by_id(node).map(|(_, stub)| stub)
    }

    /// Whether the stored record `other` lies in the causal past of the
    /// record `stub` stands for: below it on its chain, or one of its newest
    /// losses or in the past one holds.
    pub(super) fn stub_holds(&self, stub: &Stub, other: NodeId) -> bool {
        let record = &self.nodes[other];
        if record.chain == stub.chain && record.seq() < stub.seq {
            return true;
        }
        stub.newest_losses.iter().any(|loss| {
            self.get(*loss).is_some_and(|loss| {
                loss == other
                    || self.nodes[loss]
                        .frontier
                        .as_ref()
                        .is_some_and(|frontier| self.contains(frontier, other))
            })
        })
    }

    /// Whether the anchor head `head` is `required` or holds it in its causal
    /// past, either of them a stored record or a stub (P-SPACE-AUTHZ rule 3).
    pub(super) fn head_holds(&self, head: RoomOperationId, required: RoomOperationId) -> bool {
        if head == required {
            return true;
        }
        match (self.get(head), self.get(required)) {
            (Some(head), Some(required)) => self.reaches(head, required),
            (None, Some(required)) => self
                .stubs
                .get(&head)
                .is_some_and(|stub| self.stub_holds(stub, required)),
            (Some(head), None) => self
                .stubs
                .get(&required)
                .is_some_and(|required| self.reaches_stub(head, required)),
            (None, None) => match (self.stubs.get(&head), self.stubs.get(&required)) {
                (Some(head), Some(required)) => {
                    head.chain == required.chain && head.seq > required.seq
                }
                _ => false,
            },
        }
    }

    /// Whether `stub` lies in the stored record `node`'s causal past: some
    /// record or stub of its past is on its chain at or above it.
    fn reaches_stub(&self, node: NodeId, stub: &Stub) -> bool {
        let mut visited = BTreeSet::new();
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            if !visited.insert(current) {
                continue;
            }
            let record = &self.nodes[current];
            if record.chain == stub.chain && record.seq() > stub.seq {
                return true;
            }
            if record.depth <= stub.depth {
                continue;
            }
            if self
                .stub_edges(current)
                .any(|other| other.chain == stub.chain && other.seq >= stub.seq)
            {
                return true;
            }
            stack.extend(self.walk_edges(current));
        }
        false
    }

    /// The stub of the present record `node`, as the device pruning it
    /// stores it.
    pub(super) fn stub_of(&self, node: NodeId) -> GovernanceStub {
        let record = &self.nodes[node];
        let chain = &self.chains[record.chain];
        let writes = record
            .header
            .writes
            .as_slice()
            .iter()
            .filter_map(|write| {
                let subject = SubjectId::of(&write.subject);
                Some((write.subject, record.clocks.get(&subject)?.clone()))
            })
            .collect();
        GovernanceStub {
            scope: chain.scope,
            account: chain.account,
            device: chain.device,
            generation: chain.generation,
            seq: record.seq(),
            depth: record.depth,
            body_bytes: u32::try_from(record.body().operation_body.as_slice().len())
                .unwrap_or(u32::MAX),
            created_at_ms: record.body().created_at_ms,
            newest_losses: self.newest_loss_ids(node),
            writes,
        }
    }
}

impl GovernanceEvaluator {
    /// Hands in the stubs of the records this device pruned
    /// (P-SPACE-CHECKPOINTS slice SC4b), before the records it keeps are
    /// inserted: each stands in for its record from then on.
    pub fn seed_stubs(&mut self, stubs: BTreeMap<RoomOperationId, GovernanceStub>) {
        self.graph.seed_stubs(
            stubs
                .into_iter()
                .filter(|(_, stub)| {
                    stub.scope.room_id == self.room_id
                        && matches!(
                            stub.scope.kind,
                            hub_core::room_scope::RoomScopeKind::SPACE_GOVERNANCE
                                | hub_core::room_scope::RoomScopeKind::CHANNEL_AUTHORITY
                        )
                })
                .collect(),
        );
    }

    /// The stub a device pruning the present record `operation_id` keeps of
    /// it; `None` for a record not present here.
    #[must_use]
    pub fn stub(&self, operation_id: RoomOperationId) -> Option<GovernanceStub> {
        let node = self.graph.get(operation_id)?;
        if matches!(
            self.graph.nodes[node].action,
            hub_core::room_scoped_control::DecodedRoomScopedControlAction::SpaceJoinPolicySet(_)
        ) && self.state().space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP)
        {
            return None;
        }
        self.graph.nodes[node]
            .is_present()
            .then(|| self.graph.stub_of(node))
    }
}
