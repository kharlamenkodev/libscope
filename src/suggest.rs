//! Rank candidate link removals inside the cyclic group containing a
//! named target. Every distinct internal directed pair is evaluated
//! independently against the unmodified group; ranking is purely
//! structural and never advertises a candidate as safe to remove.
use petgraph::algo::kosaraju_scc;
use petgraph::graphmap::DiGraphMap;
use serde::Serialize;
use std::cmp::{Ordering, Reverse};

use crate::Graph;
use crate::build::{BuildSelection, Gap};
use crate::headers::{self, HeaderEvidence, Ownership};
use crate::simulation::{GroupSummary, internal_links, residual_groups};
use crate::symbols::{self, SymbolEvidence};
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::path::Path;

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
    /// Observed evidence for this pair, joined after ranking so evidence
    /// can never influence the structural order.
    pub evidence: RowEvidence,
}

/// Per-source evidence summary attached to one ranked row.
///
/// A source the caller did not request serializes as null, which is
/// distinct from a requested source that observed zero tuples.
#[derive(Serialize)]
pub struct RowEvidence {
    /// Binary symbol observations for the (from, to) pair, or null when no
    /// build was requested or binary evidence is unavailable.
    pub symbols: Option<SourceEvidence>,
    /// Header prerequisite observations for the pair, or null when no
    /// dependency file directory was requested.
    pub headers: Option<SourceEvidence>,
    /// Effort is never derived from structural scores or evidence counts;
    /// it stays null unless an independent measurement exists.
    pub estimated_effort: Option<u64>,
}

/// Compact counts, coverage and gaps for one evidence source and pair.
#[derive(Serialize)]
pub struct SourceEvidence {
    /// Unique observation tuples for this pair: (artifact, member, raw
    /// symbol) for symbols, (translation unit, header) for headers. Null
    /// when the source was collected but the pair total is unknown.
    pub observed: Option<usize>,
    /// `complete` or `partial`; a requested-but-unavailable source is null
    /// on the row instead.
    pub coverage: &'static str,
    /// True when coverage is partial, so `observed` is an explicit lower
    /// bound rather than a proof of absence.
    pub lower_bound: bool,
    /// Observations whose provider ownership stayed ambiguous.
    pub ambiguous: usize,
    /// Observations with no candidate provider (symbols) or owned by no
    /// selected target (headers).
    pub unresolved: usize,
    /// Per-source evidence gaps, sorted and deduplicated.
    pub gaps: Vec<Gap>,
}

fn empty_evidence() -> RowEvidence {
    RowEvidence {
        symbols: None,
        headers: None,
        estimated_effort: None,
    }
}

/// Total ranking key shared by the final row sort and the bounded retain
/// during scoring: descending freed, descending shrink, ascending from,
/// then ascending to. Because (from, to) pairs are distinct, the key is a
/// total order: the best K rows of a scored prefix are a unique set.
fn rank_key(row: &Candidate) -> (Reverse<usize>, Reverse<usize>, &str, &str) {
    (
        Reverse(row.freed),
        Reverse(row.shrink),
        row.from.as_str(),
        row.to.as_str(),
    )
}

/// Heap wrapper ordering candidates so a max-heap pops the *worst* ranked
/// row: the greatest element under [`rank_key`]. Pushing every scored
/// candidate into a heap capped at the result limit and popping on
/// overflow retains exactly the best K rows of the full ranking, so
/// scored-row memory stays bounded by the output budget.
struct WorstFirst(Candidate);

