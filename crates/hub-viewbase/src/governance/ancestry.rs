//! Shared governance ancestry implementation.

use super::*;

pub(super) fn generation_roots<F: Family>(
    candidates: &[(GovernanceOpId, F::Authorization)],
    reachability: &mut Reachability<'_, '_, F>,
) -> Result<Vec<(GovernanceOpId, F::Authorization)>, GovernanceReduceError> {
    let ids = candidates.iter().map(|(id, _)| *id).collect::<Vec<_>>();
    let roots = reachability.roots(&ids)?;
    Ok(candidates
        .iter()
        .filter(|(id, _)| roots.contains(id))
        .cloned()
        .collect())
}

struct AncestorQuery {
    candidates: BTreeSet<GovernanceOpId>,
    /// The lowest logical height among the candidates. An ancestor sits strictly below its
    /// descendant, so a node below this height neither is a candidate nor descends from one:
    /// the walk stops there instead of running down to the account's first operation.
    min_height: u64,
    memo: BTreeMap<GovernanceOpId, bool>,
}

pub(super) struct Reachability<'nodes, 'operation, F: Family = Current> {
    pub(super) nodes: &'nodes BTreeMap<GovernanceOpId, Node<'operation, F>>,
    query_ids: BTreeMap<Vec<GovernanceOpId>, usize>,
    queries: Vec<AncestorQuery>,
    all_memo: BTreeMap<(GovernanceOpId, Vec<GovernanceOpId>), bool>,
    pub(super) steps: usize,
    pub(super) max_steps: usize,
}

impl<'nodes, 'operation, F: Family> Reachability<'nodes, 'operation, F> {
    pub(super) fn new(
        nodes: &'nodes BTreeMap<GovernanceOpId, Node<'operation, F>>,
        max_steps: usize,
    ) -> Self {
        Self {
            nodes,
            query_ids: BTreeMap::new(),
            queries: Vec::new(),
            all_memo: BTreeMap::new(),
            steps: 0,
            max_steps,
        }
    }

    pub(super) fn is_ancestor(
        &mut self,
        ancestor: GovernanceOpId,
        descendant: GovernanceOpId,
    ) -> Result<bool, GovernanceReduceError> {
        if node(self.nodes, &ancestor)?.body().logical_height
            >= node(self.nodes, &descendant)?.body().logical_height
        {
            return Ok(false);
        }
        let query = self.query(vec![ancestor])?;
        self.has_ancestor_matching_query(descendant, query)
    }

    fn query(
        &mut self,
        mut candidates: Vec<GovernanceOpId>,
    ) -> Result<usize, GovernanceReduceError> {
        candidates.sort_unstable();
        candidates.dedup();
        if let Some(index) = self.query_ids.get(&candidates) {
            return Ok(*index);
        }
        let mut min_height = u64::MAX;
        for candidate in &candidates {
            min_height = min_height.min(node(self.nodes, candidate)?.body().logical_height);
        }
        let index = self.queries.len();
        self.queries.push(AncestorQuery {
            candidates: candidates.iter().copied().collect(),
            min_height,
            memo: BTreeMap::new(),
        });
        self.query_ids.insert(candidates, index);
        Ok(index)
    }

    fn has_ancestor_matching_query(
        &mut self,
        descendant: GovernanceOpId,
        query: usize,
    ) -> Result<bool, GovernanceReduceError> {
        let AncestorQuery {
            candidates,
            min_height,
            memo,
        } = &mut self.queries[query];
        let min_height = *min_height;
        if memo.contains_key(&descendant) {
            return Ok(memo.get(&descendant) == Some(&true));
        }
        consume_ancestry_step(&mut self.steps, self.max_steps)?;
        let mut pending = vec![descendant];
        while let Some(id) = pending.last().copied() {
            let parents = node(self.nodes, &id)?.body().parents.as_slice();
            if parents
                .iter()
                .any(|parent| candidates.contains(parent) || memo.get(parent) == Some(&true))
            {
                memo.insert(id, true);
                pending.pop();
            } else if let Some(parent) = parents
                .iter()
                .rev()
                .find(|parent| !memo.contains_key(parent))
            {
                // Root-only causal projections omit activation nodes from the
                // reducer input, but those nodes still connect root ancestors.
                consume_ancestry_step(&mut self.steps, self.max_steps)?;
                if node(self.nodes, parent)?.body().logical_height < min_height {
                    memo.insert(*parent, false);
                } else {
                    pending.push(*parent);
                }
            } else {
                memo.insert(id, false);
                pending.pop();
            }
        }
        Ok(memo.get(&descendant) == Some(&true))
    }

    /// The candidates none of the other candidates is an ancestor of.
    pub(super) fn roots(
        &mut self,
        candidates: &[GovernanceOpId],
    ) -> Result<Vec<GovernanceOpId>, GovernanceReduceError> {
        if candidates.len() <= 1 {
            // A lone candidate is a root: nothing else is there to precede it.
            return Ok(candidates.to_vec());
        }
        let query = self.query(candidates.to_vec())?;
        let mut roots = Vec::new();
        for candidate in candidates {
            if !self.has_ancestor_matching_query(*candidate, query)? {
                roots.push(*candidate);
            }
        }
        Ok(roots)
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
        let key = (descendant, required.iter().copied().collect());
        if let Some(found) = self.all_memo.get(&key) {
            return Ok(*found);
        }
        let mut found = BTreeSet::new();
        let mut pending = vec![descendant];
        let mut visited = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            consume_ancestry_step(&mut self.steps, self.max_steps)?;
            for parent in node(self.nodes, &id)?.body().parents.as_slice() {
                if required.contains(parent) {
                    found.insert(*parent);
                }
                if found.len() == required.len() {
                    self.all_memo.insert(key, true);
                    return Ok(true);
                }
                pending.push(*parent);
            }
        }
        self.all_memo.insert(key, false);
        Ok(false)
    }
}
