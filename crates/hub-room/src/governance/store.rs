//! The facts of stored governance records the design's section 3.3 keeps
//! in governance tables (ADR 0055 plan slice S46m), read off the evaluator:
//! the references a record makes, a subject's heads and their joined
//! clock, and a loss's frontier by chain. A device writes only the records
//! and positions tables yet; the others wait for a reader.

use std::{collections::BTreeMap, sync::Arc};

use hub_core::{
    ids::{ChainRef, RoomOperationId},
    room_scope::RoomScopeIdBody,
    room_scoped_control::{DecodedRoomScopedControlAction, decode_room_scoped_control_action},
    room_scoped_governance::{SubjectKey, decode_governance_record},
};

use super::{
    GovernanceEvaluator, GovernanceInput,
    author::subject_heads,
    subject::{SubjectId, action_references, written_clock},
};

/// How a stored governance record names another (the design's
/// `room_scoped_gov_dependents`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GovernanceReference {
    /// Its previous operation or a causal parent.
    Parent,
    /// A head one of its writes supersedes.
    Supersedes,
    /// A head one of its reads names as seen.
    Seen,
    /// An entry of its named authority.
    Authority,
    /// A record its action names.
    Action,
    /// A Space head a channel-scope record's anchor names (P-SPACE-AUTHZ).
    Anchor,
}

impl GovernanceInput {
    /// Every record this one names, with how, each (record, kind) once: its
    /// parents, its header's superseded and seen heads and authority, and
    /// what its action names. The genesis's own id, which it names as its
    /// authority, is left out.
    #[must_use]
    pub fn references(&self) -> Vec<(RoomOperationId, GovernanceReference)> {
        let body = &self.operation.unsigned.id_body;
        let own = self.operation.unsigned.operation_id;
        let mut named: Vec<(RoomOperationId, GovernanceReference)> = Vec::new();
        named.extend(
            body.previous_operation_id
                .iter()
                .chain(body.causal_parents.as_slice())
                .map(|id| (*id, GovernanceReference::Parent)),
        );
        for write in self.header.writes.as_slice() {
            named.extend(
                write
                    .supersedes
                    .as_slice()
                    .iter()
                    .map(|id| (*id, GovernanceReference::Supersedes)),
            );
        }
        for read in self.header.reads.as_slice() {
            named.extend(
                read.seen
                    .as_slice()
                    .iter()
                    .map(|id| (*id, GovernanceReference::Seen)),
            );
        }
        named.extend(
            self.header
                .authority
                .as_slice()
                .iter()
                .map(|id| (*id, GovernanceReference::Authority)),
        );
        if let Ok(action) = decode_room_scoped_control_action(&self.operation) {
            named.extend(
                action_references(&action)
                    .into_iter()
                    .map(|id| (id, GovernanceReference::Action)),
            );
        }
        if body.scope.channel_id.is_some()
            && let Ok(record) = decode_governance_record(&self.operation)
            && let Some(anchor) = record.action.anchor()
        {
            named.extend(
                anchor
                    .space
                    .as_slice()
                    .iter()
                    .map(|id| (*id, GovernanceReference::Anchor)),
            );
        }
        named.retain(|(id, _)| *id != own);
        named.sort_unstable();
        named.dedup();
        named
    }
}

/// One subject's heads as a device stores them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubjectHeads {
    /// Its stored records no other stored one had seen, ascending by id.
    pub heads: Vec<RoomOperationId>,
    /// The pointwise maximum of their clocks.
    pub clock: BTreeMap<ChainRef, u64>,
}

impl GovernanceEvaluator {
    /// A stored record as the evaluator holds it: its operation and its
    /// restored header.
    #[must_use]
    pub fn stored(&self, operation_id: RoomOperationId) -> Option<GovernanceInput> {
        let node = self.graph.get(operation_id)?;
        let record = &self.graph.nodes[node];
        Some(GovernanceInput {
            operation: Arc::clone(&record.operation),
            header: record.header.clone(),
        })
    }

    /// `subject`'s heads in `scope` among the records stored here, admitted
    /// or held, and their joined clock: what the governance subjects table
    /// would hold of it.
    #[must_use]
    pub fn subject_heads(&self, subject: &SubjectKey, scope: &RoomScopeIdBody) -> SubjectHeads {
        let ctx = self.quiet();
        let id = SubjectId::of(subject);
        let heads = subject_heads(&ctx, id, scope, usize::MAX);
        let mut clock = BTreeMap::new();
        for head in &heads {
            if let Some(stated) = written_clock(ctx.graph(), *head, id) {
                for (chain, seq) in stated.entries.as_slice() {
                    let entry = clock.entry(*chain).or_insert(0);
                    *entry = (*entry).max(*seq);
                }
            }
        }
        let mut heads: Vec<RoomOperationId> = heads
            .into_iter()
            .map(|node| self.graph.nodes[node].id())
            .collect();
        heads.sort_unstable();
        SubjectHeads { heads, clock }
    }

    /// A present record's newest losses seen (P-SPACE-CHECKPOINTS section
    /// 1), ascending: what its governance records row keeps, so its stub can
    /// carry them once it is pruned. Empty for a record not present here.
    #[must_use]
    pub fn newest_losses(&self, operation_id: RoomOperationId) -> Vec<RoomOperationId> {
        self.graph
            .get(operation_id)
            .filter(|node| self.graph.nodes[*node].is_present())
            .map(|node| self.graph.newest_loss_ids(node))
            .unwrap_or_default()
    }

    /// A present loss's or channel record's frontier by chain: each chain's
    /// highest sequence there and its maximal operations, ascending by
    /// chain -- what the governance frontiers table would hold of it.
    #[must_use]
    pub fn frontier_rows(
        &self,
        operation_id: RoomOperationId,
    ) -> Vec<(ChainRef, u64, Vec<RoomOperationId>)> {
        let frontier = match self.frontier(operation_id) {
            Some(frontier) => frontier,
            None => {
                // The frontier trim drops all but a few recently read derived
                // checkpoint frontiers after a batch. A stored boundary must
                // still be written for every checkpoint whose digest was
                // computed here, so derive a dropped one again.
                let Some(node) = self.graph.get(operation_id) else {
                    return Vec::new();
                };
                let record = &self.graph.nodes[node];
                if !matches!(
                    record.action,
                    DecodedRoomScopedControlAction::GovernanceCheckpoint(_)
                ) || record.digest.get().is_none()
                {
                    return Vec::new();
                }
                &self.graph.checkpoint_frontier(node).public
            }
        };
        frontier
            .chains()
            .map(|(chain, maxima)| {
                let highest = maxima
                    .iter()
                    .filter_map(|maximal| self.graph.get(*maximal))
                    .map(|node| self.graph.nodes[node].seq())
                    .max()
                    .unwrap_or(0);
                (*chain, highest, maxima.to_vec())
            })
            .collect()
    }
}
