//! Rank candidate link removals inside the cyclic group containing a
//! named target. Every distinct internal directed pair is evaluated
//! independently against the unmodified group; ranking is purely
//! structural and never advertises a candidate as safe to remove.
use std::cmp::Reverse;
use std::collections::BTreeSet;

use petgraph::algo::kosaraju_scc;
use petgraph::graphmap::DiGraphMap;
use serde::Serialize;

use crate::Graph;
use crate::simulation::{GroupSummary, internal_links, residual_groups};

/// One evaluated removal candidate with compact before/after counts.
#[derive(Serialize)]
pub struct Candidate {
    pub from: String,
    pub to: String,
    /// Every declared scope of the removed connection, sorted.
    pub removed_scopes: Vec<String>,
    /// Reduction in cyclic targets: before minus after.
    pub freed: usize,
    /// Reduction in the largest cyclic group size: before minus the
    /// largest residual cyclic group (zero when no cycle remains).
    pub shrink: usize,
    pub cyclic_targets_before: usize,
    pub cyclic_targets_after: usize,
    /// Largest residual cyclic group size, zero when no cycle remains.
    pub largest_remaining_cyclic_size: usize,
}

/// Ranked suggestions for the cyclic group containing the target.
#[derive(Serialize)]
pub struct Suggestions {
    pub target: String,
    /// The group containing the target (sorted members and distinct
    /// internal connections).
    pub group: GroupSummary,
    pub cyclic_targets_before: usize,
    /// Number of candidates evaluated and returned.
    pub total: usize,
    /// Ordered by descending freed, descending shrink, ascending from,
    /// then ascending to. Candidates with no structural improvement are
    /// kept so the caller sees every available choice.
    pub rows: Vec<Candidate>,
}

/// Lazily evaluated candidates for the group containing `target`.
///
/// Pairs are enumerated once in canonical (from, to) order and each one is
/// evaluated independently against the unmodified prepared group, so a
/// caller can stop after `limit` evaluations without wasted work and no
/// copy of the whole graph is retained per candidate.
pub struct Candidates<'a> {
    graph: &'a Graph,
    graphmap: DiGraphMap<&'a str, ()>,
    members: Vec<&'a str>,
    cyclic: bool,
    pairs: Vec<(&'a str, &'a str)>,
    next: usize,
}

impl<'a> Candidates<'a> {
    /// Sorted members of the selected group.
    pub fn members(&self) -> &[&'a str] {
        &self.members
    }

    /// Whether the selected group is cyclic; drives the before-count.
    pub fn is_cyclic(&self) -> bool {
        self.cyclic
    }

    /// Number of internal directed pairs that will be evaluated.
    pub fn total_pairs(&self) -> usize {
        self.pairs.len()
    }

    /// Distinct internal directed connections inside the group.
    pub fn internal_links(&self) -> usize {
        internal_links(&self.graphmap, &self.members)
    }
}

impl<'a> Iterator for Candidates<'a> {
    type Item = Candidate;

    fn next(&mut self) -> Option<Candidate> {
        let (from, to) = *self.pairs.get(self.next)?;
        self.next += 1;
        let before = self.members.len();
        let after = residual_groups(&self.graphmap, &self.members, from, to);
        let cyclic_targets_after = after.iter().map(|g| g.members.len()).sum();
        let largest_remaining_cyclic_size =
            after.iter().map(|g| g.members.len()).max().unwrap_or(0);
        let removed_scopes: Vec<String> = self
            .graph
            .edges
            .iter()
            .filter(|(a, b, _)| a == from && b == to)
            .map(|(_, _, scope)| scope.to_string())
            .collect();
        Some(Candidate {
            from: from.to_owned(),
            to: to.to_owned(),
            removed_scopes,
            freed: before - cyclic_targets_after,
            shrink: before - largest_remaining_cyclic_size,
            cyclic_targets_before: before,
            cyclic_targets_after,
            largest_remaining_cyclic_size,
        })
    }
}

/// Prepare evaluation of every internal directed pair in the cyclic group
/// containing `target`. An unknown target is an error; a known acyclic
/// target yields an empty iterator.
pub fn candidates<'a>(graph: &'a Graph, target: &'a str) -> Result<Candidates<'a>, String> {
    let index = graph.index();
    index.validate(target)?;
    let mut members = kosaraju_scc(&index.graph)
        .into_iter()
        .find(|m| m.contains(&target))
        .expect("validated target has a component");
    members.sort_unstable();
    let cyclic = members.len() > 1 || index.graph.contains_edge(target, target);
    let mut pairs = Vec::new();
    if cyclic {
        let set: BTreeSet<&str> = members.iter().copied().collect();
        for &node in &members {
            let mut outgoing: Vec<&str> = index
                .graph
                .neighbors(node)
                .filter(|w| set.contains(w))
                .collect();
            outgoing.sort_unstable();
            pairs.extend(outgoing.into_iter().map(|w| (node, w)));
        }
    }
    Ok(Candidates {
        graph,
        graphmap: index.graph,
        members,
        cyclic,
        pairs,
        next: 0,
    })
}

/// Evaluate every internal directed pair of the group containing `target`
/// and return them sorted by descending cyclic-target reduction,
/// descending largest-group reduction, ascending from, then ascending to.
pub fn suggest(graph: &Graph, target: &str) -> Result<Suggestions, String> {
    let mut candidates = candidates(graph, target)?;
    let group = GroupSummary {
        members: candidates.members().iter().map(|s| s.to_string()).collect(),
        links: candidates.internal_links(),
    };
    let cyclic_targets_before = if candidates.is_cyclic() {
        group.members.len()
    } else {
        0
    };
    let mut rows: Vec<Candidate> = candidates.by_ref().collect();
    rows.sort_by(|a, b| {
        (Reverse(a.freed), Reverse(a.shrink), &a.from, &a.to).cmp(&(
            Reverse(b.freed),
            Reverse(b.shrink),
            &b.from,
            &b.to,
        ))
    });
    let total = rows.len();
    Ok(Suggestions {
        target: target.to_owned(),
        group,
        cyclic_targets_before,
        total,
        rows,
    })
}
