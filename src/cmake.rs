//! Reader for CMake's default Graphviz dialect, not arbitrary DOT.
use crate::Graph;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};

pub fn parse(input: &str) -> Result<Graph, String> {
    let node = Regex::new(
        r#"^"([^"]+)"\s*\[\s*label\s*=\s*"((?:\\.|[^"\\])*)"\s*,\s*shape\s*=\s*"?(\w+)"#,
    )
    .unwrap();
    let edge = Regex::new(r#"^"([^"]+)"\s*->\s*"([^"]+)"(.*)"#).unwrap();
    let mut ids = BTreeMap::new();
    let mut nodes = BTreeMap::new();
    let mut raw = Vec::new();
    for (i, line) in input.lines().enumerate() {
        let line = line.trim();
        if !line.starts_with('"') {
            continue;
        }
        if let Some(c) = edge.captures(line) {
            let attrs = c[3].split("//").next().unwrap();
            let scope = if attrs.contains("dotted") {
                "PRIVATE"
            } else if attrs.contains("dashed") {
                "INTERFACE"
            } else {
                "PUBLIC"
            };
            raw.push((c[1].to_owned(), c[2].to_owned(), scope));
        } else if let Some(c) = node.captures(line) {
            let mut labels = c[2].split(r"\n");
            let name = labels.next().unwrap().to_string();
            let kind = match &c[3] {
                "egg" => "Executable",
                "octagon" => "Static",
                "doubleoctagon" => "Shared",
                "tripleoctagon" => "Module",
                "pentagon" => "Interface",
                "hexagon" => "Object",
                "septagon" => "Unknown",
                "box" => "Custom",
                other => other,
            };
            if ids.insert(c[1].to_owned(), name.clone()).is_some()
                || nodes
                    .insert(
                        name,
                        (kind.to_owned(), labels.collect::<Vec<_>>().join(" ")),
                    )
                    .is_some()
            {
                return Err(format!("duplicate target or ID on line {}", i + 1));
            }
        } else {
            return Err(format!("unsupported CMake DOT syntax on line {}", i + 1));
        }
    }
    if nodes.is_empty() {
        return Err("no targets found in input, expected CMake --graphviz output".into());
    }
    let lookup = |id: String| {
        ids.get(&id)
            .cloned()
            .ok_or_else(|| format!("unknown node ID {id}"))
    };
    let mut edges = BTreeSet::new();
    for (a, b, scope) in raw {
        edges.insert((lookup(a)?, lookup(b)?, scope));
    }
    Ok(Graph { nodes, edges })
}
