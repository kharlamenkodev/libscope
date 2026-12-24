//! Connectivity metrics over the collapsed directed index: impact of one
//! target and hotspot ranking across all targets.
use petgraph::algo::kosaraju_scc;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

use crate::Index;

#[derive(Serialize)]
pub struct Impact<'a> {
    pub target: &'a str,
    /// Sorted unique direct consumers (incoming neighbors).
    pub direct_consumers: Vec<&'a str>,
    /// Sorted unique transitive consumers, excluding the target itself.
    pub transitive_consumers: Vec<&'a str>,
    pub fan_in: usize,
    pub fan_out: usize,
    pub consumer_count: usize,
    pub scc_size: usize,
    pub is_cyclic: bool,
    /// Outgoing connections to targets inside the target's own SCC group.
    pub cyclic_outgoing_links: usize,
}

#[derive(Serialize)]
pub struct Hotspot<'a> {
    pub target: &'a str,
    pub fan_in: usize,
    pub fan_out: usize,
    /// Unique fan-in plus fan-out; the documented ranking key.
    pub connectivity: usize,
    pub consumer_count: usize,
}

#[derive(Serialize)]
pub struct Hotspots<'a> {
    /// Ranked rows selected before expensive transitive traversals.
    pub hotspots: Vec<Hotspot<'a>>,
    pub returned: usize,
    pub total: usize,
}

/// Strongly connected component membership computed once per invocation.
struct SccInfo<'a> {
    /// Every component, including isolated singletons.
    members: Vec<BTreeSet<&'a str>>,
    group: BTreeMap<&'a str, usize>,
    /// Groups that form a cycle: multi-target groups and self-linked singletons.
    cyclic: BTreeSet<usize>,
}

impl<'a> SccInfo<'a> {
    fn new(index: &Index<'a>) -> Self {
        let members: Vec<BTreeSet<&'a str>> = kosaraju_scc(&index.graph)
            .into_iter()
            .map(|mut m| {
                m.sort_unstable();
                m.into_iter().collect()
            })
            .collect();
        let mut group = BTreeMap::new();
        let mut cyclic = BTreeSet::new();
        for (i, set) in members.iter().enumerate() {
            for &name in set {
                group.insert(name, i);
            }
            if set.len() > 1 || set.iter().any(|&v| index.graph.contains_edge(v, v)) {
                cyclic.insert(i);
            }
        }
        SccInfo {
            members,
            group,
            cyclic,
        }
    }

    fn scc_size(&self, name: &str) -> usize {
        self.members[self.group[name]].len()
    }

    fn is_cyclic(&self, name: &str) -> bool {
        self.cyclic.contains(&self.group[name])
    }

    fn cyclic_outgoing(&self, index: &Index<'a>, name: &'a str) -> usize {
        let g = self.group[name];
        if !self.cyclic.contains(&g) {
            return 0;
        }
        index
            .graph
            .neighbors_directed(name, petgraph::Direction::Outgoing)
            .filter(|w| self.group[*w] == g)
            .count()
    }
}

impl<'a> Index<'a> {
    /// Impact of one target: direct and transitive consumers, connectivity
    /// counts and strongly connected component facts.
    pub fn impact(&self, name: &'a str) -> Result<Impact<'a>, String> {
        self.validate(name)?;
        let sccs = SccInfo::new(self);
        let incoming = self.dependencies(name, true, false)?;
        let outgoing = self.dependencies(name, false, false)?;
        // Reverse transitive traversal, kept separate from direct fan-in so
        // cycles never double count consumers.
        let consumers = self.dependencies(name, true, true)?;
        Ok(Impact {
            target: name,
            direct_consumers: incoming.iter().copied().collect(),
            transitive_consumers: consumers.iter().copied().collect(),
            fan_in: incoming.len(),
            fan_out: outgoing.len(),
            consumer_count: consumers.len(),
            scc_size: sccs.scc_size(name),
            is_cyclic: sccs.is_cyclic(name),
            cyclic_outgoing_links: sccs.cyclic_outgoing(self, name),
        })
    }

    /// Most connected targets ranked by descending unique fan-in plus fan-out,
    /// then canonical name. Only the requested rows pay for transitive
    /// reverse traversals.
    pub fn hotspots(&self, limit: usize) -> Hotspots<'a> {
        let mut ranked: Vec<(&'a str, usize, usize)> = self
            .graph
            .nodes()
            .map(|name| {
                let fan_in = self
                    .graph
                    .neighbors_directed(name, petgraph::Direction::Incoming)
                    .count();
                let fan_out = self
                    .graph
                    .neighbors_directed(name, petgraph::Direction::Outgoing)
                    .count();
                (name, fan_in, fan_out)
            })
            .collect();
        ranked.sort_by(|a, b| (b.1 + b.2).cmp(&(a.1 + a.2)).then(a.0.cmp(b.0)));
        let total = ranked.len();
        let mut selected = Vec::new();
        for (name, fan_in, fan_out) in ranked.into_iter().take(limit) {
            // Selection happens before this expensive reverse traversal.
            let consumers = self
                .dependencies(name, true, true)
                .expect("index names are valid");
            selected.push(Hotspot {
                target: name,
                fan_in,
                fan_out,
                connectivity: fan_in + fan_out,
                consumer_count: consumers.len(),
            });
        }
        let returned = selected.len();
        Hotspots {
            hotspots: selected,
            returned,
            total,
        }
    }
}
