//! Header prerequisites collected from compiler dependency files.
//!
//! A compiler dependency file lists the prerequisites of one compile rule;
//! it never establishes which include was direct. This module supports the
//! documented GCC/Clang Make-style subset produced by `-MD`/`-MMD`: one or
//! more `targets: prerequisites` lines, backslash-newline continuations and
//! backslash-escaped spaces and backslashes. No make or compiler is ever
//! executed; only files under the caller-supplied directory are read.
//!
//! Header ownership is derived only from explicit per-target source metadata
//! in the selected CMake File API codemodel. A prerequisite owned by no
//! target stays `unknown`; a prerequisite owned by several targets keeps all
//! candidates as `ambiguous`. Ambiguous and unknown pairs are never counted
//! as confirmed and are never attributed to one provider by accident.
use crate::Graph;
use crate::build::{BuildSelection, Gap, load_selection};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Header observations collected for one `why` or `doctor` query.
#[derive(Serialize, Debug)]
pub struct HeaderEvidence {
    /// This evidence comes from compiler dependency files, not from DOT links.
    pub provenance: &'static str,
    pub configuration: String,
    /// Dependency files that were read, in deterministic order.
    pub depfiles: Vec<PathBuf>,
    pub counts: HeaderCounts,
    /// One record per (consumer translation unit, prerequisite) pair.
    pub references: Vec<HeaderReference>,
    /// Sorted, deduplicated evidence gaps such as missing directories,
    /// malformed files or unresolved source roots.
    pub gaps: Vec<Gap>,
}

/// Compact, reference-free summary attached to `doctor` output.
#[derive(Serialize, Debug)]
pub struct HeaderSummary {
    /// False when no `--depfiles` directory was requested.
    pub requested: bool,
    pub counts: HeaderCounts,
    pub gaps: Vec<Gap>,
}

#[derive(Serialize, Debug, Default)]
pub struct HeaderCounts {
    pub depfiles: usize,
    /// Deduplicated (consumer source, prerequisite) records.
    pub prerequisites: usize,
    /// Distinct (consumer target, provider target) pairs with known ownership.
    pub confirmed_pairs: usize,
    /// Records whose prerequisite is owned by several targets.
    pub ambiguous_references: usize,
    /// Records whose prerequisite is owned by no selected target.
    pub unknown_references: usize,
}

/// One prerequisite of one translation unit.
#[derive(Serialize, Debug)]
pub struct HeaderReference {
    /// The translation unit (source or object path) that listed the prerequisite.
    pub consumer_source: PathBuf,
    /// Target owning the translation unit, or null when it cannot be
    /// established unambiguously.
    pub consumer: Option<String>,
    /// Normalized prerequisite path from the dependency file.
    pub prerequisite: PathBuf,
    /// Always false: a dependency file establishes a prerequisite, never a
    /// direct include statement.
    pub direct_include: bool,
    pub ownership: Ownership,
    /// Each record traces back to one compiler-generated dependency file.
    pub provenance: &'static str,
}

/// Explicit header ownership from the selected codemodel sources.
#[derive(Serialize, Debug)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Ownership {
    Known { provider: String },
    Ambiguous { providers: Vec<String> },
    Unknown,
}

/// Lexically normalize `.` and `..` components without touching the filesystem.
pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

struct Rule {
    outputs: Vec<String>,
    prerequisites: Vec<PathBuf>,
}

/// Tokenize one Make-style word list, honoring backslash escapes.
fn tokenize(text: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for c in text.chars() {
        if escaped {
            current.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(c);
        }
    }
    if escaped {
        return Err("dangling backslash at end of line".to_owned());
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    Ok(tokens)
}

fn split_rule(line: &str) -> Result<(&str, &str), String> {
    let mut escaped = false;
    for (index, c) in line.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == ':' {
            return Ok((&line[..index], &line[index + 1..]));
        }
    }
    Err("line has no unescaped ':' rule separator".to_owned())
}

/// Parse the supported GCC/Clang Make-style dependency-file subset.
fn parse_depfile(text: &str) -> Result<Vec<Rule>, String> {
    // Join line continuations before any tokenization.
    let joined = text.replace("\\\r\n", "").replace("\\\n", "");
    let mut rules = Vec::new();
    for line in joined.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (targets, prerequisites) = split_rule(line)?;
        let outputs = tokenize(targets)?;
        if outputs.is_empty() {
            return Err("rule has no outputs before ':'".to_owned());
        }
        let prerequisites = tokenize(prerequisites)?;
        if prerequisites.is_empty() {
            // Empty phony rules carry no prerequisite evidence.
            continue;
        }
        rules.push(Rule {
            outputs,
            prerequisites: prerequisites.into_iter().map(PathBuf::from).collect(),
        });
    }
    Ok(rules)
}

const COMPILE_EXTENSIONS: [&str; 6] = ["c", "cc", "cpp", "cxx", "c++", "C"];

fn is_compile_source(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| COMPILE_EXTENSIONS.contains(&ext.to_string_lossy().as_ref()))
}

