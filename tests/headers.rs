//! CLI integration tests for T10: header prerequisites from compiler
//! dependency files. Depfiles follow the documented GCC/Clang Make-style
//! subset; build trees are minimal generated File API reply trees in unique
//! temporary directories. One test compiles a real fixture with `cc -MD`.
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

mod common;
use common::{cli_with_input, temp_dir};

type HeaderTarget<'a> = (
    &'a str,
    &'a str,
    &'a [&'a str],
    &'a [&'a str],
    Option<(&'a str, &'a str)>,
);

/// Write a File API reply tree whose target replies carry source and path
/// metadata, as real codemodel-v2 target replies do.
/// `targets` is (name, type, artifacts, sources, (source_root, build_root)).
#[allow(clippy::too_many_arguments)]
fn write_headers_reply(root: &Path, config: &str, targets: &[HeaderTarget<'_>]) {
    let reply = root.join(".cmake/api/v1/reply");
    fs::create_dir_all(&reply).unwrap();
    let entries: Vec<String> = targets
        .iter()
        .map(|(name, kind, artifacts, sources, paths)| {
            let target_file = format!("target-{config}-{name}.json");
            let artifacts: Vec<String> = artifacts
                .iter()
                .map(|p| format!(r#"{{"path":"{p}"}}"#))
                .collect();
            let sources: Vec<String> = sources
                .iter()
                .map(|p| format!(r#"{{"path":"{p}"}}"#))
                .collect();
            let paths = paths
                .map(|(source, build)| {
                    format!(r#""paths":{{"source":"{source}","build":"{build}"}},"#)
                })
                .unwrap_or_default();
            fs::write(
                reply.join(&target_file),
                format!(
                    r#"{{"name":"{name}","type":"{kind}",{paths}"artifacts":[{}],"sources":[{}]}}"#,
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

fn write_dot(dir: &Path, targets: &[&str]) -> PathBuf {
    let mut dot = String::from("digraph \"fixture\" {\n");
    for target in targets {
        dot.push_str(&format!(
            "\"{target}\" [ label = \"{target}\", shape = octagon ];\n"
        ));
    }
    dot.push('}');
    let path = dir.join("targets.dot");
    fs::write(&path, dot).unwrap();
    path
}

fn header_counts(result: &Value) -> &Value {
    &result["data"]["headers"]["counts"]
}

#[test]
fn header_only_pair_has_evidence_and_zero_binary_references() {
    let work = temp_dir("header-only");
    let build = work.join("build");
    let depfiles = work.join("deps");
    fs::create_dir_all(&depfiles).unwrap();
    write_headers_reply(
        &build,
        "Debug",
        &[
            ("consumer", "EXECUTABLE", &[], &["/src/consumer.c"], None),
            (
                "provider",
                "STATIC_LIBRARY",
                &[],
                &["/inc/wrapper.h", "/inc/owned.h"],
                None,
            ),
        ],
    );
    // wrapper.h includes owned.h; both appear as prerequisites, the repeated
    // path collapses, the escaped continuation joins, and the empty phony
    // rule is ignored.
    fs::write(
        depfiles.join("consumer.d"),
        "/build/CMakeFiles/consumer.dir/consumer.c.o: /src/consumer.c /inc/wrapper.h \\\n  /inc/owned.h /inc/wrapper.h\n\nphony.o:\n",
    )
    .unwrap();
    let dot = write_dot(&work, &["consumer", "provider"]);

    let result = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "--depfiles",
            depfiles.to_str().unwrap(),
            "why",
            "consumer",
            "provider",
        ],
        0,
    );
    // The pair is not declared at all: header evidence stands alone and no
    // binary reference exists or is claimed.
    assert_eq!(result["data"]["relationship"], json!("unreachable"));
    let headers = &result["data"]["headers"];
    assert_eq!(headers["provenance"], json!("compiler_depfiles"));
    assert_eq!(
        header_counts(&result).clone(),
        json!({
            "depfiles": 1,
            "prerequisites": 2,
            "confirmed_pairs": 1,
            "ambiguous_references": 0,
            "unknown_references": 0
        })
    );
    let references = headers["references"].as_array().unwrap();
    assert_eq!(references.len(), 2);
    for reference in references {
        assert_eq!(reference["consumer"], json!("consumer"));
        assert_eq!(reference["consumer_source"], json!("/src/consumer.c"));
        assert_eq!(reference["direct_include"], json!(false));
        assert_eq!(reference["provenance"], json!("compiler_depfile"));
        assert_eq!(
            reference["ownership"],
            json!({"status": "known", "provider": "provider"})
        );
    }
    let prerequisites: Vec<&str> = references
        .iter()
        .map(|r| r["prerequisite"].as_str().unwrap())
        .collect();
    assert_eq!(prerequisites, ["/inc/owned.h", "/inc/wrapper.h"]);

    // A header-only relationship never invents a declared link: the DOT-only
    // cyclic behavior is unchanged.
    let plain = cli_with_input(dot.to_str().unwrap(), &["cycles"], 0);
    let with_headers = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "--depfiles",
            depfiles.to_str().unwrap(),
            "cycles",
        ],
        0,
    );
    assert_eq!(plain["data"], with_headers["data"]);
    // The input DOT is untouched.
    cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "--depfiles",
            depfiles.to_str().unwrap(),
            "why",
            "consumer",
            "provider",
        ],
        0,
    );
    assert!(fs::read_to_string(&dot).unwrap().starts_with("digraph"));
}

#[test]
fn escaped_spaces_generated_headers_malformed_and_missing_files_are_gaps() {
    let work = temp_dir("depfile-edge-cases");
    let build = work.join("build");
    let depfiles = work.join("deps");
    fs::create_dir_all(&depfiles).unwrap();
    write_headers_reply(
        &build,
        "Debug",
        &[
            ("consumer", "EXECUTABLE", &[], &["/src/with space.c"], None),
            (
                "provider",
                "STATIC_LIBRARY",
                &[],
                &["/inc/my header.h"],
                None,
            ),
        ],
    );
    fs::write(
        depfiles.join("consumer.d"),
        "/build/consumer.o: /src/with\\ space.c /inc/my\\ header.h \\\n  /build/generated.h\n",
    )
    .unwrap();
    fs::write(
        depfiles.join("broken.d"),
        "this line has no rule separator\n",
    )
    .unwrap();
    let dot = write_dot(&work, &["consumer", "provider"]);

    let result = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "--depfiles",
            depfiles.to_str().unwrap(),
            "why",
            "consumer",
            "provider",
        ],
        0,
    );
    let headers = &result["data"]["headers"];
    // The escaped-space header is owned and confirmed; the generated header
    // is an explicit unknown, never a silent gap in the pair counts.
    let references = headers["references"].as_array().unwrap();
    assert_eq!(references.len(), 2);
    assert_eq!(references[0]["prerequisite"], json!("/build/generated.h"));
    assert_eq!(references[0]["ownership"], json!({"status": "unknown"}));
    assert_eq!(references[1]["ownership"]["status"], json!("known"));
    assert_eq!(
        header_counts(&result).clone(),
        json!({
            "depfiles": 2,
            "prerequisites": 2,
            "confirmed_pairs": 1,
            "ambiguous_references": 0,
            "unknown_references": 1
        })
    );
    let codes: Vec<&str> = headers["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|gap| gap["code"].as_str().unwrap())
        .collect();
    assert!(
        codes.contains(&"malformed_depfile"),
        "malformed depfile must be reported: {codes:?}"
    );

    // A missing depfiles directory is a gap, not a crash or exit 2.
    let missing = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "--depfiles",
            work.join("no-such-dir").to_str().unwrap(),
            "doctor",
        ],
        0,
    );
    let codes: Vec<&str> = missing["data"]["headers"]["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|gap| gap["code"].as_str().unwrap())
        .collect();
    assert!(codes.contains(&"missing_depfiles_dir"), "{codes:?}");
    assert_eq!(missing["data"]["headers"]["requested"], json!(true));
}

#[test]
fn shared_header_cannot_be_attributed_to_one_provider() {
    let work = temp_dir("shared-header");
    let build = work.join("build");
    let depfiles = work.join("deps");
    fs::create_dir_all(&depfiles).unwrap();
    write_headers_reply(
        &build,
        "Debug",
        &[
            ("consumer", "EXECUTABLE", &[], &["/src/consumer.c"], None),
            ("first", "STATIC_LIBRARY", &[], &["/inc/shared.h"], None),
            ("second", "STATIC_LIBRARY", &[], &["/inc/shared.h"], None),
        ],
    );
    fs::write(
        depfiles.join("consumer.d"),
        "/build/consumer.o: /src/consumer.c /inc/shared.h\n",
    )
    .unwrap();
    let dot = write_dot(&work, &["consumer", "first", "second"]);

    let result = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "--depfiles",
            depfiles.to_str().unwrap(),
            "why",
            "consumer",
            "first",
        ],
        0,
    );
    let headers = &result["data"]["headers"];
    let references = headers["references"].as_array().unwrap();
    assert_eq!(references.len(), 1);
    assert_eq!(
        references[0]["ownership"],
        json!({"status": "ambiguous", "providers": ["first", "second"]})
    );
    // Ambiguous ownership stays visible but is never counted as confirmed.
    assert_eq!(
        header_counts(&result).clone(),
        json!({
            "depfiles": 1,
            "prerequisites": 1,
            "confirmed_pairs": 0,
            "ambiguous_references": 1,
            "unknown_references": 0
        })
    );

    let doctor = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "--depfiles",
            depfiles.to_str().unwrap(),
            "doctor",
        ],
        0,
    );
    assert_eq!(
        header_counts(&doctor).clone(),
        json!({
            "depfiles": 1,
            "prerequisites": 1,
            "confirmed_pairs": 0,
            "ambiguous_references": 1,
            "unknown_references": 0
        })
    );
}

