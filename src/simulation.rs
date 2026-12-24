//! Simulate removing one directed connection inside a cyclic group and
//! report the residual cyclic groups.
use petgraph::algo::kosaraju_scc;
use petgraph::graphmap::DiGraphMap;
use serde::Serialize;
use std::collections::BTreeSet;

use crate::Graph;

/// Owned summary of one cyclic group.
#[derive(Serialize)]
pub struct GroupSummary {
    pub members: Vec<String>,
    /// Distinct internal directed connections.
    pub links: usize,
}

/// Result of simulating the removal of one directed connection inside a
/// cyclic group. A single internal removal can split a group but never
/// merges separate groups, and nodes outside the original group are
/// unaffected.
#[derive(Serialize)]
pub struct Simulation {
    pub from: String,
    pub to: String,
    /// Every declared scope of the removed connection, sorted.
    pub removed_scopes: Vec<String>,
    /// The original cyclic group containing the removed connection.
    pub before: GroupSummary,
    /// Residual cyclic groups restricted to the original member set,
    /// sorted by size then members. Empty when no cycle remains.
    pub after: Vec<GroupSummary>,
    pub cyclic_targets_before: usize,
    pub cyclic_targets_after: usize,
    /// Largest residual cyclic group size, zero when no cycle remains.
    pub largest_remaining_cyclic_size: usize,
    /// Total distinct internal connections across the residual groups.
    pub remaining_cyclic_links: usize,
}

/// Distinct internal directed connections inside `members`.
pub(crate) fn internal_links(graph: &DiGraphMap<&str, ()>, members: &[&str]) -> usize {
    let set: BTreeSet<&str> = members.iter().copied().collect();
    members
        .iter()
        .map(|v| graph.neighbors(v).filter(|w| set.contains(w)).count())
        .sum()
}

/// Residual cyclic groups after removing the internal connection
/// `from` -> `to`, restricted to `members`, sorted by size then members.
/// The caller validates that the pair belongs to the group; nodes are
/// inserted first so isolated members stay present.
pub(crate) fn residual_groups(
    graph: &DiGraphMap<&str, ()>,
    members: &[&str],
    from: &str,
    to: &str,
) -> Vec<GroupSummary> {
    let mut local = DiGraphMap::new();
    for &node in members {
        local.add_node(node);
    }
    let set: BTreeSet<&str> = members.iter().copied().collect();
    for &node in members {
        for neighbor in graph.neighbors(node) {
            if set.contains(neighbor) && (node, neighbor) != (from, to) {
                local.add_edge(node, neighbor, ());
            }
        }
    }
    let mut after: Vec<GroupSummary> = kosaraju_scc(&local)
        .into_iter()
        .map(|mut group| {
            group.sort_unstable();
            let links = internal_links(&local, &group);
            (group, links)
        })
        // Same singleton self-link rule as Index::cycles().
        .filter(|(group, _)| group.len() > 1 || local.contains_edge(group[0], group[0]))
        .map(|(group, links)| GroupSummary {
            members: group.into_iter().map(str::to_owned).collect(),
            links,
        })
        .collect();
    after.sort_by(|a, b| {
        a.members
            .len()
            .cmp(&b.members.len())
            .then(a.members.cmp(&b.members))
    });
    after
}

/// Simulate removing the directed connection `from` -> `to`.
///
/// The pair must exist and belong to a cyclic group. Only the affected
/// group is recomputed: all its nodes are inserted first, then every
/// internal connection except the removed direction, reusing the same
/// singleton self-link rule as `Index::cycles`.
pub fn simulate(graph: &Graph, from: &str, to: &str) -> Result<Simulation, String> {
    let index = graph.index();
    index.validate(from)?;
    index.validate(to)?;
    let removed_scopes: Vec<String> = graph
        .edges
        .iter()
        .filter(|(a, b, _)| a == from && b == to)
        .map(|(_, _, scope)| scope.to_string())
        .collect();
    if removed_scopes.is_empty() {
        return Err(format!(
            "no direct link {from} -> {to}; general removals remain available through --without FROM TO"
        ));
    }
    let mut members = kosaraju_scc(&index.graph)
        .into_iter()
        .find(|m| m.contains(&from))
        .expect("validated target has a component");
    members.sort_unstable();
    let cyclic = members.len() > 1 || index.graph.contains_edge(from, from);
    if !cyclic || !members.contains(&to) {
        return Err(format!(
            "{from} -> {to} does not belong to a cyclic group; general removals remain available through --without FROM TO"
        ));
    }
    let before_links = internal_links(&index.graph, &members);
    let after = residual_groups(&index.graph, &members, from, to);
    let cyclic_targets_after = after.iter().map(|g| g.members.len()).sum();
    let largest_remaining_cyclic_size = after.iter().map(|g| g.members.len()).max().unwrap_or(0);
    let remaining_cyclic_links = after.iter().map(|g| g.links).sum();
    Ok(Simulation {
        from: from.to_owned(),
        to: to.to_owned(),
        removed_scopes,
        before: GroupSummary {
            members: members.iter().map(|s| s.to_string()).collect(),
            links: before_links,
        },
        cyclic_targets_before: members.len(),
        after,
        cyclic_targets_after,
        largest_remaining_cyclic_size,
        remaining_cyclic_links,
    })
}
