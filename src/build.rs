//! CMake File API build selection and artifact coverage.
//!
//! This module only reads an existing build tree. It never runs CMake and
//! never invents artifact paths: every expected artifact comes from a File API
//! reply reference, and a missing or partial reply is reported as a coverage
//! gap instead of being papered over.
use crate::Graph;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// User-selected build scope: an existing build directory plus an optional
/// configuration name.
pub struct BuildSelection {
    pub root: PathBuf,
    pub config: Option<String>,
}

/// Serializable result of a doctor inspection.
#[derive(Serialize, Debug)]
pub struct BuildInventory {
    /// Which evidence sources the caller asked for.
    pub scope: Scope,
    /// The selected configuration, or null when no build was requested.
    pub configuration: Option<String>,
    /// Per-target artifact coverage for DOT targets matched in the build.
    pub targets: BTreeMap<String, TargetCoverage>,
    /// Sorted, actionable evidence gaps.
    pub gaps: Vec<Gap>,
    /// Header prerequisite evidence summary; `requested` is false when no
    /// dependency file directory was passed.
    pub headers: crate::headers::HeaderSummary,
}

#[derive(Serialize, Debug)]
pub struct Scope {
    pub dot: &'static str,
    pub binary: &'static str,
}

#[derive(Serialize, Debug)]
pub struct TargetCoverage {
    pub build_kind: String,
    pub artifacts: Vec<ArtifactState>,
}

#[derive(Serialize, Debug)]
pub struct ArtifactState {
    pub path: PathBuf,
    /// `present`, `missing`, `unreadable` or `none`.
    pub state: &'static str,
}

/// One evidence gap with recovery guidance. Sorted by code and message.
#[derive(Serialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Gap {
    pub code: &'static str,
    pub message: String,
    pub hint: String,
}

impl Gap {
    pub(crate) fn new(
        code: &'static str,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Gap {
            code,
            message: message.into(),
            hint: hint.into(),
        }
    }
}

fn query_hint(build_dir: &Path) -> String {
    format!(
        "create {} and {} with a codemodel-v2 query file, then re-run CMake configuration",
        build_dir.join(".cmake/api/v1/query").display(),
        build_dir.join(".cmake/api/v1/reply").display()
    )
}

#[derive(Deserialize)]
struct IndexReply {
    reply: Reply,
}

#[derive(Deserialize)]
struct Reply {
    #[serde(rename = "codemodel-v2")]
    codemodel: Option<ReplyRef>,
}

