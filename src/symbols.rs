//! ELF symbol references and candidate providers from selected build artifacts.
//!
//! Symbol evidence is independent from the declared CMake graph. Matching is
//! performed on exact symbol bytes before demangling, and providers are only
//! candidates: the final linker's choice is outside this evidence source.
//! Binding strength, provider count and scan coverage are reported as
//! independent facts so a weak reference, an ambiguous provider or a partial
//! scan is never presented as proof of absence.
use crate::Graph;
use crate::build::{BuildSelection, Gap, load_selection};
use object::read::archive::ArchiveFile;
use object::{FileKind, Object, ObjectKind, ObjectSection, ObjectSymbol, SymbolKind};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Binary observations collected for one `why` query.
#[derive(Serialize, Debug)]
pub struct SymbolEvidence {
    /// This evidence is measured from artifacts, not inferred from DOT links.
    pub provenance: &'static str,
    pub configuration: String,
    /// `complete` when every selected artifact was scanned successfully,
    /// `partial` when any gap was recorded. Coverage is never numeric zero.
    pub coverage: &'static str,
    /// The provider target the query asked about, or null for an open query.
    /// Candidate alternatives are always retained alongside it.
    pub requested_provider: Option<String>,
    /// Coverage and scan gaps from the selected build inventory.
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
    /// True when the undefined reference itself is weakly bound.
    pub weak: bool,
    /// `unresolved`, `single_candidate` or `ambiguous`, counted after
    /// deduplicating identical provider observations.
    pub resolution: &'static str,
    /// True when the requested provider target is among the candidates.
    pub requested_provider_candidate: bool,
    /// Every matching definition retained, including alternatives outside the
    /// requested provider, so ambiguity stays explainable.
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

#[derive(Debug, Default)]
struct Scan {
    definitions: Vec<RawSymbol>,
    references: Vec<RawSymbol>,
}

/// Raw LLVM bitcode magic (`BC 0xc0 0xde`), which the object crate does not
/// parse. Such files are opaque LTO evidence: no member-level symbols.
fn is_bitcode(data: &[u8]) -> bool {
    data.starts_with(b"\x42\x43\xc0\xde")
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

fn scan_gap(code: &'static str, path: &Path, action: &str, detail: impl std::fmt::Display) -> Gap {
    Gap::new(
        code,
        format!("{}: {action}: {detail}", path.display()),
        "fix or replace the artifact, or treat binary evidence for it as partial",
    )
}

/// True when an ELF relocatable carries LTO payload sections and exposes no
/// usable symbol of its own. Fat LTO objects also contain those sections but
/// keep a real symbol table, so only an object whose only named symbol is the
/// slim LTO marker (`__gnu_lto_slim`) is opaque.
fn is_opaque_lto(file: &object::File<'_>) -> bool {
    if !file
        .sections()
        .any(|section| section.name_bytes().is_ok_and(is_lto_section))
    {
        return false;
    }
    !file.symbols().any(|symbol| {
        !matches!(symbol.kind(), SymbolKind::File | SymbolKind::Section)
            && symbol
                .name_bytes()
                .is_ok_and(|name| !name.is_empty() && name != b"__gnu_lto_slim")
    })
}

fn is_lto_section(name: &[u8]) -> bool {
    name.starts_with(b".gnu.lto") || name.starts_with(b".llvm.lto") || name == b".llvm.cmdline"
}

fn scan_object(data: &[u8], owner: &SymbolMember) -> (Scan, Vec<Gap>) {
    let mut gaps = Vec::new();
    let file = match object::File::parse(data) {
        Ok(file) => file,
        Err(e) => {
            gaps.push(scan_gap(
                "unreadable_member",
                &owner.artifact,
                &format!("parse object {}", member_label(owner)),
                e,
            ));
            return (Scan::default(), gaps);
        }
    };
    if is_opaque_lto(&file) {
        gaps.push(Gap::new(
            "opaque_lto",
            format!(
                "{}: {} is an opaque LTO object; member-level symbols are unavailable",
                owner.artifact.display(),
                member_label(owner)
            ),
            "compile this object with -ffat-lto-objects or disable LTO for it",
        ));
        return (Scan::default(), gaps);
    }
    if file.kind() != ObjectKind::Relocatable {
        gaps.push(scan_gap(
            "unsupported_format",
            &owner.artifact,
            &format!(
                "object {} has kind {:?}; expected a relocatable object",
                member_label(owner),
                file.kind()
            ),
            "only relocatable ELF objects carry member-level symbol tables",
        ));
        return (Scan::default(), gaps);
    }
    let mut scan = Scan::default();
    for symbol in file.symbols() {
        if matches!(symbol.kind(), SymbolKind::File | SymbolKind::Section) {
            continue;
        }
        let raw = match symbol.name_bytes() {
            Ok(raw) => raw,
            Err(e) => {
                gaps.push(scan_gap(
                    "unreadable_member",
                    &owner.artifact,
                    &format!("read symbol name in {}", member_label(owner)),
                    e,
                ));
                continue;
            }
        };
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
    (scan, gaps)
}

fn member_label(owner: &SymbolMember) -> String {
    match &owner.member {
        Some(member) => format!("member {member}"),
        None => "standalone object".to_owned(),
    }
}

fn scan_archive(data: &[u8], target: &str, artifact: &Path) -> (Scan, Vec<Gap>) {
    let archive = match ArchiveFile::parse(data) {
        Ok(archive) => archive,
        Err(e) => {
            return (
                Scan::default(),
                vec![scan_gap(
                    "unsupported_format",
                    artifact,
                    "parse static archive",
                    e,
                )],
            );
        }
    };
    if archive.is_thin() {
        // Member objects live outside this file; following arbitrary external
        // member paths is unsafe, so thin archives are explicit gaps.
        return (
            Scan::default(),
            vec![Gap::new(
                "unsupported_thin_archive",
                format!(
                    "{}: thin archives are unsupported because member objects are not embedded",
                    artifact.display()
                ),
                "link the archive normally or copy member objects into a regular archive",
            )],
        );
    }
    let mut combined = Scan::default();
    let mut gaps = Vec::new();
    for member in archive.members() {
        let member = match member {
            Ok(member) => member,
            Err(e) => {
                gaps.push(scan_gap(
                    "unreadable_member",
                    artifact,
                    "read archive member",
                    e,
                ));
                continue;
            }
        };
        let name = member_name(&member.decoded_name_bytes());
        let data = match member.data(data) {
            Ok(data) => data,
            Err(e) => {
                gaps.push(scan_gap(
                    "unreadable_member",
                    artifact,
                    &format!("read archive member {name}"),
                    e,
                ));
                continue;
            }
        };
        if data.is_empty() {
            // Archive metadata payloads are not symbol members.
            continue;
        }
        if is_bitcode(data) {
            gaps.push(Gap::new(
                "opaque_lto",
                format!("{}: archive member {name} is opaque LTO bitcode; member-level symbols are unavailable", artifact.display()),
                "compile this member with -ffat-lto-objects or disable LTO for it",
            ));
            continue;
        }
        // Truncated or corrupt objects that still carry the ELF magic are
        // unreadable members; other non-object payloads (metadata, ranlib
        // indexes) are not gaps.
        if !data.starts_with(b"\x7fELF")
            && !matches!(FileKind::parse(data), Ok(FileKind::Elf32 | FileKind::Elf64))
        {
            continue;
        }
        let owner = SymbolMember {
            target: target.to_owned(),
            artifact: artifact.to_path_buf(),
            member: Some(name),
        };
        let (scan, mut member_gaps) = scan_object(data, &owner);
        combined.definitions.extend(scan.definitions);
        combined.references.extend(scan.references);
        gaps.append(&mut member_gaps);
    }
    (combined, gaps)
}

fn scan_artifact(path: &Path, target: &str) -> (Scan, Vec<Gap>) {
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(e) => {
            return (
                Scan::default(),
                vec![scan_gap("read_failure", path, "read artifact", e)],
            );
        }
    };
    if is_bitcode(&data) {
        return (
            Scan::default(),
            vec![Gap::new(
                "opaque_lto",
                format!(
                    "{}: artifact is opaque LTO bitcode; member-level symbols are unavailable",
                    path.display()
                ),
                "compile this artifact with -ffat-lto-objects or disable LTO for it",
            )],
        );
    }
    if data.starts_with(b"!<thin>\n") {
        return scan_archive(&data, target, path);
    }
    if data.starts_with(b"!<arch>\n") {
        // FileKind::parse needs more bytes than a valid empty archive has.
        return scan_archive(&data, target, path);
    }
    match FileKind::parse(&data[..]) {
        Ok(FileKind::Archive) => scan_archive(&data, target, path),
        Ok(FileKind::Elf32 | FileKind::Elf64) => scan_object(
            &data,
            &SymbolMember {
                target: target.to_owned(),
                artifact: path.to_path_buf(),
                member: None,
            },
        ),
        Ok(kind) => (
            Scan::default(),
            vec![scan_gap(
                "unsupported_format",
                path,
                "identify artifact format",
                format!(
                    "unsupported artifact format {kind:?}; expected a static archive or ELF object"
                ),
            )],
        ),
        Err(e) => (
            Scan::default(),
            vec![scan_gap(
                "unsupported_format",
                path,
                "identify artifact format",
                e,
            )],
        ),
    }
}

/// Diagnose one present artifact for member-level scannability without
/// collecting symbols. Doctor and why share this so both surface the same
/// requested scan gaps.
pub fn diagnose_artifact(path: &Path) -> Vec<Gap> {
    scan_artifact(path, "").1
}

/// Collect symbol observations for undefined references owned by
/// `referring_target` in the selected build.
///
/// The selected File API inventory is the only source of artifact paths. Every
/// present, eligible artifact is scanned once per invocation; artifacts that
/// fail to scan become typed gaps while their valid siblings stay inspectable.
/// Candidate matching uses exact raw symbol bytes; demangling happens only
/// afterwards. `requested_provider` is recorded for context only: candidates
/// from every target are retained so ambiguity stays explainable.
pub fn collect(
    graph: &Graph,
    selection: &BuildSelection,
    referring_target: &str,
    requested_provider: Option<&str>,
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
    let mut gaps = loaded.gaps;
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
            let (scan, mut scan_gaps) = scan_artifact(&artifact.path, target);
            gaps.append(&mut scan_gaps);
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
        // Identical observations of the same definition (same target, artifact
        // and member) collapse to one; a strong binding wins over a weak one.
        providers.dedup_by(|later, kept| {
            later.target == kept.target
                && later.artifact == kept.artifact
                && later.member == kept.member
        });
        let resolution = match providers.len() {
            0 => "unresolved",
            1 => "single_candidate",
            _ => "ambiguous",
        };
        let requested_provider_candidate = requested_provider.is_some_and(|requested| {
            providers
                .iter()
                .any(|provider| provider.target == requested)
        });
        observations.push(ReferenceEvidence {
            symbol: lossless_raw(&reference.raw),
            referring: reference.owner,
            weak: reference.weak,
            resolution,
            requested_provider_candidate,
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

    gaps.sort();
    gaps.dedup();
    let coverage = if gaps.is_empty() {
        "complete"
    } else {
        "partial"
    };
    Ok(SymbolEvidence {
        provenance: "measured_on_selected_build",
        configuration,
        coverage,
        requested_provider: requested_provider.map(str::to_owned),
        gaps,
        unsupported_artifacts,
        references: observations,
    })
}