/// Owners of one normalized path according to explicit target sources.
fn owners_of<'a>(
    owners: &'a BTreeMap<PathBuf, BTreeSet<String>>,
    path: &Path,
) -> Option<&'a BTreeSet<String>> {
    owners.get(path)
}

/// Match one dependency-file rule to its consumer target. Only unique source
/// ownership or an unambiguous object-name mapping is accepted; ownership is
/// never inferred from the nearest directory.
fn match_consumer(
    rule: &Rule,
    owners: &BTreeMap<PathBuf, BTreeSet<String>>,
    build_root: &Path,
) -> (Option<String>, Option<PathBuf>) {
    // Unambiguous object mapping: `<name>.cpp.o` (or `<name>.o`) matches a
    // source file name owned by exactly one target.
    for output in &rule.outputs {
        let Some(file_name) = Path::new(output).file_name().map(|n| n.to_string_lossy()) else {
            continue;
        };
        let Some(stripped) = file_name.strip_suffix(".o") else {
            continue;
        };
        let mut candidates = owners
            .iter()
            .filter(|(path, _)| path.file_name().is_some_and(|n| n == stripped))
            .flat_map(|(_, targets)| targets)
            .collect::<Vec<_>>();
        candidates.sort();
        candidates.dedup();
        if candidates.len() == 1 {
            let consumer = candidates[0].clone();
            // Recover the matched translation unit path for provenance.
            let source = owners
                .keys()
                .find(|path| path.file_name().is_some_and(|n| n == stripped))
                .cloned();
            return (Some(consumer), source);
        }
    }
    // Fallback: a compile-extension prerequisite owned by exactly one target.
    for prerequisite in &rule.prerequisites {
        if !is_compile_source(prerequisite) {
            continue;
        }
        let normalized = if prerequisite.is_absolute() {
            normalize_path(prerequisite)
        } else {
            normalize_path(&build_root.join(prerequisite))
        };
        if let Some(targets) = owners_of(owners, &normalized).filter(|targets| targets.len() == 1) {
            let consumer = targets.iter().next().unwrap().clone();
            return (Some(consumer), Some(normalized));
        }
    }
    (None, None)
}

fn collect_evidence(
    graph: &Graph,
    selection: &BuildSelection,
    depfiles_dir: &Path,
) -> Result<HeaderEvidence, String> {
    let loaded = load_selection(graph, selection)?;
    let Some(configuration) = loaded.configuration.clone() else {
        let message = loaded
            .gaps
            .first()
            .map(|gap| gap.message.as_str())
            .unwrap_or("selected build has no CMake File API codemodel");
        return Err(format!("header evidence unavailable: {message}"));
    };
    let mut gaps = loaded.gaps;
    // CMake drives the compiler with the build directory as working
    // directory; that is the documented producer working directory.
    let build_root = loaded
        .build_root
        .clone()
        .unwrap_or_else(|| selection.root.clone());
    let owners: BTreeMap<PathBuf, BTreeSet<String>> = loaded
        .target_sources
        .into_iter()
        .flat_map(|(target, sources)| sources.into_iter().map(move |p| (p, target.clone())))
        .fold(BTreeMap::new(), |mut map, (path, target)| {
            map.entry(path).or_default().insert(target);
            map
        });

    let mut depfiles = Vec::new();
    let mut rules: Vec<(PathBuf, Rule)> = Vec::new();
    if depfiles_dir.is_dir() {
        let mut pending = vec![depfiles_dir.to_path_buf()];
        while let Some(dir) = pending.pop() {
            let entries: Vec<_> = fs::read_dir(&dir)
                .map_err(|e| format!("{}: {e}", dir.display()))?
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .collect();
            for entry in entries {
                if entry.is_dir() {
                    pending.push(entry);
                } else {
                    depfiles.push(entry);
                }
            }
        }
        depfiles.sort();
        for path in &depfiles {
            match fs::read_to_string(path) {
                Ok(text) => match parse_depfile(&text) {
                    Ok(parsed) => {
                        for rule in parsed {
                            rules.push((path.clone(), rule));
                        }
                    }
                    Err(detail) => gaps.push(Gap::new(
                        "malformed_depfile",
                        format!("{}: {detail}", path.display()),
                        "regenerate the file with GCC/Clang -MD or -MMD; only the Make-style subset is supported",
                    )),
                },
                Err(e) => gaps.push(Gap::new(
                    "unreadable_depfile",
                    format!("{}: {e}", path.display()),
                    "check file permissions on the dependency file",
                )),
            }
        }
    } else {
        gaps.push(Gap::new(
            "missing_depfiles_dir",
            format!(
                "dependency file directory {} does not exist or is not a directory",
                depfiles_dir.display()
            ),
            "pass the directory that contains compiler-generated .d files, or omit --depfiles",
        ));
    }

    let mut seen = BTreeSet::new();
    let mut references = Vec::new();
    for (depfile, rule) in &rules {
        let (consumer, tu_source) = match_consumer(rule, &owners, &build_root);
        let consumer_source = tu_source.unwrap_or_else(|| {
            normalize_path(
                &build_root.join(
                    rule.outputs
                        .first()
                        .map(PathBuf::from)
                        .unwrap_or_else(|| depfile.clone()),
                ),
            )
        });
        let mut rule_prerequisites = BTreeSet::new();
        for prerequisite in &rule.prerequisites {
            let normalized = if prerequisite.is_absolute() {
                normalize_path(prerequisite)
            } else {
                normalize_path(&build_root.join(prerequisite))
            };
            rule_prerequisites.insert(normalized);
        }
        for prerequisite in rule_prerequisites {
            let ownership = match owners_of(&owners, &prerequisite) {
                None => Ownership::Unknown,
                Some(targets) if targets.len() == 1 => Ownership::Known {
                    provider: targets.iter().next().unwrap().clone(),
                },
                Some(targets) => Ownership::Ambiguous {
                    providers: targets.iter().cloned().collect(),
                },
            };
            if let Ownership::Known { provider } = &ownership {
                // A translation unit's own sources are not cross-target evidence.
                if consumer.as_deref() == Some(provider.as_str()) {
                    continue;
                }
            }
            if !seen.insert((consumer_source.clone(), prerequisite.clone())) {
                continue;
            }
            references.push(HeaderReference {
                consumer_source: consumer_source.clone(),
                consumer: consumer.clone(),
                prerequisite: prerequisite.clone(),
                direct_include: false,
                ownership,
                provenance: "compiler_depfile",
            });
        }
    }
    references.sort_by(|a, b| {
        a.prerequisite
            .cmp(&b.prerequisite)
            .then(a.consumer_source.cmp(&b.consumer_source))
            .then(a.consumer.cmp(&b.consumer))
    });

    let mut confirmed = BTreeSet::new();
    let mut counts = HeaderCounts {
        depfiles: depfiles.len(),
        prerequisites: references.len(),
        confirmed_pairs: 0,
        ambiguous_references: 0,
        unknown_references: 0,
    };
    for reference in &references {
        match &reference.ownership {
            Ownership::Known { provider } => {
                confirmed.insert((reference.consumer.clone(), provider.clone()));
            }
            Ownership::Ambiguous { .. } => counts.ambiguous_references += 1,
            Ownership::Unknown => counts.unknown_references += 1,
        }
    }
    counts.confirmed_pairs = confirmed.len();

    gaps.sort();
    gaps.dedup();
    Ok(HeaderEvidence {
        provenance: "compiler_depfiles",
        configuration,
        depfiles,
        counts,
        references,
        gaps,
    })
}

