//! Explain the declared dependency between two canonical targets.
//!
//! The explanation uses only the CMake DOT export. It never inspects a build
//! tree, never writes files and never claims a link is safe to remove.
use crate::Graph;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Serializable explanation of the declared relationship between two targets.
#[derive(Serialize, Debug)]
pub struct Explanation {
    pub from: String,
    pub to: String,
    /// `direct`, `indirect` or `unreachable`, based on declared links only.
    pub relationship: &'static str,
    /// Declared scopes for every consecutive pair on the path.
    pub scopes: Vec<HopScopes>,
    /// Shortest declared path, or null when unreachable.
    pub path: Option<Vec<String>>,
    /// Number of declared hops, or null when unreachable.
    pub hops: Option<usize>,
}

/// Declared scopes recorded for one hop of the path.
#[derive(Serialize, Debug)]
pub struct HopScopes {
    pub from: String,
    pub to: String,
    pub scopes: Vec<&'static str>,
}

impl Graph {
    /// Explain the declared relationship from `from` to `to`.
    pub fn explain(&self, from: &str, to: &str) -> Result<Explanation, String> {
        let path: Option<Vec<String>> = self
            .index()
            .path(from, to)?
            .map(|path| path.into_iter().map(str::to_owned).collect());
        let relationship = match path.as_deref() {
            None => "unreachable",
            Some([_, _]) => "direct",
            Some(_) => "indirect",
        };
        let hops = path.as_ref().map(|path| path.len() - 1);
        let scopes = match &path {
            Some(path) => self.hop_scopes(path),
            None => Vec::new(),
        };
        Ok(Explanation {
            from: from.to_owned(),
            to: to.to_owned(),
            relationship,
            scopes,
            path,
            hops,
        })
    }

    /// Collect all scopes for the consecutive pairs of `path` in one pass
    /// over the scoped links.
    fn hop_scopes(&self, path: &[String]) -> Vec<HopScopes> {
        let pairs: BTreeSet<(&str, &str)> = path
            .iter()
            .zip(path[1..].iter())
            .map(|(from, to)| (from.as_str(), to.as_str()))
            .collect();
        let mut by_pair: BTreeMap<(&str, &str), Vec<&'static str>> = BTreeMap::new();
        for (from, to, scope) in &self.edges {
            let pair = (from.as_str(), to.as_str());
            if pairs.contains(&pair) {
                by_pair.entry(pair).or_default().push(scope);
            }
        }
        path.iter()
            .zip(path[1..].iter())
            .map(|(from, to)| HopScopes {
                from: from.clone(),
                to: to.clone(),
                scopes: by_pair
                    .get(&(from.as_str(), to.as_str()))
                    .cloned()
                    .unwrap_or_default(),
            })
            .collect()
    }
}
