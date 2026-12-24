//! CLI integration tests for member-level ELF symbol evidence in `why`.
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

mod common;
use common::{cli_with_input, temp_dir, write_reply};

fn compile_cpp(dir: &Path, name: &str, source: &str) -> PathBuf {
    let source_path = dir.join(format!("{name}.cpp"));
    let object_path = dir.join(format!("{name}.cpp.o"));
    fs::write(&source_path, source).unwrap();
    let status = Command::new("c++")
        .args(["-c", source_path.to_str().unwrap(), "-o"])
        .arg(&object_path)
        .status()
        .unwrap();
    assert!(status.success(), "c++ failed for {source_path:?}");
    object_path
}

fn archive(dir: &Path, name: &str, objects: &[PathBuf]) -> PathBuf {
    let archive_path = dir.join(format!("{name}.a"));
    let status = Command::new("ar")
        .arg("rcs")
        .arg(&archive_path)
        .args(objects)
        .status()
        .unwrap();
    assert!(status.success(), "ar failed for {archive_path:?}");
    archive_path
}

fn write_dot(dir: &Path, text: &str) -> PathBuf {
    let dot = dir.join("targets.dot");
    fs::write(&dot, text).unwrap();
    dot
}

fn reference<'a>(result: &'a Value, raw: &str) -> &'a Value {
    result["data"]["symbols"]["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|reference| reference["symbol"]["raw"] == raw)
        .unwrap_or_else(|| panic!("missing raw symbol {raw} in {result}"))
}

#[test]
fn overloads_c_symbol_and_standalone_elf_object_match_exact_raw_names() {
    let dir = temp_dir("symbol-overloads");
    let provider = compile_cpp(
        &dir,
        "provider",
        r#"
            int value(int) { return 1; }
            int value(double) { return 2; }
            extern "C" int c_value(void) { return 3; }
        "#,
    );
    let refer = compile_cpp(
        &dir,
        "refer",
        r#"
            int value(int);
            int value(double);
            extern "C" int c_value(void);
            int use_all() { return value(1) + value(1.0) + c_value(); }
        "#,
    );
    let refer_archive = archive(&dir, "librefer", &[refer]);
    let dot = write_dot(
        &dir,
        concat!(
            "\"0\" [ label = \"refer\", shape = octagon ];\n",
            "\"1\" [ label = \"provider\", shape = octagon ];\n",
            "\"0\" -> \"1\"\n"
        ),
    );
    write_reply(
        &dir,
        &[(
            "Debug",
            &[
                (
                    "refer",
                    "STATIC_LIBRARY",
                    &[refer_archive.to_str().unwrap()],
                ),
                ("provider", "OBJECT_LIBRARY", &[provider.to_str().unwrap()]),
            ],
        )],
    );

    let result = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            dir.to_str().unwrap(),
            "--config",
            "Debug",
            "why",
            "refer",
            "provider",
        ],
        0,
    );
    let references = result["data"]["symbols"]["references"].as_array().unwrap();
    assert_eq!(references.len(), 3);
    assert_eq!(
        result["data"]["symbols"]["gaps"][0]["code"],
        "unsupported_kind"
    );

    for raw in ["_Z5valued", "_Z5valuei", "c_value"] {
        let observation = reference(&result, raw);
        assert_eq!(observation["referring"]["target"], "refer");
        assert_eq!(observation["referring"]["member"], "refer.cpp.o");
        assert_eq!(observation["providers"].as_array().unwrap().len(), 1);
        assert_eq!(observation["providers"][0]["target"], "provider");
        assert_eq!(observation["providers"][0]["member"], json!(null));
        assert_eq!(
            observation["providers"][0]["artifact"],
            json!(provider.to_str().unwrap())
        );
        assert_eq!(observation["providers"][0]["weak"], false);
    }
    assert_eq!(
        reference(&result, "_Z5valued")["symbol"]["readable"],
        "value(double)"
    );
    assert_eq!(
        reference(&result, "_Z5valuei")["symbol"]["readable"],
        "value(int)"
    );
    assert_eq!(
        reference(&result, "c_value")["symbol"]["readable"],
        "c_value"
    );
}

