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
//!   in a stub's past is answered by following the stub's own previous
//!   operations down its branch (a chain is linear only until it forks) and
//!   by the stub's newest losses, whose frontiers hold their pasts: so "is
//!   loss L in past(h)" for a pruned anchor head h is "is L at or below one
//!   of h's newest losses, or on h's branch".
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
/// (scope, account, device, generation), its sequence there, its previous
/// operation on that chain, its depth among the stored records, its signed
/// time, the newest losses in its causal past, and the write clock it derived
/// for each subject it wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceStub {
    pub scope: RoomScopeIdBody,
    pub account: AccountId,
    pub device: DeviceId,
    pub generation: u32,
    pub seq: u64,
    /// The record's own previous operation: which branch of its chain it
    /// continued, so a fork below the stub is not read as linear.
    pub previous_operation_id: Option<RoomOperationId>,
    pub depth: u32,
    /// Original canonical operation-body length, not sealed/container length.
    pub body_bytes: u32,
    /// The record's signed `created_at_ms`, which ADR 0062 R4 reads of a
    /// parent.
    pub created_at_ms: u64,
    pub newest_losses: Vec<RoomOperationId>,
    /// Each chain of the pruned record's causal past, its maximal operation
    /// there and that operation's sequence: what lets a later record's
    /// frontier keep every chain the stub's past held, not only its losses.
    pub frontier: Vec<(ChainRef, u64, RoomOperationId)>,
    /// Each subject the pruned record wrote, with the clock it derived there:
    /// a later head naming the stub joins these instead of walking the causal
    /// past for every dot the stub covered.
    pub(crate) writes: Vec<(SubjectKey, DerivedClock)>,
    /// The stub's optional region (ROOM-D01): the epoch number when the stub
    /// stands for an effective `CHANNEL_KEY_EPOCH`.
    pub ext: hub_core::governance_checkpoint::CheckpointStubExtensions,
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
            previous_operation_id: commitment.previous,
            depth: commitment.depth,
            body_bytes: commitment.body_bytes,
            created_at_ms,
            newest_losses: commitment.newest_losses.clone(),
            frontier: commitment.frontier.clone(),
            writes,
            ext: commitment.ext.clone(),
        };
        (*chain.as_bytes() == commitment.chain && stub.clocks_match(commitment)).then_some(stub)
    }

    /// The stub's stored form: the scope's canonical encoding behind its
    /// length (2 bytes, big-endian), the account and device (32 each), the
    /// generation (4), the sequence (8), a previous-operation flag and, when
    /// set, its id (32), the depth (4), the original body length (4), the
    /// signed time (8), then the newest losses (32 each), then the causal
    /// frontier (`ChainRef` 32, sequence as a varint, maximal operation id 32
    /// each), then each written subject's clock, then the digest of those
    /// clocks. Every count and subject length is a varint (unsigned LEB128,
    /// minimal); a clock follows its subject's canonical encoding and its
    /// entry count, and each entry names its chain by its one-based place in
    /// the frontier followed by how far its sequence lies below that
    /// frontier entry's, or by 0, its `ChainRef` (32) and its sequence. A
    /// clock's chains are chains of the record's causal past, which the
    /// frontier lists, so an entry takes two or three bytes instead of 40.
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
        bytes.push(u8::from(self.previous_operation_id.is_some()));
        if let Some(previous) = &self.previous_operation_id {
            bytes.extend_from_slice(previous.as_bytes());
        }
        bytes.extend_from_slice(&self.depth.to_be_bytes());
        bytes.extend_from_slice(&self.body_bytes.to_be_bytes());
        bytes.extend_from_slice(&self.created_at_ms.to_be_bytes());
        put_varint(&mut bytes, self.newest_losses.len() as u64);
        for loss in &self.newest_losses {
            bytes.extend_from_slice(loss.as_bytes());
        }
        put_varint(&mut bytes, self.frontier.len() as u64);
        let mut place: BTreeMap<ChainRef, (u64, u64)> = BTreeMap::new();
        for (index, (chain, seq, id)) in self.frontier.iter().enumerate() {
            bytes.extend_from_slice(chain.as_bytes());
            put_varint(&mut bytes, *seq);
            bytes.extend_from_slice(id.as_bytes());
            place.entry(*chain).or_insert((index as u64 + 1, *seq));
        }
        put_varint(&mut bytes, self.writes.len() as u64);
        for (subject, clock) in &self.writes {
            let subject = encode_canonical_body(subject).unwrap_or_default();
            put_varint(&mut bytes, subject.len() as u64);
            bytes.extend_from_slice(&subject);
            let entries: Vec<(ChainRef, u64)> = clock.entries().collect();
            put_varint(&mut bytes, entries.len() as u64);
            for (chain, seq) in entries {
                match place.get(&chain) {
                    Some((slot, top)) if seq <= *top => {
                        put_varint(&mut bytes, *slot);
                        put_varint(&mut bytes, top - seq);
                    }
                    _ => {
                        put_varint(&mut bytes, 0);
                        bytes.extend_from_slice(chain.as_bytes());
                        put_varint(&mut bytes, seq);
                    }
                }
            }
        }
        bytes.extend_from_slice(&self.write_clocks_digest());
        let ext = postcard::to_allocvec(&self.ext).unwrap_or_default();
        put_varint(&mut bytes, ext.len() as u64);
        bytes.extend_from_slice(&ext);
        bytes
    }

    /// A stored stub; `None` for bytes that are not one.
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let length = usize::from(u16::from_be_bytes(bytes.get(..2)?.try_into().ok()?));
        let scope = decode_canonical_body(bytes.get(2..2 + length)?).ok()?;
        let rest = bytes.get(2 + length..)?;
        let id_at = |at: usize| -> Option<[u8; 32]> { rest.get(at..at + 32)?.try_into().ok() };
        let mut fixed = 76;
        let previous_operation_id = match *rest.get(fixed)? {
            0 => {
                fixed += 1;
                None
            }
            1 => {
                fixed += 1;
                let previous = RoomOperationId::from_bytes(id_at(fixed)?);
                fixed += 32;
                Some(previous)
            }
            _ => return None,
        };
        if previous_operation_id.is_some_and(|previous| previous.as_bytes() == &[0; 32]) {
            return None;
        }
        let depth = u32::from_be_bytes(rest.get(fixed..fixed + 4)?.try_into().ok()?);
        let body_bytes = u32::from_be_bytes(rest.get(fixed + 4..fixed + 8)?.try_into().ok()?);
        if body_bytes == 0
            || u64::from(body_bytes) > hub_core::limits::ROOM_OPERATION_BODY_BYTES as u64
        {
            return None;
        }
        let created_at_ms = u64::from_be_bytes(rest.get(fixed + 8..fixed + 16)?.try_into().ok()?);
        let mut at = fixed + 16;
        let read_count =
            |at: &mut usize| -> Option<usize> { usize::try_from(read_varint(rest, at)?).ok() };
        let read_id = |at: &mut usize| -> Option<[u8; 32]> {
            let id = rest.get(*at..*at + 32)?.try_into().ok()?;
            *at += 32;
            Some(id)
        };
        let loss_count = read_count(&mut at)?;
        if loss_count > rest.len().saturating_sub(at) / 32 {
            return None;
        }
        let mut loss_ids = Vec::with_capacity(loss_count);
        for _ in 0..loss_count {
            loss_ids.push(RoomOperationId::from_bytes(read_id(&mut at)?));
        }
        let frontier_count = read_count(&mut at)?;
        if frontier_count > rest.len().saturating_sub(at) / 65 {
            return None;
        }
        let mut frontier: Vec<(ChainRef, u64, RoomOperationId)> =
            Vec::with_capacity(frontier_count);
        for _ in 0..frontier_count {
            let chain = ChainRef::from_bytes(read_id(&mut at)?);
            let seq = read_varint(rest, &mut at)?;
            let id = RoomOperationId::from_bytes(read_id(&mut at)?);
            if seq == 0 {
                return None;
            }
            frontier.push((chain, seq, id));
        }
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
            if entry_count > rest.len().saturating_sub(at) / 2 {
                return None;
            }
            let mut entries = BTreeMap::new();
            for _ in 0..entry_count {
                let slot = read_count(&mut at)?;
                let (chain, seq) = if slot == 0 {
                    let chain = ChainRef::from_bytes(read_id(&mut at)?);
                    (chain, read_varint(rest, &mut at)?)
                } else {
                    let (chain, top, _) = frontier.get(slot - 1)?;
                    (*chain, top.checked_sub(read_varint(rest, &mut at)?)?)
                };
                if entries.insert(chain, seq).is_some() {
                    return None;
                }
            }
            writes.push((subject, DerivedClock::from_entries(entries)));
        }
        let digest: [u8; 32] = rest.get(at..at + 32)?.try_into().ok()?;
        at += 32;
        let ext_len = read_count(&mut at)?;
        let ext_end = at.checked_add(ext_len)?;
        let ext = postcard::from_bytes(rest.get(at..ext_end)?).ok()?;
        at = ext_end;
        if at != rest.len() {
            return None;
        }
        let stub = Self {
            scope,
            account: AccountId::from_bytes(id_at(0)?),
            device: DeviceId::from_bytes(id_at(32)?),
            generation: u32::from_be_bytes(rest.get(64..68)?.try_into().ok()?),
            seq: u64::from_be_bytes(rest.get(68..76)?.try_into().ok()?),
            previous_operation_id,
            depth,
            body_bytes,
            created_at_ms,
            newest_losses: loss_ids,
            frontier,
            writes,
            ext,
        };
        (stub.write_clocks_digest() == digest).then_some(stub)
    }
}