impl PartialEq for WorstFirst {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for WorstFirst {}
impl PartialOrd for WorstFirst {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for WorstFirst {
    fn cmp(&self, other: &Self) -> Ordering {
        rank_key(&self.0).cmp(&rank_key(&other.0))
    }
}

/// One pair in canonical selection order, as evaluated before ranking.
#[derive(Serialize)]
pub struct SelectionPair {
    pub from: String,
    pub to: String,
}

/// Independent work and output budgets for one `suggest` invocation.
///
/// `max_evaluations` bounds how many candidate pairs are scored (the
/// canonical prefix of the group's internal pairs); `limit` bounds how
/// many ranked rows are returned after scoring and sorting. Omitting
/// either leaves that side unlimited.
#[derive(Default, Clone, Copy)]
pub struct Limits {
    pub max_evaluations: Option<usize>,
    pub limit: Option<usize>,
}

/// Ranked suggestions for the cyclic group containing the target.
#[derive(Serialize)]
pub struct Suggestions {
    pub target: String,
    /// The group containing the target (sorted members and distinct
    /// internal connections).
    pub group: GroupSummary,
    pub cyclic_targets_before: usize,
    /// Number of ranked rows returned (rows.len()).
    pub total: usize,
    /// Distinct internal directed pairs of the selected group, before
    /// any budget is applied.
    pub total_candidates: usize,
    /// Pairs actually scored: the canonical prefix bounded by
    /// max_evaluations.
    pub evaluated: usize,
    /// Rows retained after the result limit.
    pub returned: usize,
    /// True when max_evaluations stopped scoring before every pair.
    pub evaluation_truncated: bool,
    /// True when the result limit dropped rows after sorting.
    pub output_truncated: bool,
    /// The returned rows' pairs in canonical (from, to) selection order,
    /// separate from the benefit ranking of rows. Its length always equals
    /// `returned`, so the response size is bounded by the result limit.
    pub selection_order: Vec<SelectionPair>,
    /// Ordered by descending freed, descending shrink, ascending from,
    /// then ascending to. Candidates with no structural improvement are
    /// kept so the caller sees every available choice. Truncated to the
    /// result limit when one is given.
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
            evidence: empty_evidence(),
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
    suggest_limited(graph, target, None)
}

/// Rank candidate removals like [`suggest`], bounded by independent work
/// and output budgets. At most `limits.max_evaluations` pairs of the
/// canonical prefix are scored — selection stops before the next pair is
/// evaluated even when the result limit is tiny — and at most
/// `limits.limit` ranked rows are returned. Both are reported, with
/// truncation flags, so a partial ranking can never be mistaken for an
/// exhaustive one. Scored rows are retained with a bounded heap of the
/// result-limit size during evaluation, so memory stays bounded by the
/// output budget rather than the evaluation budget.
pub fn suggest_limited(
    graph: &Graph,
    target: &str,
    limits: Option<&Limits>,
) -> Result<Suggestions, String> {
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
    let total_candidates = candidates.total_pairs();
    let max_evaluations = limits
        .and_then(|limits| limits.max_evaluations)
        .unwrap_or(total_candidates);
    let evaluated = total_candidates.min(max_evaluations);
    let limit = limits.and_then(|limits| limits.limit).unwrap_or(evaluated);
    let returned = evaluated.min(limit);
    // Canonical selection position of every evaluated pair, used to
    // re-sort the retained rows into selection order after ranking.
    let position: BTreeMap<(&str, &str), usize> = candidates.pairs[..evaluated]
        .iter()
        .enumerate()
        .map(|(index, pair)| (*pair, index))
        .collect();
    // Retain only the best `returned` scored rows during evaluation, so
    // memory stays bounded by the result limit instead of the evaluation
    // budget. The ranking key is a total order (from, to pairs are
    // distinct), so the retained set is exactly the top-K of the full
    // ranking, ties included.
    let mut best: BinaryHeap<WorstFirst> = BinaryHeap::new();
    for candidate in candidates.by_ref().take(evaluated) {
        best.push(WorstFirst(candidate));
        if best.len() > returned {
            best.pop();
        }
    }
    let mut rows: Vec<Candidate> = best.into_iter().map(|entry| entry.0).collect();
    rows.sort_by(|a, b| rank_key(a).cmp(&rank_key(b)));
    debug_assert_eq!(rows.len(), returned);
    // Selection order covers only the returned rows, so the response size
    // stays bounded by the result limit; the evaluated-prefix length
    // remains reported via `evaluated` and `evaluation_truncated`.
    let mut selection_rows: Vec<&Candidate> = rows.iter().collect();
    selection_rows.sort_by_key(|row| position[&(row.from.as_str(), row.to.as_str())]);
    let selection_order: Vec<SelectionPair> = selection_rows
        .into_iter()
        .map(|row| SelectionPair {
            from: row.from.clone(),
            to: row.to.clone(),
        })
        .collect();
    Ok(Suggestions {
        target: target.to_owned(),
        group,
        cyclic_targets_before,
        total: rows.len(),
        total_candidates,
        evaluated,
        returned,
        evaluation_truncated: evaluated < total_candidates,
        output_truncated: returned < evaluated,
        selection_order,
        rows,
    })
}

/// Rank candidates exactly like [`suggest_limited`], then join observed
/// evidence per (from, to) row of the returned subset only, so evidence
/// collection honours the output budget. Each requested source is collected once per
/// invocation: binary scans run once per distinct referring target and
/// header prerequisites once for the whole group. Ranking is finished
/// before the join, so evidence can never change the order or the scores.
///
/// Without a build selection the rows carry null evidence, identical to
/// [`suggest`]. A requested source that fails hard (for example an
/// unreadable build directory) is an error, just like in `why`.
pub fn suggest_with_evidence(
    graph: &Graph,
    target: &str,
    selection: Option<&BuildSelection>,
    depfiles: Option<&Path>,
    limits: Option<&Limits>,
) -> Result<Suggestions, String> {
    let mut result = suggest_limited(graph, target, limits)?;
    let Some(selection) = selection else {
        return Ok(result);
    };
    // Collect each requested source once per invocation.
    let mut symbol_evidence: BTreeMap<String, SymbolEvidence> = BTreeMap::new();
    let referring: BTreeSet<String> = result.rows.iter().map(|row| row.from.clone()).collect();
    for from in &referring {
        symbol_evidence.insert(
            from.clone(),
            symbols::collect(graph, selection, from, None)
                .map_err(|e| format!("symbol evidence unavailable: {e}"))?,
        );
    }
    let header_evidence = depfiles
        .map(|dir| headers::collect(graph, selection, dir, None, None))
        .transpose()
        .map_err(|e| format!("header evidence unavailable: {e}"))?;
    for row in &mut result.rows {
        let symbols = symbol_evidence
            .get(&row.from)
            .map(|evidence| summarize_symbols(evidence, &row.to));
        let headers = header_evidence
            .as_ref()
            .map(|evidence| summarize_headers(evidence, &row.from, &row.to));
        row.evidence = RowEvidence {
            symbols,
            headers,
            estimated_effort: None,
        };
    }
    Ok(result)
}

/// Count unique referring (artifact, member, raw symbol) tuples whose
/// candidates include `to`, keeping ambiguity visible per pair. References
/// with no candidate provider at all are counted as `unresolved` per
/// referring target, independently of `to`: an undefined symbol the whole
/// build cannot resolve stays uncertainty on every row of that target.
fn summarize_symbols(evidence: &SymbolEvidence, to: &str) -> SourceEvidence {
    let mut tuples = BTreeSet::new();
    let mut ambiguous = 0;
    let mut unresolved = 0;
    for reference in &evidence.references {
        if reference.resolution == "unresolved" {
            unresolved += 1;
            continue;
        }
        if !reference
            .providers
            .iter()
            .any(|provider| provider.target == to)
        {
            continue;
        }
        tuples.insert((
            reference.referring.artifact.clone(),
            reference.referring.member.clone(),
            reference.symbol.raw.clone(),
        ));
        if reference.resolution == "ambiguous" {
            ambiguous += 1;
        }
    }
    SourceEvidence {
        observed: Some(tuples.len()),
        coverage: evidence.coverage,
        lower_bound: evidence.coverage == "partial",
        ambiguous,
        unresolved,
        gaps: evidence.gaps.clone(),
    }
}

/// Count unique (translation unit, header) prerequisite tuples owned by
/// `to` and consumed by `from`; ambiguous and unknown ownership of this
/// consumer's other records stays visible as uncertainty.
fn summarize_headers(evidence: &HeaderEvidence, from: &str, to: &str) -> SourceEvidence {
    let mut tuples = BTreeSet::new();
    let mut ambiguous = 0;
    let mut unresolved = 0;
    for reference in &evidence.references {
        if reference.consumer.as_deref() != Some(from) {
            continue;
        }
        match &reference.ownership {
            Ownership::Known { provider } if provider == to => {
                tuples.insert((
                    reference.consumer_source.clone(),
                    reference.prerequisite.clone(),
                ));
            }
            Ownership::Ambiguous { .. } => ambiguous += 1,
            Ownership::Unknown => unresolved += 1,
            Ownership::Known { .. } => {}
        }
    }
    let coverage = if evidence.gaps.is_empty() {
        "complete"
    } else {
        "partial"
    };
    SourceEvidence {
        observed: Some(tuples.len()),
        coverage,
        lower_bound: coverage == "partial",
        ambiguous,
        unresolved,
        gaps: evidence.gaps.clone(),
    }
}