#[test]
fn why_symbol_evidence_is_deterministic_separate_and_survives_without() {
    let dir = temp_dir("symbol-determinism");
    let need = compile_cpp(&dir, "need", r#"extern "C" int need(void) { return 7; }"#);
    let local = compile_cpp(
        &dir,
        "local",
        r#"extern "C" int local_defined(void) { return 8; }"#,
    );
    let using = compile_cpp(
        &dir,
        "using",
        r#"
            extern "C" int need(void);
            extern "C" int local_defined(void);
            extern "C" int use(void) { return need() + local_defined(); }
        "#,
    );
    let from_archive = archive(&dir, "libfrom", &[using, local]);
    let to_archive = archive(&dir, "libto", &[need]);
    let dot = write_dot(
        &dir,
        concat!(
            "\"0\" [ label = \"from\", shape = octagon ];\n",
            "\"1\" [ label = \"to\", shape = octagon ];\n",
            "\"2\" [ label = \"app\", shape = egg ];\n",
            "\"0\" -> \"1\"\n"
        ),
    );
    write_reply(
        &dir,
        &[(
            "Debug",
            &[
                ("from", "STATIC_LIBRARY", &[from_archive.to_str().unwrap()]),
                ("to", "STATIC_LIBRARY", &[to_archive.to_str().unwrap()]),
                // A present non-relocatable artifact is explicit unsupported
                // evidence, not an empty successful scan.
                ("app", "EXECUTABLE", &[from_archive.to_str().unwrap()]),
            ],
        )],
    );
    let args = [
        "--build-dir",
        dir.to_str().unwrap(),
        "--config",
        "Debug",
        "why",
        "from",
        "to",
    ];

    let dot_only = cli_with_input(dot.to_str().unwrap(), &["why", "from", "to"], 0);
    assert_eq!(dot_only["data"]["relationship"], "direct");
    assert!(dot_only["data"].get("symbols").is_none());

    let first = cli_with_input(dot.to_str().unwrap(), &args, 0);
    let second = cli_with_input(dot.to_str().unwrap(), &args, 0);
    assert_eq!(first["data"], second["data"]);
    assert_eq!(
        first["data"]["symbols"]["provenance"],
        "measured_on_selected_build"
    );
    assert_eq!(
        first["data"]["symbols"]["unsupported_artifacts"],
        json!([from_archive.to_str().unwrap()])
    );
    assert_eq!(
        reference(&first, "need")["providers"][0]["member"],
        "need.cpp.o"
    );
    // A target-local definition is retained instead of assuming every symbol
    // crosses a library boundary.
    let local_reference = reference(&first, "local_defined");
    assert_eq!(local_reference["providers"].as_array().unwrap().len(), 1);
    assert_eq!(local_reference["providers"][0]["target"], "from");
    assert_eq!(local_reference["providers"][0]["member"], "local.cpp.o");

    let without = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--without",
            "from",
            "to",
            "--build-dir",
            dir.to_str().unwrap(),
            "--config",
            "Debug",
            "why",
            "from",
            "to",
        ],
        0,
    );
    assert_eq!(without["data"]["relationship"], "unreachable");
    assert!(without["data"]["path"].is_null());
    assert_eq!(without["without"], json!([["from", "to"]]));
    assert_eq!(without["data"]["symbols"], first["data"]["symbols"]);
}

