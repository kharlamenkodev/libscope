//! Explain the declared dependency between two canonical targets.
//!
//! The relationship and scopes come only from the CMake DOT export. When a
//! build selection is supplied, binary symbol observations are attached as
//! separate evidence measured on that selected build; they never modify the
//! declared path and never claim a candidate provider was selected by the
//! final linker.
use crate::Graph;
use crate::build::BuildSelection;
use crate::symbols;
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
    /// Member-level binary observations measured on the selected build.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbols: Option<symbols::SymbolEvidence>,
    /// Header prerequisite observations from compiler dependency files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<crate::headers::HeaderEvidence>,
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
        self.explain_with_build(from, to, None, None)
    }

    /// Explain the declared relationship and optionally attach binary symbol
    /// observations from an existing selected build and header prerequisite
    /// observations from a directory of compiler dependency files.
    pub fn explain_with_build(
        &self,
        from: &str,
        to: &str,
        selection: Option<&BuildSelection>,
        depfiles: Option<&std::path::Path>,
    ) -> Result<Explanation, String> {
        if depfiles.is_some() && selection.is_none() {
            return Err("header evidence requires --build-dir".to_owned());
        }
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
        let symbols = selection
            .map(|selection| symbols::collect(self, selection, from, Some(to)))
            .transpose()?;
        let headers = match (selection, depfiles) {
            (Some(selection), Some(dir)) => Some(crate::headers::collect(
                self,
                selection,
                dir,
                Some(from),
                Some(to),
            )?),
            _ => None,
        };
        Ok(Explanation {
            from: from.to_owned(),
            to: to.to_owned(),
            relationship,
            scopes,
            path,
            hops,
            symbols,
            headers,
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
