use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use hub_core::{
    ids::{AccountId, OperationId},
    view::ProfileView,
};

use crate::domain::{CausalDomainNode, DecodedDomainBody, DecodedDomainOperation};

/// bound: live -- the unpruned source operations of one account; pruned operations collapse into
/// runs and leave the count (L7/A5).
pub const MAX_PROFILE_INPUT_OPERATIONS: usize = 1_000_000;
/// bound: live -- linear in the unpruned source operations one reduction reads; pruned operations
/// leave it (L7/A5).
pub const MAX_PROFILE_GRAPH_EDGES: usize = 10_000_000;
/// bound: live -- linear in the unpruned source operations one reduction reads; pruned operations
/// leave it (L7/A5).
pub const MAX_PROFILE_TRAVERSAL_STEPS: usize = 10_000_000;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_PROFILE_FRONTIER: usize = 32;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_TRACKED_MISSING_EVIDENCE: usize = 33;

#[derive(Clone, Copy)]
pub(crate) struct ProfileLimits {
    pub max_input_operations: usize,
    pub max_graph_edges: usize,
    pub max_traversal_steps: usize,
}

impl ProfileLimits {
    const PRODUCTION: Self = Self {
        max_input_operations: MAX_PROFILE_INPUT_OPERATIONS,
        max_graph_edges: MAX_PROFILE_GRAPH_EDGES,
        max_traversal_steps: MAX_PROFILE_TRAVERSAL_STEPS,
    };
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedProfileOperation {
    pub operation_id: OperationId,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufferedProfileOperation {
    pub operation_id: OperationId,
    pub reason: ProfileBufferReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedProfileOperation {
    pub operation_id: OperationId,
    pub reason: ProfileRejectionReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileReduction {
    pub account_id: AccountId,
    pub profile: Option<ProfileView>,
    /// C25: the banner of `profile`'s operation. The stored [`ProfileView`] keeps its shape, so
    /// the banner rides the reduction, which is never stored.
    pub banner: Option<hub_core::domain::ProfileBannerKey>,
    /// The selected photo reference, kept outside the frozen stored ProfileView shape.
    pub small_avatar_ref: Option<hub_core::profile_avatar::ProfileAvatarBlobRef>,
    /// Whether `profile`'s operation declares the account automated (a bot), kept outside the
    /// stored ProfileView shape like the banner.
    pub automated: bool,
    /// The command list `profile`'s operation names (a bot's slash commands), kept outside the
    /// stored ProfileView shape like the banner.
    pub commands: Option<hub_core::bot_commands::BotCommandsRef>,
    /// Whether the selected profile accepts friend pokes; absent means false.
    pub accepts_pokes: bool,
    /// Whether `profile`'s operation declares the bot AI-operated (docs/design/bot-mcp.md 5.8),
    /// kept outside the stored ProfileView shape like the banner.
    pub ai_operated: bool,
    pub heads: Vec<OperationId>,
    pub accepted: Vec<AcceptedProfileOperation>,
    pub buffered: Vec<BufferedProfileOperation>,
    pub rejected: Vec<RejectedProfileOperation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileBufferReason {
    MissingEvidence(Vec<OperationId>),
    MissingEvidenceLimitExceeded { limit: usize },
    ProfileParentBuffered { parent: OperationId },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileRejectionReason {
    LateAfterRotation,
    WrongAccount,
    ConflictingOperationId,
    InvalidCausalOwner {
        operation_id: OperationId,
    },
    CausalCycle,
    ProfileParentNotOuterCausal {
        parent: OperationId,
    },
    InvalidProfileParent {
        parent: OperationId,
    },
    InvalidGenesis,
    ProfileFrontierLimitExceeded {
        limit: usize,
    },
    IncompleteFrontier {
        expected: Vec<OperationId>,
        actual: Vec<OperationId>,
    },
    InvalidRevision {
        expected: u64,
        actual: u64,
    },
    RevisionOverflow,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProfileReduceError {
    #[error("profile input exceeds limit: {actual} > {limit}")]
    InputTooLarge { actual: usize, limit: usize },
    #[error("profile graph edge work exceeds deterministic limit: {limit}")]
    GraphWorkExceeded { limit: usize },
    #[error("profile ancestry work exceeds deterministic limit: {limit}")]
    TraversalWorkExceeded { limit: usize },
}

#[derive(Clone)]
enum IndexedOperation<'a> {
    Unique {
        node: &'a CausalDomainNode,
        decoded: Option<&'a DecodedDomainOperation>,
    },
    Conflicting,
}

struct Node {
    parents: Vec<OperationId>,
    direct_issue: Option<CausalIssue>,
}

#[derive(Clone, Debug)]
enum CausalIssue {
    Missing(MissingEvidence),
    InvalidOwner(OperationId),
    Conflict,
}

#[derive(Clone, Debug)]
enum MissingEvidence {
    Ids(Vec<OperationId>),
    Overflow,
}

#[derive(Clone, Debug)]
enum ProfileFrontier {
    Ids(Vec<OperationId>),
    Overflow,
}

struct NodeResult {
    issue: Option<CausalIssue>,
    frontier: ProfileFrontier,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProfileStatus {
    Accepted,
    Buffered,
    Rejected,
}

/// Verified checkpoint classification supplied by the account reducer, not remote claims.
#[derive(Default)]
pub(crate) struct ProfileRotation {
    pub current: BTreeSet<OperationId>,
    pub late: BTreeSet<OperationId>,
    pub ignored: BTreeSet<OperationId>,
    pub new: BTreeSet<OperationId>,
    pub heads: BTreeSet<OperationId>,
}

#[must_use = "profile reduction quota failures must be handled"]
pub fn reduce_profile(
    account_id: AccountId,
    operations: &[DecodedDomainOperation],
) -> Result<ProfileReduction, ProfileReduceError> {
    let nodes: Vec<_> = operations
        .iter()
        .map(CausalDomainNode::from_decoded)
        .collect();
    reduce_profile_iter(
        account_id,
        operations.iter(),
        nodes.iter(),
        nodes.len(),
        ProfileLimits::PRODUCTION,
        None,
    )
}

// Path-local integration fixtures compile this module without the account reducer.
#[allow(dead_code)]
pub(crate) fn reduce_profile_with_causal(
    account_id: AccountId,
    operations: &[DecodedDomainOperation],
    nodes: &[CausalDomainNode],
) -> Result<ProfileReduction, ProfileReduceError> {
    reduce_profile_with_causal_and_limits(account_id, operations, nodes, ProfileLimits::PRODUCTION)
}

pub(crate) fn reduce_profile_with_causal_and_limits(
    account_id: AccountId,
    operations: &[DecodedDomainOperation],
    nodes: &[CausalDomainNode],
    limits: ProfileLimits,
) -> Result<ProfileReduction, ProfileReduceError> {
    reduce_profile_causal_inner(account_id, operations, nodes, limits, None)
}

// Path-local integration fixtures compile this module without the account reducer.
#[allow(dead_code)]
pub(crate) fn reduce_profile_with_rotation(
    account_id: AccountId,
    operations: &[DecodedDomainOperation],
    nodes: &[CausalDomainNode],
    rotation: &ProfileRotation,
) -> Result<ProfileReduction, ProfileReduceError> {
    reduce_profile_causal_inner(
        account_id,
        operations,
        nodes,
        ProfileLimits::PRODUCTION,
        Some(rotation),
    )
}

fn reduce_profile_causal_inner(
    account_id: AccountId,
    operations: &[DecodedDomainOperation],
    nodes: &[CausalDomainNode],
    limits: ProfileLimits,
    rotation: Option<&ProfileRotation>,
) -> Result<ProfileReduction, ProfileReduceError> {
    reduce_profile_iter(
        account_id,
        operations.iter(),
        nodes.iter(),
        operations.len().max(nodes.len()),
        limits,
        rotation,
    )
}

fn reduce_profile_iter<'a>(
    account_id: AccountId,
    operations: impl IntoIterator<Item = &'a DecodedDomainOperation>,
    causal_nodes: impl IntoIterator<Item = &'a CausalDomainNode>,
    operation_count: usize,
    limits: ProfileLimits,
    rotation: Option<&ProfileRotation>,
) -> Result<ProfileReduction, ProfileReduceError> {
    enforce_profile_input_limit(operation_count, limits.max_input_operations)?;

    let (indexed, profile_ids) = index_operations(operations, causal_nodes);
    let (nodes, children, mut indegrees) =
        build_graph(account_id, &indexed, limits.max_graph_edges, rotation)?;
    let mut ready: BTreeSet<_> = indegrees
        .iter()
        .filter_map(|(operation_id, indegree)| (*indegree == 0).then_some(*operation_id))
        .collect();
    let mut node_results = BTreeMap::new();
    let mut profile_statuses = BTreeMap::new();
    let mut accepted = Vec::new();
    let mut buffered = Vec::new();
    let mut rejected = Vec::new();
    let mut traversal_steps = 0;

    while let Some(operation_id) = ready.pop_first() {
        let (causal_node, decoded) = match indexed[&operation_id] {
            IndexedOperation::Unique { node, decoded } => (node, decoded),
            IndexedOperation::Conflicting => unreachable!("conflicts are not graph nodes"),
        };
        let node = &nodes[&operation_id];
        let issue = combined_issue(node, &node_results);
        let inherited = if issue.is_none() {
            merge_parent_frontiers(
                &node.parents,
                &node_results,
                &indexed,
                &mut traversal_steps,
                limits.max_traversal_steps,
            )?
        } else {
            ProfileFrontier::Ids(Vec::new())
        };

        let decoded_profile = decoded.and_then(|operation| match operation.body() {
            DecodedDomainBody::ProfileSet(profile) => Some((operation, profile)),
            _ => None,
        });
        let frontier = if let Some((operation, profile)) = decoded_profile {
            let outcome = if causal_node.account_id() != account_id {
                Err(ProfileFailure::Rejected(
                    ProfileRejectionReason::WrongAccount,
                ))
            } else if rotation.is_some_and(|rotation| rotation.late.contains(&operation_id)) {
                Err(ProfileFailure::Rejected(
                    ProfileRejectionReason::LateAfterRotation,
                ))
            } else if rotation.is_some_and(|rotation| rotation.current.contains(&operation_id)) {
                Ok(())
            } else if let Some(issue) = &issue {
                Err(failure_from_issue(issue))
            } else {
                validate_profile(operation, profile, &inherited, &profile_statuses, &indexed)
            };
            match outcome {
                Ok(()) => {
                    profile_statuses.insert(operation_id, ProfileStatus::Accepted);
                    accepted.push(AcceptedProfileOperation {
                        operation_id,
                        revision: profile.revision,
                    });
                    ProfileFrontier::Ids(vec![operation_id])
                }
                Err(ProfileFailure::Buffered(reason)) => {
                    profile_statuses.insert(operation_id, ProfileStatus::Buffered);
                    buffered.push(BufferedProfileOperation {
                        operation_id,
                        reason,
                    });
                    inherited
                }
                Err(ProfileFailure::Rejected(reason)) => {
                    profile_statuses.insert(operation_id, ProfileStatus::Rejected);
                    rejected.push(RejectedProfileOperation {
                        operation_id,
                        reason,
                    });
                    inherited
                }
            }
        } else {
            inherited
        };
        node_results.insert(operation_id, NodeResult { issue, frontier });

        if let Some(dependants) = children.get(&operation_id) {
            for dependant in dependants {
                let indegree = indegrees
                    .get_mut(dependant)
                    .expect("every graph child has an indegree");
                *indegree -= 1;
                if *indegree == 0 {
                    ready.insert(*dependant);
                }
            }
        }
    }

    for operation_id in profile_ids {
        if profile_statuses.contains_key(&operation_id) {
            continue;
        }
        let reason = match indexed[&operation_id] {
            IndexedOperation::Conflicting => ProfileRejectionReason::ConflictingOperationId,
            IndexedOperation::Unique { node, .. } if node.account_id() != account_id => {
                ProfileRejectionReason::WrongAccount
            }
            IndexedOperation::Unique { .. } => ProfileRejectionReason::CausalCycle,
        };
        rejected.push(RejectedProfileOperation {
            operation_id,
            reason,
        });
    }

    accepted.sort_by_key(|evidence| evidence.operation_id);
    buffered.sort_by_key(|evidence| evidence.operation_id);
    rejected.sort_by_key(|evidence| evidence.operation_id);
    let profile = select_profile(&accepted, &indexed);
    let banner = profile
        .as_ref()
        .and_then(|selected| profile_body(selected.operation_id, &indexed).banner.clone());
    let heads = profile_heads(&accepted, &indexed);
    let small_avatar_ref = profile.as_ref().and_then(|selected| {
        profile_body(selected.operation_id, &indexed)
            .ext
            .small_avatar_ref
    });
    let automated = profile.as_ref().is_some_and(|selected| {
        profile_body(selected.operation_id, &indexed).ext.automated == Some(true)
    });
    let commands = profile
        .as_ref()
        .and_then(|selected| profile_body(selected.operation_id, &indexed).ext.commands);
    let accepts_pokes = profile
        .as_ref()
        .and_then(|selected| {
            profile_body(selected.operation_id, &indexed)
                .ext
                .accepts_pokes
        })
        .unwrap_or(false);
    let ai_operated = profile.as_ref().is_some_and(|selected| {
        profile_body(selected.operation_id, &indexed)
            .ext
            .ai_operated
            == Some(true)
    });

    Ok(ProfileReduction {
        account_id,
        profile,
        banner,
        small_avatar_ref,
        automated,
        commands,
        accepts_pokes,
        ai_operated,
        heads,
        accepted,
        buffered,
        rejected,
    })
}

fn profile_heads(
    accepted: &[AcceptedProfileOperation],
    indexed: &BTreeMap<OperationId, IndexedOperation<'_>>,
) -> Vec<OperationId> {
    let mut heads = accepted
        .iter()
        .map(|evidence| evidence.operation_id)
        .collect::<BTreeSet<_>>();
    for evidence in accepted {
        for parent in profile_body(evidence.operation_id, indexed)
            .profile_parents
            .as_slice()
        {
            heads.remove(parent);
        }
    }
    heads.into_iter().collect()
}

fn index_operations<'a>(
    operations: impl IntoIterator<Item = &'a DecodedDomainOperation>,
    causal_nodes: impl IntoIterator<Item = &'a CausalDomainNode>,
) -> (
    BTreeMap<OperationId, IndexedOperation<'a>>,
    BTreeSet<OperationId>,
) {
    let mut indexed = BTreeMap::new();
    let mut profile_ids = BTreeSet::new();
    for node in causal_nodes {
        let operation_id = node.operation_id();
        match indexed.entry(operation_id) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(IndexedOperation::Unique {
                    node,
                    decoded: None,
                });
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if !matches!(entry.get(), IndexedOperation::Unique { node: existing, .. } if *existing == node)
                {
                    entry.insert(IndexedOperation::Conflicting);
                }
            }
        }
    }
    for operation in operations {
        let operation_id = operation.operation().unsigned.operation_id;
        if matches!(operation.body(), DecodedDomainBody::ProfileSet(_)) {
            profile_ids.insert(operation_id);
        }
        let expected_node = CausalDomainNode::from_decoded(operation);
        let matches_node = matches!(
            indexed.get(&operation_id),
            Some(IndexedOperation::Unique { node, decoded })
                if **node == expected_node
                    && decoded.is_none_or(|existing| existing == operation)
        );
        if matches_node {
            let Some(IndexedOperation::Unique { decoded, .. }) = indexed.get_mut(&operation_id)
            else {
                unreachable!("matching causal node stays unique");
            };
            *decoded = Some(operation);
        } else if let Some(entry) = indexed.get_mut(&operation_id) {
            *entry = IndexedOperation::Conflicting;
        } else {
            unreachable!("every decoded operation has a causal node");
        }
    }
    (indexed, profile_ids)
}

type Graph = (
    BTreeMap<OperationId, Node>,
    BTreeMap<OperationId, Vec<OperationId>>,
    BTreeMap<OperationId, usize>,
);

fn build_graph(
    account_id: AccountId,
    indexed: &BTreeMap<OperationId, IndexedOperation<'_>>,
    max_graph_edges: usize,
    rotation: Option<&ProfileRotation>,
) -> Result<Graph, ProfileReduceError> {
    let mut nodes = BTreeMap::new();
    let mut children: BTreeMap<OperationId, Vec<OperationId>> = BTreeMap::new();
    let mut indegrees = BTreeMap::new();
    let mut edge_count = 0;

    for (&operation_id, indexed_operation) in indexed {
        let IndexedOperation::Unique { node, decoded } = indexed_operation else {
            continue;
        };
        let mut parents = Vec::new();
        let mut issue = None;
        let mut edges = profile_relevant_edges(node, *decoded, account_id, indexed);
        if let Some(rotation) = rotation {
            if rotation.current.contains(&operation_id)
                || rotation.ignored.contains(&operation_id)
                || rotation.late.contains(&operation_id)
            {
                edges.clear();
            } else {
                edges.retain(|parent| {
                    !rotation.ignored.contains(parent) && !rotation.late.contains(parent)
                });
                if rotation.new.contains(&operation_id) {
                    edges.extend(rotation.heads.iter().copied());
                }
            }
        }
        for parent in edges {
            consume_profile_graph_edge(&mut edge_count, max_graph_edges)?;
            match indexed.get(&parent) {
                None => merge_issue(
                    &mut issue,
                    CausalIssue::Missing(MissingEvidence::Ids(vec![parent])),
                ),
                Some(IndexedOperation::Conflicting) => {
                    merge_issue(&mut issue, CausalIssue::Conflict);
                }
                Some(IndexedOperation::Unique { .. }) => {
                    parents.push(parent);
                    children.entry(parent).or_default().push(operation_id);
                }
            }
        }
        if node.account_id() != account_id {
            merge_issue(&mut issue, CausalIssue::InvalidOwner(operation_id));
        }
        indegrees.insert(operation_id, parents.len());
        nodes.insert(
            operation_id,
            Node {
                parents,
                direct_issue: issue,
            },
        );
    }
    Ok((nodes, children, indegrees))
}

fn profile_relevant_edges(
    node: &CausalDomainNode,
    decoded: Option<&DecodedDomainOperation>,
    account_id: AccountId,
    indexed: &BTreeMap<OperationId, IndexedOperation<'_>>,
) -> BTreeSet<OperationId> {
    let mut edges = BTreeSet::new();
    if let Some(previous) = node.previous_operation_id() {
        edges.insert(previous);
    }
    for parent in node.causal_parents() {
        let explicit_profile_parent = matches!(
            decoded.map(DecodedDomainOperation::body),
            Some(DecodedDomainBody::ProfileSet(profile))
                if profile.profile_parents.as_slice().contains(parent)
        );
        let relevant = match indexed.get(parent) {
            None | Some(IndexedOperation::Conflicting) => true,
            Some(IndexedOperation::Unique { node: parent, .. }) => {
                explicit_profile_parent || parent.account_id() == account_id
            }
        };
        if relevant {
            edges.insert(*parent);
        }
    }
    edges
}

fn combined_issue(node: &Node, results: &BTreeMap<OperationId, NodeResult>) -> Option<CausalIssue> {
    let mut issue = node.direct_issue.clone();
    for parent in &node.parents {
        if let Some(parent_issue) = &results[parent].issue {
            merge_issue(&mut issue, parent_issue.clone());
        }
    }
    issue
}

fn merge_issue(target: &mut Option<CausalIssue>, incoming: CausalIssue) {
    match (&mut *target, incoming) {
        (Some(CausalIssue::Conflict), _) => {}
        (target @ None, incoming) => *target = Some(incoming),
        (target @ Some(CausalIssue::Missing(_)), CausalIssue::Conflict)
        | (target @ Some(CausalIssue::InvalidOwner(_)), CausalIssue::Conflict) => {
            *target = Some(CausalIssue::Conflict);
        }
        (target @ Some(CausalIssue::Missing(_)), CausalIssue::InvalidOwner(owner)) => {
            *target = Some(CausalIssue::InvalidOwner(owner));
        }
        (Some(CausalIssue::InvalidOwner(existing)), CausalIssue::InvalidOwner(incoming)) => {
            *existing = (*existing).min(incoming);
        }
        (Some(CausalIssue::Missing(existing)), CausalIssue::Missing(incoming)) => {
            merge_missing(existing, incoming);
        }
        (Some(CausalIssue::InvalidOwner(_)), CausalIssue::Missing(_)) => {}
    }
}

fn merge_missing(target: &mut MissingEvidence, incoming: MissingEvidence) {
    let MissingEvidence::Ids(target_ids) = target else {
        return;
    };
    let MissingEvidence::Ids(incoming_ids) = incoming else {
        *target = MissingEvidence::Overflow;
        return;
    };
    for operation_id in incoming_ids {
        match target_ids.binary_search(&operation_id) {
            Ok(_) => {}
            Err(index) if target_ids.len() < MAX_TRACKED_MISSING_EVIDENCE => {
                target_ids.insert(index, operation_id);
            }
            Err(_) => {
                *target = MissingEvidence::Overflow;
                return;
            }
        }
    }
}

fn merge_parent_frontiers(
    parents: &[OperationId],
    results: &BTreeMap<OperationId, NodeResult>,
    indexed: &BTreeMap<OperationId, IndexedOperation<'_>>,
    traversal_steps: &mut usize,
    max_traversal_steps: usize,
) -> Result<ProfileFrontier, ProfileReduceError> {
    let mut heap = BinaryHeap::new();
    for (parent_index, parent) in parents.iter().enumerate() {
        match &results[parent].frontier {
            ProfileFrontier::Overflow => return Ok(ProfileFrontier::Overflow),
            ProfileFrontier::Ids(ids) => {
                if let Some(operation_id) = ids.first() {
                    heap.push((
                        profile_revision(*operation_id, indexed),
                        *operation_id,
                        parent_index,
                        0,
                    ));
                }
            }
        }
    }

    let mut merged = Vec::new();
    while let Some((_, candidate, parent_index, item_index)) = heap.pop() {
        let ProfileFrontier::Ids(parent_frontier) = &results[&parents[parent_index]].frontier
        else {
            unreachable!("overflow parent frontier returned above");
        };
        if let Some(next) = parent_frontier.get(item_index + 1) {
            heap.push((
                profile_revision(*next, indexed),
                *next,
                parent_index,
                item_index + 1,
            ));
        }
        if merged.contains(&candidate) {
            continue;
        }
        let mut dominated = false;
        for descendant in &merged {
            if is_profile_ancestor(
                candidate,
                *descendant,
                indexed,
                traversal_steps,
                max_traversal_steps,
            )? {
                dominated = true;
                break;
            }
        }
        if dominated {
            continue;
        }
        merged.push(candidate);
        if merged.len() > MAX_PROFILE_FRONTIER {
            return Ok(ProfileFrontier::Overflow);
        }
    }
    merged.sort_by_key(|operation_id| {
        (
            std::cmp::Reverse(profile_revision(*operation_id, indexed)),
            std::cmp::Reverse(*operation_id),
        )
    });
    Ok(ProfileFrontier::Ids(merged))
}

fn is_profile_ancestor(
    ancestor: OperationId,
    descendant: OperationId,
    indexed: &BTreeMap<OperationId, IndexedOperation<'_>>,
    traversal_steps: &mut usize,
    max_traversal_steps: usize,
) -> Result<bool, ProfileReduceError> {
    if ancestor == descendant {
        return Ok(true);
    }
    let ancestor_revision = profile_revision(ancestor, indexed);
    if ancestor_revision >= profile_revision(descendant, indexed) {
        return Ok(false);
    }
    let mut pending = vec![descendant];
    let mut visited = BTreeSet::new();
    while let Some(operation_id) = pending.pop() {
        consume_profile_traversal_step(traversal_steps, max_traversal_steps)?;
        if !visited.insert(operation_id) {
            continue;
        }
        let profile = profile_body(operation_id, indexed);
        for parent in profile.profile_parents.as_slice().iter().rev() {
            if *parent == ancestor {
                return Ok(true);
            }
            if matches!(indexed.get(parent),Some(IndexedOperation::Unique{decoded:Some(operation),..}) if matches!(operation.body(),DecodedDomainBody::ProfileSet(_)))
                && profile_revision(*parent, indexed) > ancestor_revision
            {
                pending.push(*parent);
            }
        }
    }
    Ok(false)
}

fn enforce_profile_input_limit(
    actual: usize,
    max_input_operations: usize,
) -> Result<(), ProfileReduceError> {
    if actual > max_input_operations {
        return Err(ProfileReduceError::InputTooLarge {
            actual,
            limit: max_input_operations,
        });
    }
    Ok(())
}

fn consume_profile_graph_edge(
    edge_count: &mut usize,
    max_graph_edges: usize,
) -> Result<(), ProfileReduceError> {
    *edge_count = edge_count.saturating_add(1);
    if *edge_count > max_graph_edges {
        return Err(ProfileReduceError::GraphWorkExceeded {
            limit: max_graph_edges,
        });
    }
    Ok(())
}

fn consume_profile_traversal_step(
    traversal_steps: &mut usize,
    max_traversal_steps: usize,
) -> Result<(), ProfileReduceError> {
    *traversal_steps = traversal_steps.saturating_add(1);
    if *traversal_steps > max_traversal_steps {
        return Err(ProfileReduceError::TraversalWorkExceeded {
            limit: max_traversal_steps,
        });
    }
    Ok(())
}

enum ProfileFailure {
    Buffered(ProfileBufferReason),
    Rejected(ProfileRejectionReason),
}

fn failure_from_issue(issue: &CausalIssue) -> ProfileFailure {
    match issue {
        CausalIssue::Missing(MissingEvidence::Ids(ids)) => {
            ProfileFailure::Buffered(ProfileBufferReason::MissingEvidence(ids.clone()))
        }
        CausalIssue::Missing(MissingEvidence::Overflow) => {
            ProfileFailure::Buffered(ProfileBufferReason::MissingEvidenceLimitExceeded {
                limit: MAX_TRACKED_MISSING_EVIDENCE,
            })
        }
        CausalIssue::InvalidOwner(operation_id) => {
            ProfileFailure::Rejected(ProfileRejectionReason::InvalidCausalOwner {
                operation_id: *operation_id,
            })
        }
        CausalIssue::Conflict => {
            ProfileFailure::Rejected(ProfileRejectionReason::ConflictingOperationId)
        }
    }
}

fn validate_profile(
    operation: &DecodedDomainOperation,
    profile: &hub_core::domain::ProfileSet,
    inherited: &ProfileFrontier,
    statuses: &BTreeMap<OperationId, ProfileStatus>,
    indexed: &BTreeMap<OperationId, IndexedOperation<'_>>,
) -> Result<(), ProfileFailure> {
    for parent in profile.profile_parents.as_slice() {
        if !operation
            .payload()
            .causal_parents
            .as_slice()
            .contains(parent)
        {
            return Err(ProfileFailure::Rejected(
                ProfileRejectionReason::ProfileParentNotOuterCausal { parent: *parent },
            ));
        }
        match statuses.get(parent) {
            Some(ProfileStatus::Accepted) => {}
            Some(ProfileStatus::Buffered) => {
                return Err(ProfileFailure::Buffered(
                    ProfileBufferReason::ProfileParentBuffered { parent: *parent },
                ));
            }
            _ => {
                return Err(ProfileFailure::Rejected(
                    ProfileRejectionReason::InvalidProfileParent { parent: *parent },
                ));
            }
        }
    }

    let ProfileFrontier::Ids(expected_frontier) = inherited else {
        return Err(ProfileFailure::Rejected(
            ProfileRejectionReason::ProfileFrontierLimitExceeded {
                limit: MAX_PROFILE_FRONTIER,
            },
        ));
    };
    let mut expected_frontier = expected_frontier.clone();
    expected_frontier.sort_unstable();
    let actual = profile.profile_parents.as_slice();
    if expected_frontier.is_empty() {
        if profile.revision != 1 || !actual.is_empty() {
            return Err(ProfileFailure::Rejected(
                ProfileRejectionReason::InvalidGenesis,
            ));
        }
        return Ok(());
    }
    if actual != expected_frontier.as_slice() {
        return Err(ProfileFailure::Rejected(
            ProfileRejectionReason::IncompleteFrontier {
                expected: expected_frontier,
                actual: actual.to_vec(),
            },
        ));
    }
    let max_revision = actual
        .iter()
        .map(|parent| profile_revision(*parent, indexed))
        .max()
        .expect("nonempty valid profile frontier has revisions");
    let expected = max_revision.checked_add(1).ok_or(ProfileFailure::Rejected(
        ProfileRejectionReason::RevisionOverflow,
    ))?;
    if profile.revision != expected {
        return Err(ProfileFailure::Rejected(
            ProfileRejectionReason::InvalidRevision {
                expected,
                actual: profile.revision,
            },
        ));
    }
    Ok(())
}

fn profile_revision(
    operation_id: OperationId,
    indexed: &BTreeMap<OperationId, IndexedOperation<'_>>,
) -> u64 {
    profile_body(operation_id, indexed).revision
}

fn profile_body<'a>(
    operation_id: OperationId,
    indexed: &'a BTreeMap<OperationId, IndexedOperation<'a>>,
) -> &'a hub_core::domain::ProfileSet {
    let IndexedOperation::Unique {
        decoded: Some(operation),
        ..
    } = indexed[&operation_id]
    else {
        unreachable!("frontiers contain only accepted unique profiles");
    };
    let DecodedDomainBody::ProfileSet(profile) = operation.body() else {
        unreachable!("frontiers contain only profile operations");
    };
    profile
}

fn select_profile(
    accepted: &[AcceptedProfileOperation],
    indexed: &BTreeMap<OperationId, IndexedOperation<'_>>,
) -> Option<ProfileView> {
    let winner = accepted
        .iter()
        .max_by_key(|evidence| (evidence.revision, evidence.operation_id))?;
    let profile = profile_body(winner.operation_id, indexed);
    Some(ProfileView {
        operation_id: winner.operation_id,
        revision: profile.revision,
        display_name: profile.display_name.clone(),
        about: profile.about.clone(),
        status: profile.status.clone(),
    })
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    #[test]
    fn profile_input_limit_accepts_boundary_and_rejects_plus_one() {
        assert_eq!(
            enforce_profile_input_limit(MAX_PROFILE_INPUT_OPERATIONS, MAX_PROFILE_INPUT_OPERATIONS,),
            Ok(())
        );
        assert_eq!(
            enforce_profile_input_limit(
                MAX_PROFILE_INPUT_OPERATIONS + 1,
                MAX_PROFILE_INPUT_OPERATIONS,
            ),
            Err(ProfileReduceError::InputTooLarge {
                actual: MAX_PROFILE_INPUT_OPERATIONS + 1,
                limit: MAX_PROFILE_INPUT_OPERATIONS,
            })
        );
    }

    #[test]
    fn profile_graph_limit_accepts_boundary_and_rejects_plus_one() {
        let mut boundary_minus_one = MAX_PROFILE_GRAPH_EDGES - 1;
        assert_eq!(
            consume_profile_graph_edge(&mut boundary_minus_one, MAX_PROFILE_GRAPH_EDGES),
            Ok(())
        );
        assert_eq!(boundary_minus_one, MAX_PROFILE_GRAPH_EDGES);

        let mut boundary = MAX_PROFILE_GRAPH_EDGES;
        assert_eq!(
            consume_profile_graph_edge(&mut boundary, MAX_PROFILE_GRAPH_EDGES),
            Err(ProfileReduceError::GraphWorkExceeded {
                limit: MAX_PROFILE_GRAPH_EDGES,
            })
        );
    }

    #[test]
    fn profile_traversal_limit_accepts_boundary_and_rejects_plus_one() {
        let mut boundary_minus_one = MAX_PROFILE_TRAVERSAL_STEPS - 1;
        assert_eq!(
            consume_profile_traversal_step(&mut boundary_minus_one, MAX_PROFILE_TRAVERSAL_STEPS,),
            Ok(())
        );
        assert_eq!(boundary_minus_one, MAX_PROFILE_TRAVERSAL_STEPS);

        let mut boundary = MAX_PROFILE_TRAVERSAL_STEPS;
        assert_eq!(
            consume_profile_traversal_step(&mut boundary, MAX_PROFILE_TRAVERSAL_STEPS),
            Err(ProfileReduceError::TraversalWorkExceeded {
                limit: MAX_PROFILE_TRAVERSAL_STEPS,
            })
        );
    }
}