/// Appends `value` as an unsigned LEB128 varint.
fn put_varint(bytes: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        bytes.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    bytes.push(value as u8);
}

/// Reads the minimal unsigned LEB128 varint at `at`, moving past it; `None`
/// for one that is cut short, overlong or wider than 64 bits, so every value
/// has one stored form.
fn read_varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0_u64;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.get(*at)?;
        *at += 1;
        let part = u64::from(byte & 0x7f);
        if shift == 63 && part > 1 {
            return None;
        }
        value |= part << shift;
        if byte & 0x80 == 0 {
            // A last byte of zero after the first adds nothing: overlong.
            return (shift == 0 || byte != 0).then_some(value);
        }
    }
    None
}

/// A stub indexed against the graph's chains.
pub(super) struct Stub {
    pub(super) chain: usize,
    pub(super) seq: u64,
    /// The record's previous operation on its chain: its branch below the
    /// stub.
    pub(super) previous: Option<RoomOperationId>,
    pub(super) depth: u32,
    pub(super) body_bytes: u32,
    pub(super) created_at_ms: u64,
    pub(super) newest_losses: Vec<RoomOperationId>,
    /// The past's maxima on every chain the record held, by chain reference.
    pub(super) frontier: Vec<(ChainRef, u64, RoomOperationId)>,
    /// The write clock of each subject the pruned record wrote, by subject.
    pub(super) writes: BTreeMap<SubjectId, (SubjectKey, DerivedClock)>,
    /// The epoch number when this stub stands for an effective
    /// `CHANNEL_KEY_EPOCH` (ROOM-D01); `None` for every other stub.
    pub(super) epoch: Option<u32>,
    /// The audience root id and root epoch when the pruned record was a
    /// Space-line root carrier (ROOM-D01 final round); `None` otherwise.
    pub(super) root_id: Option<[u8; 32]>,
    pub(super) root_epoch: Option<u32>,
    /// GOV-05: whether the pruned record opened a creation bucket (its stub's
    /// `opens_creation_bucket`).
    pub(super) opens_creation_bucket: bool,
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
            let epoch = stub.ext.epoch.and_then(|number| {
                stub.writes.iter().find_map(|(subject, _)| match subject {
                    SubjectKey::Epoch {
                        channel_id,
                        epoch_id,
                    } => Some(((*channel_id, *epoch_id), number)),
                    _ => None,
                })
            });
            let replaced = self.stubs.remove(&operation_id).is_some();
            if replaced {
                self.count_stub(chain, stub.body_bytes, false);
                self.stub_epochs
                    .retain(|_, (stub_id, _)| *stub_id != operation_id);
            }
            self.count_stub(chain, stub.body_bytes, true);
            if !replaced {
                self.chain_stub_position(chain, stub.seq, stub.created_at_ms);
            }
            if stub.ext.opens_creation_bucket == Some(true) {
                self.chains[chain].stub_opening.insert(stub.seq);
            }
            self.stubs.insert(
                operation_id,
                Stub {
                    chain,
                    seq: stub.seq,
                    previous: stub.previous_operation_id,
                    depth: stub.depth,
                    body_bytes: stub.body_bytes,
                    created_at_ms: stub.created_at_ms,
                    newest_losses: stub.newest_losses,
                    frontier: stub.frontier,
                    writes: stub
                        .writes
                        .into_iter()
                        .map(|(subject, clock)| (SubjectId::of(&subject), (subject, clock)))
                        .collect(),
                    epoch: stub.ext.epoch,
                    root_id: stub.ext.root_id,
                    root_epoch: stub.ext.root_epoch,
                    opens_creation_bucket: stub.ext.opens_creation_bucket == Some(true),
                },
            );
            if let Some((epoch, number)) = epoch {
                self.stub_epochs.insert(epoch, (operation_id, number));
            }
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
        // The frontier's own maxima decide which chains a later frontier
        // holds; a top neither present nor stubbed leaves it incomplete.
        for (_, _, top) in &stub.frontier {
            let known = self
                .get(*top)
                .is_some_and(|node| self.nodes[node].is_present())
                || self.stubs.contains_key(top);
            if !known {
                missing.push(*top);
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
    /// record `stub` stands for: on its branch below it, or one of its newest
    /// losses or in the past one holds.
    pub(super) fn stub_holds(&self, stub: &Stub, other: NodeId) -> bool {
        self.stub_holds_in(stub, other, &mut BTreeSet::new())
    }

    fn stub_holds_in(
        &self,
        stub: &Stub,
        other: NodeId,
        visited: &mut BTreeSet<RoomOperationId>,
    ) -> bool {
        let record = &self.nodes[other];
        if record.chain == stub.chain && self.stub_holds_id(stub, record.id(), record.seq()) {
            return true;
        }
        let chain_ref = self.chains[record.chain].chain_ref;
        for (chain, seq, top) in &stub.frontier {
            if *chain == chain_ref && self.stub_top_holds(*top, *seq, other, visited) {
                return true;
            }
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

    /// Whether the frontier top `top` at `seq` of a stub's past holds `other`:
    /// the top itself, one of its own present descendants, or a stub standing
    /// for it; on a linear chain its sequence alone decides.
    pub(super) fn stub_top_holds(
        &self,
        top: RoomOperationId,
        seq: u64,
        other: NodeId,
        visited: &mut BTreeSet<RoomOperationId>,
    ) -> bool {
        let record = &self.nodes[other];
        if top == record.id() {
            return true;
        }
        if let Some(node) = self.get(top) {
            if self.reaches(node, other) {
                return true;
            }
        } else if let Some(top_stub) = self.stubs.get(&top) {
            if visited.insert(top) && self.stub_holds_in(top_stub, other, visited) {
                return true;
            }
        } else if !self.chains[record.chain].forked && record.seq() < seq {
            return true;
        }
        false
    }

    /// Whether `other` at `seq` on `stub`'s chain lies below `stub` on the
    /// branch the stub continued: linear by sequence only until the chain
    /// forks, then the stub's own previous operations decide.
    pub(super) fn stub_holds_id(&self, stub: &Stub, other: RoomOperationId, seq: u64) -> bool {
        if seq >= stub.seq {
            return false;
        }
        if !self.chains[stub.chain].forked {
            return true;
        }
        self.chain_prefix_holds(stub.previous, stub.chain, other, seq)
    }

    /// Whether following previous operations from `start` reaches `target` at
    /// `seq` on `chain`: the branch a record, stub or frontier maximum
    /// continued. Present records and stubs each name their own previous.
    pub(super) fn chain_prefix_holds(
        &self,
        start: Option<RoomOperationId>,
        chain: usize,
        target: RoomOperationId,
        seq: u64,
    ) -> bool {
        let mut visited = BTreeSet::new();
        let mut previous = start;
        while let Some(id) = previous {
            if !visited.insert(id) {
                return false;
            }
            match (self.get(id), self.stubs.get(&id)) {
                (Some(node), _) => {
                    let record = &self.nodes[node];
                    if record.chain != chain {
                        return false;
                    }
                    let at = record.seq();
                    if at == seq {
                        return id == target;
                    }
                    if at < seq {
                        return false;
                    }
                    previous = record.body().previous_operation_id;
                }
                (None, Some(stub)) => {
                    if stub.chain != chain {
                        return false;
                    }
                    if stub.seq == seq {
                        return id == target;
                    }
                    if stub.seq < seq {
                        return false;
                    }
                    previous = stub.previous;
                }
                (None, None) => return false,
            }
        }
        false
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
                .is_some_and(|required_stub| self.reaches_stub(head, required, required_stub)),
            (None, None) => match (self.stubs.get(&head), self.stubs.get(&required)) {
                (Some(head_stub), Some(required_stub)) => {
                    self.stub_holds_id(head_stub, required, required_stub.seq)
                }
                _ => false,
            },
        }
    }

    /// Whether `required_id`'s stub lies in the stored record `node`'s causal
    /// past: some record or stub of its past continues the stub's branch at
    /// or above it.
    fn reaches_stub(&self, node: NodeId, required_id: RoomOperationId, stub: &Stub) -> bool {
        let mut visited = BTreeSet::new();
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            if !visited.insert(current) {
                continue;
            }
            let record = &self.nodes[current];
            if record.chain == stub.chain
                && record.seq() > stub.seq
                && self.chain_prefix_holds(
                    record.body().previous_operation_id,
                    stub.chain,
                    required_id,
                    stub.seq,
                )
            {
                return true;
            }
            if record.depth <= stub.depth {
                continue;
            }
            if self.stub_edges(current).any(|other| {
                other.chain == stub.chain
                    && other.seq >= stub.seq
                    && self.chain_prefix_holds(other.previous, stub.chain, required_id, stub.seq)
            }) {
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
        let mut frontier: Vec<(ChainRef, u64, RoomOperationId)> = self
            .frontier_tops(&self.causal_frontier(node))
            .into_iter()
            .map(|(chain, (seq, id))| (self.chains[chain].chain_ref, seq, id))
            .collect();
        frontier.sort_unstable_by(|left, right| left.0.cmp(&right.0));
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
        let ext = match &record.action {
            hub_core::room_scoped_control::DecodedRoomScopedControlAction::ChannelKeyEpoch(
                announcement,
            ) if record.verdict.is_effective() => {
                hub_core::governance_checkpoint::CheckpointStubExtensions {
                    epoch: Some(announcement.epoch.epoch),
                    root_id: announcement
                        .ext
                        .audience_root
                        .as_ref()
                        .map(|root| root.root_id),
                    root_epoch: announcement
                        .ext
                        .audience_root
                        .as_ref()
                        .map(|root| root.epoch.epoch),
                    ..Default::default()
                }
            }
            _ => Default::default(),
        };
        // GOV-05: a stub holder keys creation buckets as a full holder does.
        let ext = hub_core::governance_checkpoint::CheckpointStubExtensions {
            opens_creation_bucket: (chain.scope.kind
                == hub_core::room_scope::RoomScopeKind::SPACE_GOVERNANCE
                && record.verdict.is_effective()
                && self.bucket_witnessed(node))
            .then_some(true),
            ..ext
        };
        GovernanceStub {
            scope: chain.scope,
            account: chain.account,
            device: chain.device,
            generation: chain.generation,
            seq: record.seq(),
            previous_operation_id: record.body().previous_operation_id,
            depth: record.depth,
            body_bytes: u32::try_from(record.body().operation_body.as_slice().len())
                .unwrap_or(u32::MAX),
            created_at_ms: record.body().created_at_ms,
            newest_losses: self.newest_loss_ids(node),
            frontier,
            writes,
            ext,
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

#[cfg(test)]
mod stored_form_tests {
    use super::*;

    fn chain(byte: u8) -> ChainRef {
        ChainRef::from_bytes([byte; 32])
    }

    /// A stub whose clock names one chain of its frontier at its top, one
    /// below it, and one chain the frontier does not hold.
    fn stub() -> GovernanceStub {
        let scope = RoomScopeIdBody {
            version: WireVersion::new(),
            kind: hub_core::room_scope::RoomScopeKind::SPACE_GOVERNANCE,
            room_id: hub_core::ids::RoomId::from_bytes([1; 32]),
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        };
        GovernanceStub {
            scope,
            account: AccountId::from_bytes([2; 32]),
            device: DeviceId::from_bytes([3; 32]),
            generation: 1,
            seq: 9,
            previous_operation_id: Some(RoomOperationId::from_bytes([4; 32])),
            depth: 12,
            body_bytes: 200,
            created_at_ms: 1_000,
            newest_losses: vec![RoomOperationId::from_bytes([5; 32])],
            frontier: vec![
                (chain(6), 300, RoomOperationId::from_bytes([7; 32])),
                (chain(8), 2, RoomOperationId::from_bytes([9; 32])),
            ],
            writes: vec![(
                SubjectKey::Space,
                DerivedClock::from_entries(BTreeMap::from([
                    (chain(6), 300),
                    (chain(8), 1),
                    (chain(10), 70_000),
                ])),
            )],
            ext: Default::default(),
        }
    }

    /// Item 6 of round 7: a clock entry on a frontier chain takes a place and
    /// a distance, not its 32-byte chain and 8-byte sequence, and every
    /// stub reads back exactly, an entry off the frontier included.
    #[test]
    fn the_compact_stored_form_reads_back_exactly() {
        let stub = stub();
        let bytes = stub.to_bytes();
        assert_eq!(GovernanceStub::from_bytes(&bytes), Some(stub.clone()));
        let mut bare = stub.clone();
        bare.writes.clear();
        let clock_bytes = bytes.len() - bare.to_bytes().len();
        // The subject's length, the subject, the entry count, then 2 + 2 +
        // (1 + 32 + 3) entry bytes, against 3 * 40 in the old form.
        let subject = encode_canonical_body(&SubjectKey::Space).unwrap().len();
        assert_eq!(clock_bytes, 1 + subject + 1 + 2 + 2 + 36);
    }

    /// ROOM-D01 fix round 2: an epoch stub's optional region survives the
    /// stored form with its epoch number.
    #[test]
    fn an_epoch_stub_keeps_its_number_in_the_stored_form() {
        let mut stub = stub();
        stub.ext.epoch = Some(9);
        let bytes = stub.to_bytes();
        assert_eq!(
            GovernanceStub::from_bytes(&bytes).map(|stub| stub.ext.epoch),
            Some(Some(9))
        );
    }

    /// Every value has one stored form: an overlong varint is refused.
    #[test]
    fn an_overlong_varint_is_refused() {
        let mut at = 0;
        assert_eq!(read_varint(&[0x80, 0x00], &mut at), None);
        let mut at = 0;
        assert_eq!(read_varint(&[0x00], &mut at), Some(0));
        let mut written = Vec::new();
        put_varint(&mut written, u64::MAX);
        let mut at = 0;
        assert_eq!(read_varint(&written, &mut at), Some(u64::MAX));
        assert_eq!(at, written.len());
        let mut at = 0;
        assert_eq!(
            read_varint(
                &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x02],
                &mut at
            ),
            None
        );
    }
}