#[test]
fn configurations_do_not_cross_contaminate_and_relative_sources_are_gaps() {
    let work = temp_dir("config-isolation");
    let build = work.join("build");
    let debug_deps = work.join("debug-deps");
    let release_deps = work.join("release-deps");
    fs::create_dir_all(&debug_deps).unwrap();
    fs::create_dir_all(&release_deps).unwrap();
    write_headers_reply(
        &build,
        "Debug",
        &[
            (
                "consumer",
                "EXECUTABLE",
                &[],
                &["/debug/consumer.c"],
                Some(("/debug", "/debug-build")),
            ),
            (
                "provider",
                "STATIC_LIBRARY",
                &[],
                &["/debug/debug_only.h"],
                Some(("/debug", "/debug-build")),
            ),
        ],
    );
    // Same build dir, different configuration: different source mapping and
    // a target that reports a relative source path, which cannot establish
    // ownership and must surface as an explicit gap.
    {
        let reply = build.join(".cmake/api/v1/reply");
        fs::write(
            reply.join("codemodel-v2.json"),
            r#"{"configurations":[
 {"name":"Debug","targets":[
   {"name":"consumer","jsonFile":"target-Debug-consumer.json"},
   {"name":"provider","jsonFile":"target-Debug-provider.json"}]},
 {"name":"Release","targets":[
   {"name":"consumer","jsonFile":"target-Release-consumer.json"},
   {"name":"provider","jsonFile":"target-Release-provider.json"}]}
]}"#,
        )
        .unwrap();
        fs::write(
            reply.join("target-Release-consumer.json"),
            r#"{"name":"consumer","type":"EXECUTABLE","artifacts":[],
                 "sources":[{"path":"consumer.c"}]}"#,
        )
        .unwrap();
        fs::write(
            reply.join("target-Release-provider.json"),
            r#"{"name":"provider","type":"STATIC_LIBRARY","artifacts":[],
                 "sources":[{"path":"/release/release_only.h"}]}"#,
        )
        .unwrap();
    }
    fs::write(
        debug_deps.join("consumer.d"),
        "/debug-build/consumer.o: /debug/consumer.c /debug/debug_only.h\n",
    )
    .unwrap();
    fs::write(
        release_deps.join("consumer.d"),
        "/release-build/consumer.o: /release/consumer.c /release/release_only.h\n",
    )
    .unwrap();
    let dot = write_dot(&work, &["consumer", "provider"]);

    let debug = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "--config",
            "Debug",
            "--depfiles",
            debug_deps.to_str().unwrap(),
            "why",
            "consumer",
            "provider",
        ],
        0,
    );
    let debug_refs = debug["data"]["headers"]["references"].as_array().unwrap();
    assert_eq!(debug_refs.len(), 1);
    assert_eq!(debug_refs[0]["prerequisite"], json!("/debug/debug_only.h"));
    assert_eq!(debug["data"]["headers"]["configuration"], json!("Debug"));

    let release = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "--config",
            "Release",
            "--depfiles",
            release_deps.to_str().unwrap(),
            "why",
            "consumer",
            "provider",
        ],
        0,
    );
    let headers = &release["data"]["headers"];
    // The Release TU could not be matched (its only source is relative) and
    // its header stays unknown; no Debug evidence leaks across configurations.
    assert_eq!(headers["configuration"], json!("Release"));
    assert_eq!(headers["references"], json!([]));
    assert_eq!(header_counts(&release)["confirmed_pairs"], json!(0));
    let codes: Vec<&str> = headers["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|gap| gap["code"].as_str().unwrap())
        .collect();
    assert!(
        codes.contains(&"unresolved_source_root"),
        "relative source paths must be an explicit gap: {codes:?}"
    );
}

