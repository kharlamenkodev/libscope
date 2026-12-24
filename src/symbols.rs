//! ELF symbol references and candidate providers from selected build artifacts.
//!
//! Symbol evidence is independent from the declared CMake graph. Matching is
//! performed on exact symbol bytes before demangling, and providers are only
//! candidates: the final linker's choice is outside this evidence source.
use crate::Graph;
use crate::build::{BuildSelection, Gap, load_selection};
use object::read::archive::ArchiveFile;
use object::{FileKind, Object, ObjectKind, ObjectSymbol, SymbolKind};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// Binary observations collected for one `why` query.
#[derive(Serialize, Debug)]
pub struct SymbolEvidence {
    /// This evidence is measured from artifacts, not inferred from DOT links.
    pub provenance: &'static str,
    pub configuration: String,
    /// Coverage gaps from the selected build inventory.
    pub gaps: Vec<Gap>,
    /// Present artifacts not eligible for member-level symbol scanning.
    pub unsupported_artifacts: Vec<PathBuf>,
    /// Undefined symbols owned by the requested referring target.
    pub references: Vec<ReferenceEvidence>,
}

/// One undefined symbol and every exact-byte definition observed for it.
#[derive(Serialize, Debug)]
pub struct ReferenceEvidence {
    pub symbol: SymbolIdentity,
    pub referring: SymbolMember,
    /// Every matching definition retained for later ambiguity handling.
    pub providers: Vec<SymbolProvider>,
}

/// A lossless symbol identity with a readable rendering when available.
#[derive(Serialize, Debug)]
pub struct SymbolIdentity {
    /// UTF-8 symbol bytes, or a lossless hexadecimal encoding when not UTF-8.
    pub raw: String,
    /// `utf8` or `hex`.
    pub raw_encoding: &'static str,
    /// Demangled C++ name when possible, otherwise lossy UTF-8 bytes.
    pub readable: String,
}

/// The artifact location that owns a symbol.
#[derive(Serialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SymbolMember {
    pub target: String,
    pub artifact: PathBuf,
    /// Archive member name, or null for a standalone object.
    pub member: Option<String>,
}

/// One possible provider. Providers are not final linker resolutions.
#[derive(Serialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SymbolProvider {
    pub target: String,
    pub artifact: PathBuf,
    pub member: Option<String>,
    pub weak: bool,
}

#[derive(Debug)]
struct RawSymbol {
    raw: Vec<u8>,
    owner: SymbolMember,
    weak: bool,
}

#[derive(Debug)]
struct Scan {
    definitions: Vec<RawSymbol>,
    references: Vec<RawSymbol>,
}

fn lossless_raw(raw: &[u8]) -> SymbolIdentity {
    let readable = cpp_demangle::Symbol::new(raw)
        .ok()
        .and_then(|symbol| symbol.demangle().ok())
        .unwrap_or_else(|| String::from_utf8_lossy(raw).into_owned());
    match std::str::from_utf8(raw) {
        Ok(raw) => SymbolIdentity {
            raw: raw.to_owned(),
            raw_encoding: "utf8",
            readable,
        },
        Err(_) => SymbolIdentity {
            raw: hex(raw),
            raw_encoding: "hex",
            readable,
        },
    }
}

fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn member_name(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).into_owned()
}

fn read_error(path: &Path, action: &str, error: impl fmt::Display) -> String {
    format!("{}: {action}: {error}", path.display())
}

fn scan_object(data: &[u8], owner: SymbolMember) -> Result<Scan, String> {
    let file = object::File::parse(data)
        .map_err(|e| read_error(&owner.artifact, "parse ELF object", e))?;
    if file.kind() != ObjectKind::Relocatable {
        return Err(format!(
            "{}: unsupported ELF object kind {:?}; expected a relocatable object",
            owner.artifact.display(),
            file.kind()
        ));
    }
    let mut scan = Scan {
        definitions: Vec::new(),
        references: Vec::new(),
    };
    for symbol in file.symbols() {
        if matches!(symbol.kind(), SymbolKind::File | SymbolKind::Section) {
            continue;
        }
        let raw = symbol
            .name_bytes()
            .map_err(|e| read_error(&owner.artifact, "read symbol name", e))?;
        if raw.is_empty() {
            continue;
        }
        let raw = raw.to_owned();
        if symbol.is_undefined() && !symbol.is_common() {
            scan.references.push(RawSymbol {
                raw,
                owner: owner.clone(),
                weak: symbol.is_weak(),
            });
        } else if symbol.is_definition() || symbol.is_common() {
            scan.definitions.push(RawSymbol {
                raw,
                owner: owner.clone(),
                weak: symbol.is_weak(),
            });
        }
    }
    Ok(scan)
}