#[derive(Deserialize)]
struct ReplyRef {
    #[serde(rename = "jsonFile")]
    json_file: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Codemodel {
    paths: Option<CodemodelPaths>,
    configurations: Vec<Configuration>,
}

#[derive(Deserialize)]
struct CodemodelPaths {
    source: Option<PathBuf>,
    build: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Configuration {
    name: String,
    targets: Vec<ConfigTarget>,
}

#[derive(Deserialize)]
struct ConfigTarget {
    name: String,
    #[serde(rename = "jsonFile")]
    json_file: Option<PathBuf>,
}

#[derive(Deserialize)]
struct TargetReply {
    #[serde(rename = "type")]
    kind: Option<String>,
    artifacts: Option<Vec<Artifact>>,
    sources: Option<Vec<SourceEntry>>,
    paths: Option<TargetPaths>,
}

#[derive(Deserialize)]
struct SourceEntry {
    path: PathBuf,
}

#[derive(Deserialize)]
struct TargetPaths {
    source: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Artifact {
    path: PathBuf,
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, ()> {
    serde_json::from_str(&fs::read_to_string(path).map_err(|_| ())?).map_err(|_| ())
}

fn artifact_state(path: &Path) -> &'static str {
    match fs::File::open(path) {
        Ok(_) => "present",
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "missing",
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => "unreadable",
        Err(e) => match path.try_exists() {
            Ok(true) => "unreadable",
            Ok(false) | Err(_) => {
                let _ = e;
                "missing"
            }
        },
    }
}

fn build_kind(cmake_type: &str) -> &'static str {
    match cmake_type {
        "EXECUTABLE" => "executable",
        "STATIC_LIBRARY" => "static_library",
        "SHARED_LIBRARY" => "shared_library",
        "MODULE_LIBRARY" => "module_library",
        "INTERFACE_LIBRARY" => "interface_library",
        "OBJECT_LIBRARY" => "object_library",
        "UTILITY" => "utility",
        _ => "unknown",
    }
}

pub(crate) struct LoadedSelection {
    pub configuration: Option<String>,
    pub targets: BTreeMap<String, TargetCoverage>,
    pub gaps: Vec<Gap>,
    pub build_target_names: BTreeSet<String>,
    pub artifact_owners: BTreeMap<PathBuf, Vec<String>>,
    /// Absolute source directory reported by the selected codemodel, when
    /// every referenced reply agrees on one.
    pub source_root: Option<PathBuf>,
    /// Absolute build directory reported by the selected codemodel. Relative
    /// paths in compiler dependency files are normalized against this root:
    /// CMake drives compilers with the build directory as working directory.
    pub build_root: Option<PathBuf>,
    /// Normalized absolute source paths per matched DOT target. Header
    /// ownership is derived only from this explicit metadata.
    pub target_sources: BTreeMap<String, Vec<PathBuf>>,
}

impl LoadedSelection {
    fn new() -> Self {
        LoadedSelection {
            configuration: None,
            targets: BTreeMap::new(),
            gaps: Vec::new(),
            build_target_names: BTreeSet::new(),
            artifact_owners: BTreeMap::new(),
            source_root: None,
            build_root: None,
            target_sources: BTreeMap::new(),
        }
    }
}

/// Load the selected build inventory without rendering doctor-specific gaps.
///
/// This is the shared source of artifact paths for evidence collectors. It
/// never scans the filesystem for artifacts and it never invents paths.
pub(crate) fn load_selection(
    graph: &Graph,
    selection: &BuildSelection,
) -> Result<LoadedSelection, String> {
    let mut loaded = LoadedSelection::new();
    let reply_dir = selection.root.join(".cmake/api/v1/reply");
    let mut index_files: Vec<_> = match fs::read_dir(&reply_dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok())
            .map(|e| e.file_name())
            .filter(|n| n.to_string_lossy().starts_with("index-"))
            .filter(|n| n.to_string_lossy().ends_with(".json"))
            .collect(),
        Err(_) => {
            loaded.gaps.push(Gap::new(
                "no_file_api_reply",
                format!("no CMake File API reply found in {}", reply_dir.display()),
                query_hint(&selection.root),
            ));
            return Ok(loaded);
        }
    };
    index_files.sort();
    let Some(index_name) = index_files.last() else {
        loaded.gaps.push(Gap::new(
            "no_file_api_reply",
            format!("no CMake File API index in {}", reply_dir.display()),
            query_hint(&selection.root),
        ));
        return Ok(loaded);
    };
    let index_path = reply_dir.join(index_name);
    let Ok(index): Result<IndexReply, ()> = read_json(&index_path) else {
        loaded.gaps.push(Gap::new(
            "malformed_reply",
            format!("File API index {} is not valid JSON", index_path.display()),
            format!(
                "remove {} and re-run CMake configuration with a supported CMake version",
                reply_dir.display()
            ),
        ));
        return Ok(loaded);
    };
    let Some(codemodel_ref) = index.reply.codemodel.and_then(|r| r.json_file) else {
        loaded.gaps.push(Gap::new(
            "incomplete_reply",
            format!(
                "File API index {} does not reference codemodel-v2",
                index_path.display()
            ),
            query_hint(&selection.root),
        ));
        return Ok(loaded);
    };
    let codemodel_path = reply_dir.join(&codemodel_ref);
    let Ok(codemodel): Result<Codemodel, ()> = read_json(&codemodel_path) else {
        loaded.gaps.push(Gap::new(
            "malformed_reply",
            format!(
                "codemodel reply {} is not valid JSON",
                codemodel_path.display()
            ),
            format!(
                "remove {} and re-run CMake configuration with a supported CMake version",
                reply_dir.display()
            ),
        ));
        return Ok(loaded);
    };

