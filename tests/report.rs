//! CLI integration tests for T11: observed evidence beside ranked
//! recommendations, in both the `suggest` JSON and the self-contained
//! offline HTML report. The report embeds the same rows for identical
//! inputs; evidence is joined after ranking and never changes order or
//! scores.
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

mod common;
use common::{cli_with_input, dot, temp_dir, write_reply};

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

/// Extract and deserialize the single embedded graph-data JSON document.
fn graph_data(html: &str) -> Value {
    let marker = r#"<script type="application/json" id="graph-data">"#;
    let start = html.find(marker).unwrap();
    let rest = &html[start + marker.len()..];
    let end = rest.find("</script>").unwrap();
    serde_json::from_str(&rest[..end]).unwrap()
}

fn row_pairs(rows: &Value) -> Vec<(String, String)> {
    rows.as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["from"].as_str().unwrap().to_owned(),
                row["to"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn structural_rows(rows: &Value) -> Value {
    json!(
        rows.as_array()
            .unwrap()
            .iter()
            .map(|row| {
                json!({
                    "from": row["from"],
                    "to": row["to"],
                    "freed": row["freed"],
                    "shrink": row["shrink"],
                    "cyclic_targets_after": row["cyclic_targets_after"],
                    "largest_remaining_cyclic_size": row["largest_remaining_cyclic_size"],
                })
            })
            .collect::<Vec<_>>()
    )
}

/// Write a File API reply tree with per-target source metadata, as real
/// codemodel-v2 target replies carry, so header ownership is established.
fn write_sourced_reply(root: &Path, config: &str, targets: &[(&str, &str, &[&str], &[&str])]) {
    let reply = root.join(".cmake/api/v1/reply");
    fs::create_dir_all(&reply).unwrap();
    let entries: Vec<String> = targets
        .iter()
        .map(|(name, kind, artifacts, sources)| {
            let target_file = format!("target-{config}-{name}.json");
            let artifacts: Vec<String> = artifacts
                .iter()
                .map(|p| format!(r#"{{"path":"{p}"}}"#))
                .collect();
            let sources: Vec<String> = sources
                .iter()
                .map(|p| format!(r#"{{"path":"{p}"}}"#))
                .collect();
            fs::write(
                reply.join(&target_file),
                format!(
                    r#"{{"name":"{name}","type":"{kind}","artifacts":[{}],"sources":[{}]}}"#,
                    artifacts.join(","),
                    sources.join(",")
                ),
            )
            .unwrap();
            format!(r#"{{"name":"{name}","jsonFile":"{target_file}"}}"#)
        })
        .collect();
    fs::write(
        reply.join("codemodel-v2.json"),
        format!(
            r#"{{"configurations":[{{"name":"{config}","targets":[{}]}}]}}"#,
            entries.join(",")
        ),
    )
    .unwrap();
    fs::write(
        reply.join("index-1.json"),
        r#"{"reply":{"codemodel-v2":{"jsonFile":"codemodel-v2.json"}}}"#,
    )
    .unwrap();
}

/// a references `shared`, which both b and c define: the (a, b) row is
/// ambiguous with one observed reference, (b, c) observes zero references
/// with complete coverage.
fn ambiguous_cycle_fixture(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let work = temp_dir(tag);
    let build = work.join("build");
    let a = compile_cpp(
        &work,
        "a",
        "int shared();\nint use_a() { return shared(); }\n",
    );
    let b = compile_cpp(&work, "b", "int shared() { return 1; }\n");
    let c = compile_cpp(&work, "c", "int shared() { return 2; }\n");
    let liba = archive(&work, "liba", &[a]);
    let libb = archive(&work, "libb", &[b]);
    let libc = archive(&work, "libc", &[c]);
    write_reply(
        &build,
        &[(
            "Debug",
            &[
                ("a", "STATIC_LIBRARY", &[liba.to_str().unwrap()]),
                ("b", "STATIC_LIBRARY", &[libb.to_str().unwrap()]),
                ("c", "STATIC_LIBRARY", &[libc.to_str().unwrap()]),
            ],
        )],
    );
    let dot_path = work.join("targets.dot");
    fs::write(
        &dot_path,
        dot(
            &["a", "b", "c"],
            &[
                ("a", "b", "PRIVATE"),
                ("b", "c", "PRIVATE"),
                ("c", "a", "PRIVATE"),
            ],
        ),
    )
    .unwrap();
    (dot_path, build, libb)
}

#[test]
fn report_rows_match_suggest_for_complete_missing_ambiguous_and_unrequested() {
    let (dot_path, build, libb) = ambiguous_cycle_fixture("report-evidence");
    let input = dot_path.to_str().unwrap();
    let build_arg = build.to_str().unwrap();

    // Complete coverage with one ambiguous pair.
    let cli = cli_with_input(input, &["--build-dir", build_arg, "suggest", "a"], 0);
    let rows = &cli["data"]["rows"];
    let row = |from: &str, to: &str| {
        rows.as_array()
            .unwrap()
            .iter()
            .find(|row| row["from"] == from && row["to"] == to)
            .unwrap()
    };
    let evidence_ab = &row("a", "b")["evidence"];
    assert_eq!(evidence_ab["symbols"]["observed"], json!(1));
    assert_eq!(evidence_ab["symbols"]["ambiguous"], json!(1));
    assert_eq!(evidence_ab["symbols"]["unresolved"], json!(0));
    assert_eq!(evidence_ab["symbols"]["coverage"], json!("complete"));
    assert_eq!(evidence_ab["symbols"]["lower_bound"], json!(false));
    assert_eq!(evidence_ab["symbols"]["gaps"], json!([]));
    assert_eq!(evidence_ab["headers"], json!(null));
    assert_eq!(evidence_ab["estimated_effort"], json!(null));
    // b has no undefined references at all: zero observed is explicit and
    // differs from the unavailable (null) case.
    assert_eq!(row("b", "c")["evidence"]["symbols"]["observed"], json!(0));
    assert_eq!(
        row("b", "c")["evidence"]["symbols"]["coverage"],
        json!("complete")
    );

    // The enriched report embeds exactly the same rows for the same input.
    let report = temp_dir("report-evidence-out").join("enriched.html");
    let result = cli_with_input(
        input,
        &[
            "--build-dir",
            build_arg,
            "report",
            report.to_str().unwrap(),
            "--target",
            "a",
        ],
        0,
    );
    assert_eq!(result["data"]["report"], json!(report.to_str().unwrap()));
    let html = fs::read_to_string(&report).unwrap();
    let data = graph_data(&html);
    assert_eq!(data["suggest"]["rows"], cli["data"]["rows"]);

    // Missing evidence: a deleted artifact degrades coverage to partial;
    // counts become explicit lower bounds and ranking is untouched.
    fs::remove_file(&libb).unwrap();
    let cli_partial = cli_with_input(input, &["--build-dir", build_arg, "suggest", "a"], 0);
    let partial_rows = &cli_partial["data"]["rows"];
    let partial_ab = partial_rows
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["from"] == "a" && row["to"] == "b")
        .unwrap();
    assert_eq!(
        partial_ab["evidence"]["symbols"]["coverage"],
        json!("partial")
    );
    assert_eq!(
        partial_ab["evidence"]["symbols"]["lower_bound"],
        json!(true)
    );
    let codes: Vec<&str> = partial_ab["evidence"]["symbols"]["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|gap| gap["code"].as_str().unwrap())
        .collect();
    assert!(
        codes.contains(&"missing_artifact"),
        "deleted artifact must surface as a gap: {codes:?}"
    );
    // Evidence cannot change ranking: structural fields are identical.
    assert_eq!(
        structural_rows(partial_rows),
        structural_rows(&cli["data"]["rows"])
    );

    // Unrequested evidence serializes as null and the order and scores of
    // the evidence-disabled report still match plain `suggest`.
    let plain = cli_with_input(input, &["suggest", "a"], 0);
    for row in plain["data"]["rows"].as_array().unwrap() {
        assert_eq!(row["evidence"]["symbols"], json!(null));
        assert_eq!(row["evidence"]["headers"], json!(null));
    }
    let report_plain = temp_dir("report-evidence-out").join("plain-disabled.html");
    cli_with_input(
        input,
        &["report", report_plain.to_str().unwrap(), "--target", "a"],
        0,
    );
    let data_plain = graph_data(&fs::read_to_string(&report_plain).unwrap());
    assert_eq!(
        structural_rows(&data_plain["suggest"]["rows"]),
        structural_rows(&plain["data"]["rows"])
    );
    assert_eq!(
        data_plain["suggest"]["rows"][0]["evidence"]["symbols"],
        json!(null)
    );
}

#[test]
fn unresolved_symbol_references_surface_on_every_row_of_the_referrer() {
    // a references shared() (defined by b and c) and missing_fn() (defined
    // nowhere). The unresolved reference must be counted on a's row even
    // though it has no provider for the pair filter.
    let work = temp_dir("report-unresolved");
    let build = work.join("build");
    let a = compile_cpp(
        &work,
        "a",
        "int shared();\nint missing_fn();\nint use_a() { return shared() + missing_fn(); }\n",
    );
    let b = compile_cpp(&work, "b", "int shared() { return 1; }\n");
    let c = compile_cpp(&work, "c", "int shared() { return 2; }\n");
    let liba = archive(&work, "liba", &[a]);
    let libb = archive(&work, "libb", &[b]);
    let libc = archive(&work, "libc", &[c]);
    write_reply(
        &build,
        &[(
            "Debug",
            &[
                ("a", "STATIC_LIBRARY", &[liba.to_str().unwrap()]),
                ("b", "STATIC_LIBRARY", &[libb.to_str().unwrap()]),
                ("c", "STATIC_LIBRARY", &[libc.to_str().unwrap()]),
            ],
        )],
    );
    let dot_path = work.join("targets.dot");
    fs::write(
        &dot_path,
        dot(
            &["a", "b", "c"],
            &[
                ("a", "b", "PRIVATE"),
                ("b", "c", "PRIVATE"),
                ("c", "a", "PRIVATE"),
            ],
        ),
    )
    .unwrap();
    let input = dot_path.to_str().unwrap();

    // The raw evidence agrees: `why` sees missing_fn as unresolved.
    let why = cli_with_input(
        input,
        &["--build-dir", build.to_str().unwrap(), "why", "a", "b"],
        0,
    );
    let missing = why["data"]["symbols"]["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|reference| reference["symbol"]["readable"] == "missing_fn()")
        .expect("missing_fn must appear in why evidence");
    assert_eq!(missing["resolution"], json!("unresolved"));
    assert_eq!(missing["providers"], json!([]));

    let result = cli_with_input(
        input,
        &["--build-dir", build.to_str().unwrap(), "suggest", "a"],
        0,
    );
    let rows = result["data"]["rows"].as_array().unwrap();
    let row = |from: &str, to: &str| {
        rows.iter()
            .find(|row| row["from"] == from && row["to"] == to)
            .unwrap()
    };
    let symbols_ab = &row("a", "b")["evidence"]["symbols"];
    assert_eq!(symbols_ab["observed"], json!(1));
    assert_eq!(symbols_ab["ambiguous"], json!(1));
    assert_eq!(symbols_ab["unresolved"], json!(1));
    // Rows whose referrer has no unresolved references stay explicit zero.
    assert_eq!(row("b", "c")["evidence"]["symbols"]["unresolved"], json!(0));
    assert_eq!(row("c", "a")["evidence"]["symbols"]["unresolved"], json!(0));

    // The same count reaches the offline report.
    let report = work.join("unresolved.html");
    cli_with_input(
        input,
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "report",
            report.to_str().unwrap(),
            "--target",
            "a",
        ],
        0,
    );
    let data = graph_data(&fs::read_to_string(&report).unwrap());
    let report_ab = data["suggest"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["from"] == "a" && row["to"] == "b")
        .unwrap();
    assert_eq!(report_ab["evidence"]["symbols"]["unresolved"], json!(1));
}

#[test]
fn report_joins_header_prerequisite_evidence_per_pair() {
    let work = temp_dir("report-headers");
    let build = work.join("build");
    let depfiles = work.join("deps");
    fs::create_dir_all(&depfiles).unwrap();
    write_sourced_reply(
        &build,
        "Debug",
        &[
            ("a", "STATIC_LIBRARY", &[], &["/src/a.cpp"]),
            ("b", "STATIC_LIBRARY", &[], &["/inc/wrapper.h"]),
            ("c", "STATIC_LIBRARY", &[], &["/inc/owned.h"]),
        ],
    );
    fs::write(
        depfiles.join("a.d"),
        "/build/a.cpp.o: /src/a.cpp /inc/wrapper.h\n",
    )
    .unwrap();
    let dot_path = work.join("targets.dot");
    let input = dot_path.to_str().unwrap().to_owned();
    fs::write(
        &dot_path,
        dot(
            &["a", "b", "c"],
            &[
                ("a", "b", "PRIVATE"),
                ("b", "c", "PRIVATE"),
                ("c", "a", "PRIVATE"),
            ],
        ),
    )
    .unwrap();

    let report = work.join("with-headers.html");
    cli_with_input(
        &input,
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "--depfiles",
            depfiles.to_str().unwrap(),
            "report",
            report.to_str().unwrap(),
            "--target",
            "a",
        ],
        0,
    );
    let data = graph_data(&fs::read_to_string(&report).unwrap());
    let row = |from: &str, to: &str| {
        data["suggest"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["from"] == from && row["to"] == to)
            .unwrap()
            .clone()
    };
    let headers_ab = &row("a", "b")["evidence"]["headers"];
    assert_eq!(headers_ab["observed"], json!(1));
    assert_eq!(headers_ab["coverage"], json!("complete"));
    assert_eq!(headers_ab["lower_bound"], json!(false));
    assert_eq!(row("b", "c")["evidence"]["headers"]["observed"], json!(0));

    // Without --depfiles the header source is null, not zero.
    let report_plain = work.join("no-headers.html");
    cli_with_input(
        &input,
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "report",
            report_plain.to_str().unwrap(),
            "--target",
            "a",
        ],
        0,
    );
    let data_plain = graph_data(&fs::read_to_string(&report_plain).unwrap());
    for row in data_plain["suggest"]["rows"].as_array().unwrap() {
        assert_eq!(row["evidence"]["headers"], json!(null));
    }
}

#[test]
fn report_escapes_untrusted_names_and_needs_no_network() {
    let work = temp_dir("report-escaping");
    let dot_path = work.join("targets.dot");
    let evil = "evil</script><script>alert(1)</script>";
    // The CMake DOT dialect allows backslash-escaped label characters; the
    // backslash survives into the decoded target name.
    let quoted = r#"quo\"te·☃"#;
    fs::write(
        &dot_path,
        concat!(
            "digraph \"fixture\" {\n",
            "\"ok\" [ label = \"ok\", shape = octagon ];\n",
            "\"evil\" [ label = \"evil</script><script>alert(1)</script>\", shape = octagon ];\n",
            "\"q\" [ label = \"quo\\\"te·☃\", shape = octagon ];\n",
            "\"ok\" -> \"evil\"\n",
            "\"evil\" -> \"q\"\n",
            "\"q\" -> \"ok\"\n",
            "}",
        ),
    )
    .unwrap();
    let report = work.join("escaped.html");
    cli_with_input(
        dot_path.to_str().unwrap(),
        &["report", report.to_str().unwrap(), "--target", "ok"],
        0,
    );
    let html = fs::read_to_string(&report).unwrap();

    // Exactly one graph-data document and no injected live script.
    assert_eq!(html.matches(r#"id="graph-data""#).count(), 1);
    assert!(!html.contains("<script>alert"));
    // The report is fully offline: no remote resource is ever fetched.
    assert!(!html.contains("http://"), "{html}");
    assert!(!html.contains("https://"), "{html}");

    let data = graph_data(&html);
    let names: Vec<&str> = data["nodes"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert!(names.contains(&evil), "{names:?}");
    assert!(names.contains(&quoted), "{names:?}");
    // Embedded recommendation rows carry the exact decoded names; rows are
    // ordered by canonical (from, to), so `evil` sorts first.
    assert_eq!(
        row_pairs(&data["suggest"]["rows"]),
        vec![
            (evil.to_owned(), quoted.to_owned()),
            ("ok".to_owned(), evil.to_owned()),
            (quoted.to_owned(), "ok".to_owned()),
        ]
    );
}

#[test]
fn report_failure_leaves_existing_file_and_plain_report_is_unchanged() {
    let work = temp_dir("report-failure");
    let dot_path = work.join("targets.dot");
    fs::write(
        &dot_path,
        dot(&["a", "b"], &[("a", "b", "PRIVATE"), ("b", "a", "PRIVATE")]),
    )
    .unwrap();
    let input = dot_path.to_str().unwrap();

    // An unknown target fails before any file is created.
    let existing = work.join("existing.html");
    fs::write(&existing, "sentinel").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_libscope"))
        .args([
            "-i",
            input,
            "report",
            existing.to_str().unwrap(),
            "--target",
            "missing",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert!(error["error"].as_str().unwrap().contains("unknown target"));
    assert_eq!(fs::read_to_string(&existing).unwrap(), "sentinel");

    // The no-overwrite rule still protects an existing file.
    let out = Command::new(env!("CARGO_BIN_EXE_libscope"))
        .args(["-i", input, "report", existing.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(fs::read_to_string(&existing).unwrap(), "sentinel");

    // A plain DOT-only report still loads, embeds cycles and carries no
    // suggest section.
    let plain = work.join("plain.html");
    cli_with_input(input, &["report", plain.to_str().unwrap()], 0);
    let html = fs::read_to_string(&plain).unwrap();
    let data = graph_data(&html);
    assert!(data.get("suggest").is_none());
    assert_eq!(data["cycles"][0]["members"], json!(["a", "b"]));
}
