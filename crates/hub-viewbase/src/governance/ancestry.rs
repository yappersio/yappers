//! Shared governance ancestry implementation.

use super::*;

pub(super) fn generation_roots<F: Family>(
    candidates: &[(GovernanceOpId, F::Authorization)],
    reachability: &mut Reachability<'_, '_, F>,
) -> Result<Vec<(GovernanceOpId, F::Authorization)>, GovernanceReduceError> {
    let candidate_ids: BTreeSet<_> = candidates.iter().map(|(id, _)| *id).collect();
    let mut roots = Vec::new();
    for candidate in candidates {
        if !reachability.has_any_ancestor_in(candidate.0, &candidate_ids)? {
            roots.push(candidate.clone());
        }
    }
    Ok(roots)
}

pub(super) struct Reachability<'nodes, 'operation, F: Family = Current> {
    pub(super) nodes: &'nodes BTreeMap<GovernanceOpId, Node<'operation, F>>,
    pub(super) accepted: &'nodes BTreeSet<GovernanceOpId>,
    pub(super) steps: usize,
    pub(super) max_steps: usize,
}

impl<'nodes, 'operation, F: Family> Reachability<'nodes, 'operation, F> {
    pub(super) fn new(
        nodes: &'nodes BTreeMap<GovernanceOpId, Node<'operation, F>>,
        accepted: &'nodes BTreeSet<GovernanceOpId>,
        max_steps: usize,
    ) -> Self {
        Self {
            nodes,
            accepted,
            steps: 0,
            max_steps,
        }
    }

    pub(super) fn is_ancestor(
        &mut self,
        ancestor: GovernanceOpId,
        descendant: GovernanceOpId,
    ) -> Result<bool, GovernanceReduceError> {
        if ancestor == descendant {
            return Ok(false);
        }
        self.walk_ancestors(descendant, |parent| parent == ancestor)
    }

    pub(super) fn has_any_ancestor_in(
        &mut self,
        descendant: GovernanceOpId,
        candidates: &BTreeSet<GovernanceOpId>,
    ) -> Result<bool, GovernanceReduceError> {
        self.walk_ancestors(descendant, |parent| candidates.contains(&parent))
    }

    pub(super) fn contains_all_ancestors(
        &mut self,
        descendant: GovernanceOpId,
        required: &[GovernanceOpId],
    ) -> Result<bool, GovernanceReduceError> {
        if required.is_empty() {
            return Ok(true);
        }
        let required: BTreeSet<_> = required.iter().copied().collect();
        let mut found = BTreeSet::new();
        self.walk_ancestors(descendant, |parent| {
            if required.contains(&parent) {
                found.insert(parent);
            }
            found.len() == required.len()
        })?;
        Ok(found.len() == required.len())
    }

    fn walk_ancestors(
        &mut self,
        descendant: GovernanceOpId,
        mut visit: impl FnMut(GovernanceOpId) -> bool,
    ) -> Result<bool, GovernanceReduceError> {
        let mut pending = vec![descendant];
        let mut visited = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            consume_ancestry_step(&mut self.steps, self.max_steps)?;
            for parent in node(self.nodes, &id)?.body().parents.as_slice() {
                if visit(*parent) {
                    return Ok(true);
                }
                if self.accepted.contains(parent) {
                    pending.push(*parent);
                }
            }
        }
        Ok(false)
    }
}
