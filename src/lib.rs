//! Deterministic queries over a configured CMake target graph.
pub mod build;
pub mod cmake;
pub mod headers;
pub mod metrics;
pub mod simulation;
pub mod suggest;
pub mod symbols;
pub mod why;
use petgraph::{Direction, algo::kosaraju_scc, graphmap::DiGraphMap};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Serialize)]
pub struct Graph {
    nodes: BTreeMap<String, (String, String)>,
    edges: BTreeSet<(String, String, &'static str)>,
}

#[derive(Serialize, Debug)]
pub struct Cycle<'a> {
    pub members: Vec<&'a str>,
    pub path: Vec<&'a str>,
    pub links: usize,
}

impl Graph {
    pub fn without(&mut self, from: &str, to: &str) -> Result<(), String> {
        let n = self.edges.len();
        self.edges.retain(|(a, b, _)| a != from || b != to);
        if n == self.edges.len() {
            return Err(format!("no direct link {from} -> {to}"));
        }
        Ok(())
    }

    pub fn index(&self) -> Index<'_> {
        let mut graph = DiGraphMap::new();
        for n in self.nodes.keys() {
            graph.add_node(n.as_str());
        }
        for (a, b, _) in &self.edges {
            graph.add_edge(a.as_str(), b.as_str(), ());
        }
        Index { graph }
    }

    /// Canonical target names in deterministic order.
    pub fn target_names(&self) -> impl Iterator<Item = &str> {
        self.nodes.keys().map(String::as_str)
    }

    pub fn counts(&self) -> (usize, usize) {
        (self.nodes.len(), self.edges.len())
    }

    pub fn html(&self) -> String {
        self.html_report(None)
    }

    /// Self-contained offline HTML report, optionally enriched with the
    /// ranked removal suggestions for one selected cyclic group. Plain and
    /// enriched reports share one data generator; only the enriched report
    /// embeds a `suggest` section. The less-than escaping of embedded JSON
    /// is identical in both.
    pub fn html_report(&self, suggestions: Option<&suggest::Suggestions>) -> String {
        let mut data = serde_json::to_value(self).unwrap();
        data["cycles"] = serde_json::json!(self.index().cycles());
        if let Some(suggestions) = suggestions {
            data["suggest"] = serde_json::to_value(suggestions).unwrap();
        }
        let payload = data.to_string().replace('<', r"\u003c");
        include_str!("../report.html").replace("/*DATA*/", &payload)
    }
}

pub struct Index<'a> {
    graph: DiGraphMap<&'a str, ()>,
}

impl<'a> Index<'a> {
    fn validate(&self, name: &'a str) -> Result<(), String> {
        if self.graph.contains_node(name) {
            Ok(())
        } else {
            Err(format!("unknown target {name}"))
        }
    }

    pub fn dependencies(
        &self,
        start: &'a str,
        reverse: bool,
        transitive: bool,
    ) -> Result<BTreeSet<&'a str>, String> {
        self.validate(start)?;
        let direction = if reverse {
            Direction::Incoming
        } else {
            Direction::Outgoing
        };
        let mut seen = BTreeSet::new();
        let mut queue = VecDeque::from([start]);
        while let Some(v) = queue.pop_front() {
            for w in self.graph.neighbors_directed(v, direction) {
                if seen.insert(w) && transitive && w != start {
                    queue.push_back(w)
                }
            }
        }
        if transitive {
            seen.remove(start);
        }
        Ok(seen)
    }

    pub fn path(&self, start: &'a str, end: &'a str) -> Result<Option<Vec<&'a str>>, String> {
        self.validate(start)?;
        self.validate(end)?;
        Ok(self.search(start, end, None))
    }

    // Require at least one edge so a path to the start witnesses a cycle.
    fn search(
        &self,
        start: &'a str,
        end: &'a str,
        within: Option<&BTreeSet<&str>>,
    ) -> Option<Vec<&'a str>> {
        let mut queue = VecDeque::from([start]);
        let mut parent = BTreeMap::new();
        while let Some(v) = queue.pop_front() {
            for w in self.graph.neighbors(v) {
                if within.is_some_and(|s| !s.contains(w)) || parent.contains_key(w) {
                    continue;
                }
                parent.insert(w, v);
                if w == end {
                    let mut path = vec![w, v];
                    while path.last() != Some(&start) {
                        path.push(parent[path.last().unwrap()]);
                    }
                    path.reverse();
                    return Some(path);
                }
                queue.push_back(w);
            }
        }
        None
    }

    pub fn cycles(&self) -> Vec<Cycle<'a>> {
        let mut result = Vec::new();
        for mut members in kosaraju_scc(&self.graph) {
            members.sort_unstable();
            let root = members[0];
            if members.len() == 1 && !self.graph.contains_edge(root, root) {
                continue;
            }
            let set = members.iter().copied().collect::<BTreeSet<_>>();
            let links = members
                .iter()
                .map(|v| self.graph.neighbors(*v).filter(|w| set.contains(w)).count())
                .sum();
            let path = self
                .search(root, root, Some(&set))
                .expect("cyclic component has a closed path");
            result.push(Cycle {
                members,
                path,
                links,
            });
        }
        result.sort_by(|a, b| {
            a.members
                .len()
                .cmp(&b.members.len())
                .then(a.members.cmp(&b.members))
        });
        result
    }
}