    let configurations = codemodel.configurations;
    // Top-level roots from the codemodel. Target-level paths and source
    // entries are documented as relative to these directories (with `.` for
    // the top level itself) when they are not absolute.
    let top_source = codemodel
        .paths
        .as_ref()
        .and_then(|p| p.source.as_ref().filter(|root| root.is_absolute()).cloned());
    let top_build = codemodel
        .paths
        .as_ref()
        .and_then(|p| p.build.as_ref().filter(|root| root.is_absolute()).cloned());
    loaded.source_root = top_source.clone();
    loaded.build_root = top_build.clone().or_else(|| Some(selection.root.clone()));
    let selected = match &selection.config {
        Some(name) => {
            let mut found = configurations.iter().filter(|c| c.name == *name);
            match (found.next(), found.next()) {
                (Some(c), None) => c,
                _ => {
                    let available: Vec<_> = configurations.iter().map(|c| c.name.clone()).collect();
                    return Err(format!(
                        "unknown configuration '{name}'; available: {}",
                        available.join(", ")
                    ));
                }
            }
        }
        None if configurations.len() == 1 => &configurations[0],
        None => {
            let available: Vec<_> = configurations.iter().map(|c| c.name.clone()).collect();
            return Err(format!(
                "multiple configurations ({}); select one with --config NAME",
                available.join(", ")
            ));
        }
    };
    loaded.configuration = Some(selected.name.clone());

    // Read every referenced target reply; never scan the reply directory for
    // stale target files.
    let mut build_targets: BTreeMap<String, (String, Vec<PathBuf>)> = BTreeMap::new();
    for target in &selected.targets {
        loaded.build_target_names.insert(target.name.clone());
        let Some(json_file) = &target.json_file else {
            loaded.gaps.push(Gap::new(
                "incomplete_reply",
                format!(
                    "target '{}' in configuration '{}' has no referenced target reply",
                    target.name, selected.name
                ),
                format!(
                    "re-run CMake configuration to regenerate the File API replies in {}",
                    reply_dir.display()
                ),
            ));
            continue;
        };
        let target_path = reply_dir.join(json_file);
        let Ok(reply): Result<TargetReply, ()> = read_json(&target_path) else {
            loaded.gaps.push(Gap::new(
                "missing_target_reply",
                format!(
                    "referenced target reply {} for '{}' is missing or malformed",
                    target_path.display(),
                    target.name
                ),
                format!(
                    "re-run CMake configuration to regenerate the File API replies in {}",
                    reply_dir.display()
                ),
            ));
            continue;
        };
        let kind = reply
            .kind
            .as_deref()
            .map(build_kind)
            .unwrap_or("unknown")
            .to_owned();
        // Target-level paths and source entries are documented as relative
        // to the codemodel top-level directories (with `.` for the top level
        // itself) when they are not absolute.
        let resolve = |path: &Option<PathBuf>, root: &Option<PathBuf>| -> Option<PathBuf> {
            path.as_ref().and_then(|path| {
                if path.is_absolute() {
                    Some(crate::headers::normalize_path(path))
                } else {
                    root.as_ref()
                        .map(|root| crate::headers::normalize_path(&root.join(path)))
                }
            })
        };
        let target_source_dir = resolve(
            &reply.paths.as_ref().and_then(|p| p.source.clone()),
            &top_source,
        );
        let mut sources = Vec::new();
        for entry in reply.sources.unwrap_or_default() {
            if entry.path.is_absolute() {
                sources.push(crate::headers::normalize_path(&entry.path));
            } else if let Some(dir) = &target_source_dir {
                sources.push(crate::headers::normalize_path(&dir.join(&entry.path)));
            } else {
                loaded.gaps.push(Gap::new(
                    "unresolved_source_root",
                    format!(
                        "target '{}' reports relative source path {} without a codemodel source root; ownership cannot be established",
                        target.name,
                        entry.path.display()
                    ),
                    "regenerate the build with a CMake version whose codemodel reports top-level source and build paths",
                ));
            }
        }
        loaded.target_sources.insert(target.name.clone(), sources);
        let artifacts = reply
            .artifacts
            .unwrap_or_default()
            .into_iter()
            .map(|a| {
                if a.path.is_absolute() {
                    a.path
                } else {
                    selection.root.join(a.path)
                }
            })
            .collect();
        build_targets.insert(target.name.clone(), (kind, artifacts));
    }