/// Collect header prerequisite observations between one target pair (or all
/// pairs when `consumer`/`provider` are None) from dependency files under
/// `depfiles_dir`.
pub fn collect(
    graph: &Graph,
    selection: &BuildSelection,
    depfiles_dir: &Path,
    consumer: Option<&str>,
    provider: Option<&str>,
) -> Result<HeaderEvidence, String> {
    let mut evidence = collect_evidence(graph, selection, depfiles_dir)?;
    evidence.retain(consumer, provider);
    Ok(evidence)
}

impl HeaderEvidence {
    /// Keep records relevant to one pair while ambiguous and unknown
    /// ownership stays visible; known owners other than `provider` drop out.
    fn retain(&mut self, consumer: Option<&str>, provider: Option<&str>) {
        if consumer.is_none() && provider.is_none() {
            return;
        }
        self.references.retain(|reference| {
            let consumer_ok =
                consumer.is_none_or(|wanted| reference.consumer.as_deref() == Some(wanted));
            if !consumer_ok {
                return false;
            }
            match (&reference.ownership, provider) {
                (Ownership::Known { provider: owner }, Some(wanted)) => owner == wanted,
                _ => true,
            }
        });
        let mut confirmed = BTreeSet::new();
        let mut counts = HeaderCounts {
            depfiles: self.depfiles.len(),
            prerequisites: 0,
            confirmed_pairs: 0,
            ambiguous_references: 0,
            unknown_references: 0,
        };
        for reference in &self.references {
            counts.prerequisites += 1;
            match &reference.ownership {
                Ownership::Known { provider } => {
                    confirmed.insert((reference.consumer.clone(), provider.clone()));
                }
                Ownership::Ambiguous { .. } => counts.ambiguous_references += 1,
                Ownership::Unknown => counts.unknown_references += 1,
            }
        }
        counts.confirmed_pairs = confirmed.len();
        self.counts = counts;
    }
}

/// Summarize header prerequisite evidence for `doctor`.
pub fn summarize(
    graph: &Graph,
    selection: &BuildSelection,
    depfiles_dir: &Path,
) -> Result<HeaderSummary, String> {
    let evidence = collect_evidence(graph, selection, depfiles_dir)?;
    Ok(HeaderSummary {
        requested: true,
        counts: evidence.counts,
        gaps: evidence.gaps,
    })
}

/// Header summary for a query that did not request dependency files.
pub fn not_requested() -> HeaderSummary {
    HeaderSummary {
        requested: false,
        counts: HeaderCounts::default(),
        gaps: Vec::new(),
    }
}