#[test]
fn corrupt_requested_artifact_reports_typed_gap_and_keeps_surviving_evidence() {
    let dir = temp_dir("symbol-corrupt");
    let corrupt = dir.join("libcorrupt.a");
    fs::write(&corrupt, b"not an archive").unwrap();
    let good = compile_cpp(
        &dir,
        "good",
        r#"
            extern "C" int provided(void) { return 1; }
        "#,
    );
    let using = compile_cpp(
        &dir,
        "using",
        r#"
            extern "C" int provided(void);
            extern "C" int use(void) { return provided(); }
        "#,
    );
    let good_archive = archive(&dir, "libgood", &[good]);
    let using_archive = archive(&dir, "libusing", &[using]);
    let dot = write_dot(
        &dir,
        concat!(
            "\"0\" [ label = \"using\", shape = octagon ];\n",
            "\"1\" [ label = \"to\", shape = octagon ];\n",
            "\"0\" -> \"1\"\n"
        ),
    );
    write_reply(
        &dir,
        &[(
            "Debug",
            &[
                (
                    "using",
                    "STATIC_LIBRARY",
                    &[corrupt.to_str().unwrap(), using_archive.to_str().unwrap()],
                ),
                ("to", "STATIC_LIBRARY", &[good_archive.to_str().unwrap()]),
            ],
        )],
    );

    let result = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            dir.to_str().unwrap(),
            "--config",
            "Debug",
            "why",
            "using",
            "to",
        ],
        0,
    );
    let evidence = &result["data"]["symbols"];
    assert_eq!(evidence["coverage"], "partial");
    let gaps = evidence["gaps"].as_array().unwrap();
    let gap = gaps
        .iter()
        .find(|gap| gap["code"] == "unsupported_format")
        .unwrap_or_else(|| panic!("missing unsupported_format gap in {evidence}"));
    let message = gap["message"].as_str().unwrap();
    assert!(message.contains(corrupt.to_str().unwrap()), "{message}");
    assert!(message.contains("identify artifact format"), "{message}");
    // The corrupt archive never becomes proof of absence: valid siblings are
    // still scanned and their evidence stays inspectable.
    assert_eq!(
        reference(&result, "provided")["resolution"],
        "single_candidate"
    );
    assert_eq!(
        reference(&result, "provided")["providers"][0]["member"],
        "good.cpp.o"
    );
}