    // Match canonical DOT names against build target names.
    let dot_names: BTreeSet<&str> = graph.target_names().collect();
    for name in &dot_names {
        let Some((kind, artifacts)) = build_targets.get(*name) else {
            loaded.gaps.push(Gap::new(
                "unmatched_dot_target",
                format!("DOT target '{name}' has no target in configuration '{}'", selected.name),
                "export the graph with cmake --graphviz from the same configuration, or select the configuration that builds this target",
            ));
            continue;
        };
        let coverage = match kind.as_str() {
            // Interface and utility targets never produce a linkable archive.
            "interface_library" | "utility" => TargetCoverage {
                build_kind: kind.clone(),
                artifacts: Vec::new(),
            },
            "static_library" | "shared_library" | "module_library" | "executable" => {
                let mut states = Vec::new();
                for path in artifacts {
                    let state = artifact_state(path);
                    match state {
                        "present" => {}
                        "missing" => loaded.gaps.push(Gap::new(
                            "missing_artifact",
                            format!("expected artifact {} for target '{name}' is missing", path.display()),
                            format!("compile the target (cmake --build {}) before trusting binary evidence", selection.root.display()),
                        )),
                        _ => loaded.gaps.push(Gap::new(
                            "unreadable_artifact",
                            format!("artifact {} for target '{name}' is not readable", path.display()),
                            "check file permissions on the artifact",
                        )),
                    }
                    states.push(ArtifactState {
                        path: path.clone(),
                        state,
                    });
                    loaded
                        .artifact_owners
                        .entry(path.clone())
                        .or_default()
                        .push((*name).to_owned());
                }
                TargetCoverage {
                    build_kind: kind.clone(),
                    artifacts: states,
                }
            }
            other => {
                loaded.gaps.push(Gap::new(
                    "unsupported_kind",
                    format!("target '{name}' has unsupported build kind '{other}'"),
                    "only static, shared and module libraries and executables provide linkable artifacts",
                ));
                // Keep any paths reported by the File API so later evidence
                // collectors can still inspect supported standalone objects.
                let states = artifacts
                    .iter()
                    .map(|path| ArtifactState {
                        path: path.clone(),
                        state: artifact_state(path),
                    })
                    .collect();
                TargetCoverage {
                    build_kind: kind.clone(),
                    artifacts: states,
                }
            }
        };
        loaded.targets.insert((*name).to_owned(), coverage);
    }
    loaded.gaps.sort();
    Ok(loaded)
}

/// Inspect artifact coverage for the DOT graph against an existing build.
///
/// `selection` is None for a DOT-only query: the result marks binary evidence
/// `not_requested` and stays free of missing-binary warnings. Selection errors
/// (unknown or ambiguous configuration) are returned as `Err` for exit 2.
pub fn inspect(
    graph: &Graph,
    selection: Option<&BuildSelection>,
    depfiles: Option<&Path>,
) -> Result<BuildInventory, String> {
    if depfiles.is_some() && selection.is_none() {
        return Err("header evidence requires --build-dir".to_owned());
    }
    let mut inventory = BuildInventory {
        scope: Scope {
            dot: "requested",
            binary: "not_requested",
        },
        configuration: None,
        targets: BTreeMap::new(),
        gaps: Vec::new(),
        headers: crate::headers::not_requested(),
    };
    let Some(selection) = selection else {
        return Ok(inventory);
    };
    inventory.scope.binary = "requested";
    if let Some(dir) = depfiles {
        inventory.headers = crate::headers::summarize(graph, selection, dir)?;
    }
    let mut loaded = load_selection(graph, selection)?;
    let dot_names: BTreeSet<&str> = graph.target_names().collect();
    for name in &loaded.build_target_names {
        if !dot_names.contains(name.as_str()) {
            inventory.gaps.push(Gap::new(
                "unmatched_build_target",
                format!("build target '{name}' is not present in the DOT export"),
                "export the graph with cmake --graphviz from the same configuration",
            ));
        }
    }
    for (path, owners) in &loaded.artifact_owners {
        if owners.len() > 1 {
            inventory.gaps.push(Gap::new(
                "ambiguous_mapping",
                format!(
                    "artifact {} is produced by multiple targets ({})",
                    path.display(),
                    owners.join(", ")
                ),
                "inspect the build configuration for duplicate outputs before trusting binary evidence",
            ));
        }
    }
    inventory.configuration = loaded.configuration.take();
    inventory.targets = std::mem::take(&mut loaded.targets);
    // Surface the same requested scan diagnostics as why: every present,
    // scannable artifact is diagnosed for read failures, unsupported formats,
    // thin archives, unreadable members and opaque LTO.
    for coverage in inventory.targets.values() {
        for artifact in &coverage.artifacts {
            if artifact.state != "present" {
                continue;
            }
            let standalone_object = artifact
                .path
                .extension()
                .is_some_and(|extension| extension == "o");
            if coverage.build_kind != "static_library" && !standalone_object {
                continue;
            }
            inventory
                .gaps
                .append(&mut crate::symbols::diagnose_artifact(&artifact.path));
        }
    }
    inventory.gaps.append(&mut loaded.gaps);
    inventory.gaps.sort();
    Ok(inventory)
}
