//! CLI integration tests for doctor: CMake File API selection and artifact
//! coverage. Build trees are minimal generated reply trees in unique
//! temporary directories; nothing runs CMake here.
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

mod common;
use common::cli_with_input;

const DOT: &str = concat!(
    "\"node0\" [ label = \"client\", shape = octagon ];\n",
    "\"node1\" [ label = \"config\", shape = octagon ];\n",
    "\"node2\" [ label = \"iface\", shape = pentagon ];\n",
    "\"node0\" -> \"node1\"\n"
);

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("libscope-doctor-{}-{}", std::process::id(), tag));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_dot(tag: &str) -> PathBuf {
    let dir = temp_dir(tag);
    let dot = dir.join("targets.dot");
    fs::write(&dot, DOT).unwrap();
    dot
}

type TargetSpec<'a> = (&'a str, &'a str, &'a [&'a str]);

/// Write a minimal File API reply tree: one index, one codemodel referencing
/// per-target replies. `configs` is (config name, [(target name, cmake type,
/// [artifact paths])]).
fn write_reply(root: &Path, configs: &[(&str, &[TargetSpec<'_>])]) {
    let reply = root.join(".cmake/api/v1/reply");
    fs::create_dir_all(&reply).unwrap();
    let mut codemodel_targets = Vec::new();
    for (config, targets) in configs {
        let entries: Vec<String> = targets
            .iter()
            .map(|(name, kind, artifacts)| {
                let target_file = format!("target-{config}-{name}.json");
                let artifacts: Vec<String> = artifacts
                    .iter()
                    .map(|p| format!(r#"{{"path":"{p}"}}"#))
                    .collect();
                fs::write(
                    reply.join(&target_file),
                    format!(
                        r#"{{"name":"{name}","type":"{kind}","artifacts":[{}]}}"#,
                        artifacts.join(",")
                    ),
                )
                .unwrap();
                format!(r#"{{"name":"{name}","jsonFile":"{target_file}"}}"#)
            })
            .collect();
        codemodel_targets.push(format!(
            r#"{{"name":"{config}","targets":[{}]}}"#,
            entries.join(",")
        ));
    }
    fs::write(
        reply.join("codemodel-v2.json"),
        format!(r#"{{"configurations":[{}]}}"#, codemodel_targets.join(",")),
    )
    .unwrap();
    fs::write(
        reply.join("index-1.json"),
        r#"{"reply":{"codemodel-v2":{"jsonFile":"codemodel-v2.json"}}}"#,
    )
    .unwrap();
}

fn codes(result: &Value) -> Vec<&str> {
    result["data"]["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["code"].as_str().unwrap())
        .collect()
}

#[test]
fn doctor_dot_only_has_no_binary_warnings() {
    let dot = write_dot("dot-only");
    let result = cli_with_input(dot.to_str().unwrap(), &["doctor"], 0);
    assert_eq!(
        result["data"]["scope"],
        json!({"dot": "requested", "binary": "not_requested"})
    );
    assert!(result["data"]["configuration"].is_null());
    assert_eq!(result["data"]["gaps"], json!([]));
    // The input file is untouched and declared links survive.
    assert_eq!(fs::read_to_string(&dot).unwrap(), DOT);
    let before = cli_with_input(dot.to_str().unwrap(), &["graph"], 0);
    cli_with_input(dot.to_str().unwrap(), &["doctor"], 0);
    let after = cli_with_input(dot.to_str().unwrap(), &["graph"], 0);
    assert_eq!(before["data"], after["data"]);
}

#[test]
fn doctor_config_selection_never_cross_contaminates() {
    let build = temp_dir("select");
    write_reply(
        &build,
        &[
            (
                "Debug",
                &[
                    ("config", "STATIC_LIBRARY", &["libconfigd.a"]),
                    ("client", "STATIC_LIBRARY", &["libclientd.a"]),
                    ("iface", "INTERFACE_LIBRARY", &[]),
                ],
            ),
            (
                "Release",
                &[
                    ("config", "STATIC_LIBRARY", &["libconfig.a"]),
                    ("client", "STATIC_LIBRARY", &["libclient.a"]),
                    ("iface", "INTERFACE_LIBRARY", &[]),
                ],
            ),
        ],
    );
    // Only the Debug archives exist on disk.
    fs::write(build.join("libconfigd.a"), b"!<arch>\n").unwrap();
    fs::write(build.join("libclientd.a"), b"!<arch>\n").unwrap();
    let dot = write_dot("select");

    let debug = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "--config",
            "Debug",
            "doctor",
        ],
        0,
    );
    assert_eq!(debug["data"]["configuration"], "Debug");
    assert_eq!(
        debug["data"]["targets"]["config"]["artifacts"],
        json!([{"path": build.join("libconfigd.a").to_str().unwrap(), "state": "present"}])
    );
    assert_eq!(codes(&debug), Vec::<&str>::new());

    let release = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "--config",
            "Release",
            "doctor",
        ],
        0,
    );
    assert_eq!(release["data"]["configuration"], "Release");
    assert_eq!(
        release["data"]["targets"]["config"]["artifacts"],
        json!([{"path": build.join("libconfig.a").to_str().unwrap(), "state": "missing"}])
    );
    assert_eq!(codes(&release), ["missing_artifact", "missing_artifact"]);

    // Ambiguous and unknown selections fail with exit 2.
    let error = cli_with_input(
        dot.to_str().unwrap(),
        &["--build-dir", build.to_str().unwrap(), "doctor"],
        2,
    );
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("multiple configurations")
    );
    let error = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            build.to_str().unwrap(),
            "--config",
            "Nope",
            "doctor",
        ],
        2,
    );
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("unknown configuration 'Nope'")
    );

    // A lone empty configuration name is accepted.
    let empty = temp_dir("empty-config");
    write_reply(
        &empty,
        &[("", &[("config", "STATIC_LIBRARY", &["libconfig.a"])])],
    );
    let result = cli_with_input(
        dot.to_str().unwrap(),
        &[
            "--build-dir",
            empty.to_str().unwrap(),
            "--config",
            "",
            "doctor",
        ],
        0,
    );
    assert_eq!(result["data"]["configuration"], "");
}

#[test]
fn doctor_coverage_gaps_are_structured_and_actionable() {
    let dot = write_dot("gaps");
    // An explicit configuration requires a build directory.
    let no_dir = cli_with_input(dot.to_str().unwrap(), &["--config", "Debug", "doctor"], 2);
    assert!(no_dir["error"].as_str().unwrap().contains("--build-dir"));

    // Empty build directory: no File API reply at all.
    let empty = temp_dir("empty-build");
    let result = cli_with_input(
        dot.to_str().unwrap(),
        &["--build-dir", empty.to_str().unwrap(), "doctor"],
        0,
    );
    assert_eq!(codes(&result), ["no_file_api_reply"]);
    assert!(
        result["data"]["gaps"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("codemodel-v2")
    );

    // Malformed index reply.
    let malformed = temp_dir("malformed");
    let reply = malformed.join(".cmake/api/v1/reply");
    fs::create_dir_all(&reply).unwrap();
    fs::write(reply.join("index-1.json"), "{not json").unwrap();
    let result = cli_with_input(
        dot.to_str().unwrap(),
        &["--build-dir", malformed.to_str().unwrap(), "doctor"],
        0,
    );
    assert_eq!(codes(&result), ["malformed_reply"]);

    // Index without a codemodel-v2 reference.
    let incomplete = temp_dir("incomplete");
    let reply = incomplete.join(".cmake/api/v1/reply");
    fs::create_dir_all(&reply).unwrap();
    fs::write(reply.join("index-1.json"), r#"{"reply":{}}"#).unwrap();
    let result = cli_with_input(
        dot.to_str().unwrap(),
        &["--build-dir", incomplete.to_str().unwrap(), "doctor"],
        0,
    );
    assert_eq!(codes(&result), ["incomplete_reply"]);

    // Referenced target reply is absent: a coverage gap, not an invented path.
    // The affected DOT target is also reported as unmatched.
    let absent = temp_dir("absent");
    write_reply(
        &absent,
        &[("Debug", &[("config", "STATIC_LIBRARY", &["libconfig.a"])])],
    );
    fs::write(
        absent.join(".cmake/api/v1/reply/target-Debug-config.json"),
        "{bad",
    )
    .unwrap();
    let result = cli_with_input(
        dot.to_str().unwrap(),
        &["--build-dir", absent.to_str().unwrap(), "doctor"],
        0,
    );
    let codes = codes(&result);
    assert!(codes.contains(&"missing_target_reply"));
    assert!(codes.contains(&"unmatched_dot_target"));
}

#[test]
fn doctor_matches_targets_and_reports_all_gap_kinds() {
    use std::os::unix::fs::PermissionsExt;

    let dot = {
        let mut dot = DOT.to_owned();
        dot.push_str(
            "\"node3\" [ label = \"obj\", shape = hexagon ];\n\"node4\" [ label = \"sealed\", shape = octagon ];\n",
        );
        let dir = temp_dir("full-dot");
        let path = dir.join("targets.dot");
        fs::write(&path, dot).unwrap();
        path
    };
    let build = temp_dir("full");
    let absolute = build.join("abs-libclient.a");
    let unreadable = build.join("libsealed.a");
    write_reply(
        &build,
        &[(
            "Debug",
            &[
                ("config", "STATIC_LIBRARY", &["libconfig.a"]),
                ("iface", "INTERFACE_LIBRARY", &[]),
                ("extra", "STATIC_LIBRARY", &["libextra.a"]),
                ("obj", "OBJECT_LIBRARY", &["obj.o"]),
                ("sealed", "STATIC_LIBRARY", &["libsealed.a"]),
                (
                    "client",
                    "STATIC_LIBRARY",
                    &[absolute.to_str().unwrap(), "libconfig.a", "libmissing.a"],
                ),
            ],
        )],
    );
    fs::write(build.join("libconfig.a"), b"!<arch>\n").unwrap();
    fs::write(&absolute, b"!<arch>\n").unwrap();
    fs::write(&unreadable, b"!<arch>\n").unwrap();
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    // If chmod cannot make the file unreadable (e.g. running as root), the
    // sealed artifact reads as present and no unreadable gap is expected.
    let sealed_unreadable = fs::File::open(&unreadable).is_err();

    let result = cli_with_input(
        dot.to_str().unwrap(),
        &["--build-dir", build.to_str().unwrap(), "doctor"],
        0,
    );
    let mut expected = vec![
        "ambiguous_mapping",
        "missing_artifact",
        "unmatched_build_target",
        "unsupported_kind",
    ];
    if sealed_unreadable {
        expected.push("unreadable_artifact");
    }
    expected.sort_unstable();
    let mut actual = codes(&result);
    actual.sort_unstable();
    assert_eq!(actual, expected);
    for gap in result["data"]["gaps"].as_array().unwrap() {
        assert!(gap["hint"].as_str().unwrap().len() > 10);
    }
    // Interface targets have no expected archive and produce no gap.
    assert_eq!(
        result["data"]["targets"]["iface"],
        json!({"build_kind": "interface_library", "artifacts": []})
    );
    // Absolute artifact paths are used as-is; relative ones resolve against
    // the build root; multiple artifacts per target are retained.
    let artifacts = result["data"]["targets"]["client"]["artifacts"]
        .as_array()
        .unwrap();
    assert_eq!(artifacts[0]["path"], json!(absolute.to_str().unwrap()));
    assert_eq!(artifacts[0]["state"], "present");
    assert_eq!(
        artifacts[1]["path"],
        json!(build.join("libconfig.a").to_str().unwrap())
    );
    assert_eq!(artifacts[1]["state"], "present");
    assert_eq!(
        artifacts[2]["path"],
        json!(build.join("libmissing.a").to_str().unwrap())
    );
    assert_eq!(artifacts[2]["state"], "missing");
    if sealed_unreadable {
        fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o644)).unwrap();
    }
}