fn evidence_gap_codes(result: &Value) -> Vec<&str> {
    result["data"]["symbols"]["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|gap| gap["code"].as_str().unwrap())
        .collect()
}

fn why_args(dir: &std::path::Path) -> Vec<String> {
    [
        "--build-dir".to_owned(),
        dir.to_str().unwrap().to_owned(),
        "--config".to_owned(),
        "Debug".to_owned(),
    ]
    .to_vec()
}

#[test]
fn duplicate_providers_weak_bindings_and_unresolved_references_are_explicit() {
    let dir = temp_dir("symbol-ambiguous");
    let first = compile_cpp(
        &dir,
        "first",
        r#"
            extern "C" int shared(void) { return 1; }
            extern "C" __attribute__((weak)) int soft(void) { return 2; }
        "#,
    );
    let second = compile_cpp(
        &dir,
        "second",
        r#"extern "C" int shared(void) { return 3; }"#,
    );
    let using = compile_cpp(
        &dir,
        "using",
        r#"
            extern "C" int shared(void);
            extern "C" __attribute__((weak)) int soft(void);
            extern "C" __attribute__((weak)) int maybe(void);
            extern "C" int missing_elsewhere(void);
            extern "C" int use(void) {
                return shared() + soft() + (maybe ? maybe() : 0) + missing_elsewhere();
            }
        "#,
    );
    let using_archive = archive(&dir, "libusing", &[using]);
    let first_archive = archive(&dir, "libfirst", &[first]);
    let second_archive = archive(&dir, "libsecond", &[second]);
    // Both discovery orders produce the same pair evidence.
    let forward: &[common::TargetSpec] = &[
        (
            "using",
            "STATIC_LIBRARY",
            &[using_archive.to_str().unwrap()],
        ),
        (
            "first",
            "STATIC_LIBRARY",
            &[first_archive.to_str().unwrap()],
        ),
        (
            "second",
            "STATIC_LIBRARY",
            &[second_archive.to_str().unwrap()],
        ),
    ];
    let reversed: &[common::TargetSpec] = &[
        (
            "second",
            "STATIC_LIBRARY",
            &[second_archive.to_str().unwrap()],
        ),
        (
            "first",
            "STATIC_LIBRARY",
            &[first_archive.to_str().unwrap()],
        ),
        (
            "using",
            "STATIC_LIBRARY",
            &[using_archive.to_str().unwrap()],
        ),
    ];
    for (tag, targets) in [("forward", forward), ("reversed", reversed)] {
        let dir = temp_dir(&format!("symbol-ambiguous-{tag}"));
        let dot = write_dot(
            &dir,
            concat!(
                "\"0\" [ label = \"using\", shape = octagon ];\n",
                "\"1\" [ label = \"first\", shape = octagon ];\n",
                "\"2\" [ label = \"second\", shape = octagon ];\n",
                "\"0\" -> \"1\"\n"
            ),
        );
        write_reply(&dir, &[("Debug", targets)]);
        let mut args = why_args(&dir);
        args.extend(["why", "using", "first"].map(str::to_owned));
        let refargs: Vec<&str> = args.iter().map(String::as_str).collect();
        let result = cli_with_input(dot.to_str().unwrap(), &refargs, 0);
        let evidence = &result["data"]["symbols"];
        assert_eq!(evidence["coverage"], "complete");
        assert_eq!(evidence["requested_provider"], "first");

        // The requested provider is one of two retained candidates; the
        // alternative outside the requested pair explains the ambiguity.
        let shared = reference(&result, "shared");
        assert_eq!(shared["resolution"], "ambiguous");
        assert_eq!(shared["requested_provider_candidate"], true);
        assert_eq!(shared["weak"], false);
        let provider_targets: Vec<&str> = shared["providers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|provider| provider["target"].as_str().unwrap())
            .collect();
        assert_eq!(provider_targets, ["first", "second"]);

        // A weakly defined provider stays visible as weak evidence.
        let soft = reference(&result, "soft");
        assert_eq!(soft["resolution"], "single_candidate");
        assert_eq!(soft["providers"].as_array().unwrap().len(), 1);
        assert_eq!(soft["providers"][0]["weak"], true);

        // A weak reference with no candidate is unresolved, not absent.
        let maybe = reference(&result, "maybe");
        assert_eq!(maybe["resolution"], "unresolved");
        assert_eq!(maybe["weak"], true);
        assert_eq!(maybe["providers"].as_array().unwrap().len(), 0);

        // A strong external reference with no candidate anywhere is also
        // reported at consumer scope without inventing a provider.
        let missing = reference(&result, "missing_elsewhere");
        assert_eq!(missing["resolution"], "unresolved");
        assert_eq!(missing["weak"], false);
        assert_eq!(missing["requested_provider_candidate"], false);
    }
}

#[test]
fn scan_gaps_cover_missing_unsupported_lto_and_mixed_members_doctor_agrees() {
    let dir = temp_dir("symbol-gaps");
    let good = compile_cpp(&dir, "good", r#"extern "C" int kept(void) { return 1; }"#);
    let using = compile_cpp(
        &dir,
        "using",
        r#"
            extern "C" int kept(void);
            extern "C" int use(void) { return kept(); }
        "#,
    );
    let from_archive = archive(&dir, "libfrom", &[using]);
    let broken_object = dir.join("broken.cpp.o");
    fs::write(&broken_object, b"\x7fELF truncated").unwrap();
    let mixed_archive = archive(&dir, "libmixed", &[good.clone(), broken_object]);
    let lto_object = dir.join("lto.cpp.o");
    let status = Command::new("cc")
        .args(["-flto", "-fno-fat-lto-objects", "-c"])
        .arg(dir.join("good.cpp"))
        .arg("-o")
        .arg(&lto_object)
        .status()
        .unwrap();
    if !status.success() {
        eprintln!("skipping opaque-LTO fixture: cc -flto unsupported");
        return;
    }
    let executable = dir.join("exe.cpp.o");
    let main_source = dir.join("main.cpp");
    fs::write(&main_source, "int main() { return 0; }").unwrap();
    let status = Command::new("c++")
        .arg(&main_source)
        .arg("-o")
        .arg(&executable)
        .status()
        .unwrap();
    assert!(status.success(), "c++ link failed");

    let dot = write_dot(
        &dir,
        concat!(
            "\"0\" [ label = \"from\", shape = octagon ];\n",
            "\"1\" [ label = \"mixed\", shape = octagon ];\n",
            "\"2\" [ label = \"lto\", shape = octagon ];\n",
            "\"3\" [ label = \"exe\", shape = octagon ];\n",
            "\"0\" -> \"1\"\n"
        ),
    );
    write_reply(
        &dir,
        &[(
            "Debug",
            &[
                (
                    "from",
                    "STATIC_LIBRARY",
                    &[from_archive.to_str().unwrap(), "libmissing.a"],
                ),
                (
                    "mixed",
                    "STATIC_LIBRARY",
                    &[mixed_archive.to_str().unwrap()],
                ),
                ("lto", "OBJECT_LIBRARY", &[lto_object.to_str().unwrap()]),
                ("exe", "OBJECT_LIBRARY", &[executable.to_str().unwrap()]),
            ],
        )],
    );
    let mut args = why_args(&dir);
    args.extend(["why", "from", "mixed"].map(str::to_owned));
    let refargs: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = cli_with_input(dot.to_str().unwrap(), &refargs, 0);
    let evidence = &result["data"]["symbols"];
    assert_eq!(evidence["coverage"], "partial");
    let codes = evidence_gap_codes(&result);
    // Missing inventory, one corrupt member beside a valid member, an opaque
    // LTO object and a linked executable all keep distinct identities.
    for expected in [
        "missing_artifact",
        "unreadable_member",
        "opaque_lto",
        "unsupported_format",
    ] {
        assert!(
            codes.contains(&expected),
            "expected gap {expected} in {codes:?}"
        );
    }
    // The valid member beside the corrupt one still provides evidence.
    assert_eq!(reference(&result, "kept")["resolution"], "single_candidate");
    assert_eq!(
        reference(&result, "kept")["providers"][0]["member"],
        "good.cpp.o"
    );
    let unreadable = evidence["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|gap| gap["code"] == "unreadable_member")
        .unwrap();
    assert!(
        unreadable["message"]
            .as_str()
            .unwrap()
            .contains("broken.cpp.o")
    );

    // Doctor surfaces the same requested scan diagnostics for the same tree.
    let doctor = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            dir.to_str().unwrap(),
            "--config",
            "Debug",
            "doctor",
        ],
        0,
    );
    let doctor_codes: Vec<&str> = doctor["data"]["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|gap| gap["code"].as_str().unwrap())
        .collect();
    for expected in [
        "missing_artifact",
        "unreadable_member",
        "opaque_lto",
        "unsupported_format",
    ] {
        assert!(
            doctor_codes.contains(&expected),
            "doctor expected gap {expected} in {doctor_codes:?}"
        );
    }
}

#[test]
fn coverage_distinguishes_complete_partial_and_omitted_scans() {
    let dir = temp_dir("symbol-coverage");
    let standalone = compile_cpp(
        &dir,
        "standalone",
        r#"extern "C" int local_only(void) { return 1; }"#,
    );
    let to_archive = archive(&dir, "libto", &[standalone]);
    let empty_archive = archive(&dir, "libempty", &[]);
    let dot = write_dot(
        &dir,
        concat!(
            "\"0\" [ label = \"from\", shape = octagon ];\n",
            "\"1\" [ label = \"to\", shape = octagon ];\n",
            "\"0\" -> \"1\"\n"
        ),
    );
    write_reply(
        &dir,
        &[(
            "Debug",
            &[
                ("from", "STATIC_LIBRARY", &[empty_archive.to_str().unwrap()]),
                ("to", "STATIC_LIBRARY", &[to_archive.to_str().unwrap()]),
            ],
        )],
    );

    // Complete scan with no matching references: empty, not numeric zero.
    let result = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            dir.to_str().unwrap(),
            "--config",
            "Debug",
            "why",
            "from",
            "to",
        ],
        0,
    );
    assert_eq!(result["data"]["symbols"]["coverage"], "complete");
    assert_eq!(result["data"]["symbols"]["gaps"], json!([]));
    assert_eq!(result["data"]["symbols"]["references"], json!([]));

    // Partial scan with no matching references: still no matches, but the
    // coverage fact is different.
    fs::remove_file(&empty_archive).unwrap();
    let partial = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            dir.to_str().unwrap(),
            "--config",
            "Debug",
            "why",
            "from",
            "to",
        ],
        0,
    );
    assert_eq!(partial["data"]["symbols"]["coverage"], "partial");
    assert_eq!(partial["data"]["symbols"]["references"], json!([]));
    assert!(evidence_gap_codes(&partial).contains(&"missing_artifact"));

    // Omitted scan: no binary evidence was requested at all.
    let omitted = cli_with_input(dot.to_str().unwrap(), &["why", "from", "to"], 0);
    assert!(omitted["data"].get("symbols").is_none());

    // Malformed selections still exit 2.
    cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            dir.to_str().unwrap(),
            "--config",
            "Nope",
            "why",
            "from",
            "to",
        ],
        2,
    );
}

