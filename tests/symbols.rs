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
fn corrupt_requested_artifact_fails_instead_of_empty_evidence() {
    let dir = temp_dir("symbol-corrupt");
    let corrupt = dir.join("libcorrupt.a");
    fs::write(&corrupt, b"not an archive").unwrap();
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
                ("from", "STATIC_LIBRARY", &[corrupt.to_str().unwrap()]),
                ("to", "STATIC_LIBRARY", &[]),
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
            "from",
            "to",
        ],
        2,
    );
    let error = result["error"].as_str().unwrap();
    assert!(error.contains(corrupt.to_str().unwrap()), "{error}");
    assert!(error.contains("identify artifact format"), "{error}");
}