#[test]
fn depfiles_require_build_dir_and_doctor_marks_scope() {
    let work = temp_dir("scope");
    let build = work.join("build");
    write_headers_reply(
        &build,
        "Debug",
        &[("consumer", "EXECUTABLE", &[], &[], None)],
    );
    let dot = write_dot(&work, &["consumer"]);
    let out = Command::new(env!("CARGO_BIN_EXE_libscope"))
        .args([
            "-i",
            dot.to_str().unwrap(),
            "--depfiles",
            work.join("deps").to_str().unwrap(),
            "doctor",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert!(error["error"].as_str().unwrap().contains("--build-dir"));

    let result = cli_with_input(dot.to_str().unwrap(), &["doctor"], 0);
    assert_eq!(result["data"]["headers"]["requested"], json!(false));
    assert_eq!(result["data"]["headers"]["counts"]["depfiles"], json!(0));
    assert_eq!(result["data"]["headers"]["gaps"], json!([]));
}

#[test]
fn compiler_generated_depfile_is_collected() {
    let cc = Command::new("cc").arg("--version").output();
    if cc.is_err() || !cc.unwrap().status.success() {
        eprintln!("skipping compiler-generated depfile fixture: no working cc");
        return;
    }
    let work = temp_dir("compiled");
    let build = work.join("build");
    let depfiles = build.join("deps");
    fs::create_dir_all(work.join("src")).unwrap();
    fs::create_dir_all(work.join("inc")).unwrap();
    fs::create_dir_all(&depfiles).unwrap();
    fs::write(work.join("src/consumer.c"), "#include \"wrapper.h\"\n").unwrap();
    fs::write(work.join("inc/wrapper.h"), "#include \"owned.h\"\n").unwrap();
    fs::write(work.join("inc/owned.h"), "\n").unwrap();

    let status = Command::new("cc")
        .args([
            "-MD",
            "-MF",
            "deps/consumer.d",
            "-I",
            "../inc",
            "-c",
            "../src/consumer.c",
            "-o",
            "consumer.o",
        ])
        .current_dir(&build)
        .status()
        .unwrap();
    if !status.success() {
        eprintln!("skipping compiler-generated depfile fixture: cc failed");
        return;
    }

    let src = work.join("src/consumer.c");
    let wrapper = work.join("inc/wrapper.h");
    let owned = work.join("inc/owned.h");
    write_headers_reply(
        &build,
        "Debug",
        &[
            (
                "consumer",
                "EXECUTABLE",
                &[],
                &[src.to_str().unwrap()],
                Some((work.join("src").to_str().unwrap(), build.to_str().unwrap())),
            ),
            (
                "provider",
                "STATIC_LIBRARY",
                &[],
                &[wrapper.to_str().unwrap(), owned.to_str().unwrap()],
                Some((work.join("inc").to_str().unwrap(), build.to_str().unwrap())),
            ),
        ],
    );
    let dot = write_dot(&work, &["consumer", "provider"]);

    let result = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "--depfiles",
            depfiles.to_str().unwrap(),
            "why",
            "consumer",
            "provider",
        ],
        0,
    );
    let headers = &result["data"]["headers"];
    assert_eq!(headers["counts"]["confirmed_pairs"], json!(1));
    let references = headers["references"].as_array().unwrap();
    let prerequisites: Vec<&str> = references
        .iter()
        .map(|r| r["prerequisite"].as_str().unwrap())
        .collect();
    // Both the directly included wrapper.h and the transitive owned.h appear
    // as prerequisites, without claiming a direct include of owned.h. The
    // system header the compiler injected stays visible as unknown ownership.
    assert_eq!(
        prerequisites,
        [
            owned.to_str().unwrap(),
            wrapper.to_str().unwrap(),
            "/usr/include/stdc-predef.h"
        ]
    );
    assert_eq!(references[2]["ownership"], json!({"status": "unknown"}));
    for reference in &references[..2] {
        assert_eq!(reference["consumer"], json!("consumer"));
        assert_eq!(reference["direct_include"], json!(false));
        assert_eq!(
            reference["ownership"],
            json!({"status": "known", "provider": "provider"})
        );
    }
    // Relative producer paths were normalized against the build root.
    let depfile = fs::read_to_string(depfiles.join("consumer.d")).unwrap();
    assert!(depfile.contains("../src/consumer.c"), "{depfile}");
}