#[test]
fn fat_lto_objects_keep_their_symbols_and_stay_scannable() {
    let dir = temp_dir("symbol-fat-lto");
    let provider = dir.join("provider.cpp.o");
    fs::write(
        dir.join("provider.cpp"),
        r#"extern "C" int fat_symbol(void) { return 1; }"#,
    )
    .unwrap();
    let status = Command::new("c++")
        .args(["-flto", "-ffat-lto-objects", "-c"])
        .arg(dir.join("provider.cpp"))
        .arg("-o")
        .arg(&provider)
        .status()
        .unwrap();
    if !status.success() {
        eprintln!("skipping fat-LTO fixture: c++ -flto -ffat-lto-objects unsupported");
        return;
    }
    let refer = compile_cpp(
        &dir,
        "refer",
        r#"
            extern "C" int fat_symbol(void);
            extern "C" int use(void) { return fat_symbol(); }
        "#,
    );
    let provider_archive = archive(&dir, "libprovider", &[provider]);
    let refer_archive = archive(&dir, "librefer", &[refer]);
    let dot = write_dot(
        &dir,
        concat!(
            "\"0\" [ label = \"refer\", shape = octagon ];\n",
            "\"1\" [ label = \"provider\", shape = octagon ];\n",
            "\"0\" -> \"1\"\n"
        ),
    );
    write_reply(
        &dir,
        &[(
            "Debug",
            &[
                (
                    "refer",
                    "STATIC_LIBRARY",
                    &[refer_archive.to_str().unwrap()],
                ),
                (
                    "provider",
                    "STATIC_LIBRARY",
                    &[provider_archive.to_str().unwrap()],
                ),
            ],
        )],
    );

    let result = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            dir.to_str().unwrap(),
            "--config",
            "Debug",
            "why",
            "refer",
            "provider",
        ],
        0,
    );
    let evidence = &result["data"]["symbols"];
    // A fat LTO object exposes its real symbol table: the reference resolves
    // and no opaque-LTO gap is recorded.
    assert_eq!(evidence["coverage"], "complete");
    assert_eq!(evidence["gaps"], json!([]));
    let fat = reference(&result, "fat_symbol");
    assert_eq!(fat["resolution"], "single_candidate");
    assert_eq!(fat["requested_provider_candidate"], true);
    assert_eq!(fat["providers"].as_array().unwrap().len(), 1);
    assert_eq!(fat["providers"][0]["target"], "provider");
    assert_eq!(fat["providers"][0]["member"], "provider.cpp.o");
}