fn scan_archive(data: &[u8], target: &str, artifact: &Path) -> Result<Scan, String> {
    let archive =
        ArchiveFile::parse(data).map_err(|e| read_error(artifact, "parse static archive", e))?;
    if archive.is_thin() {
        return Err(format!(
            "{}: thin archives are unsupported because member objects are not embedded",
            artifact.display()
        ));
    }
    let mut combined = Scan {
        definitions: Vec::new(),
        references: Vec::new(),
    };
    for member in archive.members() {
        let member = member.map_err(|e| read_error(artifact, "read archive member", e))?;
        let data = member
            .data(data)
            .map_err(|e| read_error(artifact, "read archive member data", e))?;
        if data.is_empty()
            || !matches!(FileKind::parse(data), Ok(FileKind::Elf32 | FileKind::Elf64))
        {
            // Archive metadata and non-object payloads are not symbol members.
            continue;
        }
        let owner = SymbolMember {
            target: target.to_owned(),
            artifact: artifact.to_path_buf(),
            member: Some(member_name(&member.decoded_name_bytes())),
        };
        let scan = scan_object(data, owner)?;
        combined.definitions.extend(scan.definitions);
        combined.references.extend(scan.references);
    }
    Ok(combined)
}

fn scan_artifact(path: &Path, target: &str) -> Result<Scan, String> {
    let data = fs::read(path).map_err(|e| read_error(path, "read artifact", e))?;
    match FileKind::parse(&data[..]) {
        Ok(FileKind::Archive) => scan_archive(&data, target, path),
        Ok(FileKind::Elf32 | FileKind::Elf64) => scan_object(
            &data,
            SymbolMember {
                target: target.to_owned(),
                artifact: path.to_path_buf(),
                member: None,
            },
        ),
        Ok(kind) => Err(format!(
            "{}: unsupported artifact format {kind:?}; expected a static archive or ELF object",
            path.display()
        )),
        Err(e) => Err(read_error(path, "identify artifact format", e)),
    }
}

/// Collect symbol observations for undefined references owned by
/// `referring_target` in the selected build.
///
/// The selected File API inventory is the only source of artifact paths. Every
/// present, eligible artifact is scanned once per invocation. Candidate
/// matching uses exact raw symbol bytes; demangling happens only afterwards.
pub fn collect(
    graph: &Graph,
    selection: &BuildSelection,
    referring_target: &str,
) -> Result<SymbolEvidence, String> {
    let loaded = load_selection(graph, selection)?;
    let Some(configuration) = loaded.configuration else {
        let message = loaded
            .gaps
            .first()
            .map(|gap| gap.message.as_str())
            .unwrap_or("selected build has no CMake File API codemodel");
        return Err(format!("binary symbol evidence unavailable: {message}"));
    };

    let mut definitions: BTreeMap<Vec<u8>, Vec<SymbolProvider>> = BTreeMap::new();
    let mut references = Vec::new();
    let mut unsupported_artifacts = Vec::new();
    for (target, coverage) in &loaded.targets {
        for artifact in &coverage.artifacts {
            if artifact.state != "present" {
                continue;
            }
            let standalone_object = artifact
                .path
                .extension()
                .is_some_and(|extension| extension == "o");
            if coverage.build_kind != "static_library" && !standalone_object {
                unsupported_artifacts.push(artifact.path.clone());
                continue;
            }
            let scan = scan_artifact(&artifact.path, target)?;
            for definition in scan.definitions {
                definitions
                    .entry(definition.raw)
                    .or_default()
                    .push(SymbolProvider {
                        target: definition.owner.target,
                        artifact: definition.owner.artifact,
                        member: definition.owner.member,
                        weak: definition.weak,
                    });
            }
            if target == referring_target {
                references.extend(scan.references);
            }
        }
    }

    let mut observations = Vec::new();
    for reference in references {
        let mut providers = definitions.get(&reference.raw).cloned().unwrap_or_default();
        providers.sort();
        if providers.is_empty() {
            continue;
        }
        observations.push(ReferenceEvidence {
            symbol: lossless_raw(&reference.raw),
            referring: reference.owner,
            providers,
        });
    }
    observations.sort_by(|a, b| {
        a.symbol
            .raw
            .cmp(&b.symbol.raw)
            .then(a.symbol.raw_encoding.cmp(b.symbol.raw_encoding))
            .then(a.referring.cmp(&b.referring))
    });

    Ok(SymbolEvidence {
        provenance: "measured_on_selected_build",
        configuration,
        gaps: loaded.gaps,
        unsupported_artifacts,
        references: observations,
    })
}
