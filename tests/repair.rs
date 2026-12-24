//! T6 CLI integration tests: cycle-repair gate statuses and the missing
//! archive negative control. The full compiled walkthrough lives in
//! tests/repair.sh; these tests keep the same externally observable behavior
//! inside `cargo test` with local fixtures and no CMake invocation.

use serde_json::json;
use std::fs;
use std::path::PathBuf;

mod common;
use common::{cli_with_input, temp_dir, write_reply};

/// config -> parser -> logging -> config, plus client -> parser.
fn cycle_dot(tag: &str) -> PathBuf {
    let dir = temp_dir(tag);
    let dot = dir.join("targets.dot");
    fs::write(
        &dot,
        concat!(
            "\"node0\" [ label = \"config\", shape = octagon ];\n",
            "\"node1\" [ label = \"parser\", shape = octagon ];\n",
            "\"node2\" [ label = \"logging\", shape = octagon ];\n",
            "\"node3\" [ label = \"client\", shape = octagon ];\n",
            "\"node0\" -> \"node1\"\n",
            "\"node1\" -> \"node2\"\n",
            "\"node2\" -> \"node0\"\n",
            "\"node3\" -> \"node1\"\n",
        ),
    )
    .unwrap();
    dot
}

#[test]
fn simulated_repair_gate_passes_but_input_graph_keeps_the_cycle() {
    let dot = cycle_dot("sim-gate");
    let dot = dot.to_str().unwrap();

    // The original graph fails the cycle gate with the full group on stdout.
    let original = cli_with_input(dot, &["cycles", "--fail"], 1);
    assert_eq!(
        original["data"]["cycles"][0]["members"],
        json!(["config", "logging", "parser"])
    );

    // Simulating the repair turns the gate green and reports the removal.
    let simulated = cli_with_input(
        dot,
        &["--without", "config", "parser", "cycles", "--fail"],
        0,
    );
    assert_eq!(simulated["data"]["cycles"], json!([]));
    assert_eq!(simulated["without"], json!([["config", "parser"]]));

    // The simulation is in memory only: the declared cycle and edge survive.
    let after = cli_with_input(dot, &["cycles", "--fail"], 1);
    assert_eq!(after["data"], original["data"]);
    let graph = cli_with_input(dot, &["graph"], 0);
    assert!(
        graph["data"]["edges"]
            .as_array()
            .unwrap()
            .contains(&json!(["config", "parser", "PUBLIC"]))
    );
    // The input file itself is untouched.
    assert!(
        fs::read_to_string(dot)
            .unwrap()
            .contains("\"node0\" -> \"node1\"")
    );
}

#[test]
fn missing_requested_archive_stays_partial_and_preserves_the_declared_relation() {
    let dir = temp_dir("missing-archive");
    let dot = dir.join("targets.dot");
    fs::write(
        &dot,
        concat!(
            "\"node0\" [ label = \"config\", shape = octagon ];\n",
            "\"node1\" [ label = \"client\", shape = octagon ];\n",
            "\"node0\" -> \"node1\"\n",
        ),
    )
    .unwrap();
    let dot = dot.to_str().unwrap();

    let build = temp_dir("missing-archive-build");
    write_reply(
        &build,
        &[(
            "Debug",
            &[
                ("config", "STATIC_LIBRARY", &["libconfig.a"]),
                ("client", "STATIC_LIBRARY", &["libclient.a"]),
            ],
        )],
    );
    // Only the consumer archive was compiled; the provider is still missing.
    fs::write(build.join("libconfig.a"), b"!<arch>\n").unwrap();
    let build = build.to_str().unwrap();

    let doctor = cli_with_input(dot, &["--build-dir", build, "doctor"], 0);
    assert_eq!(doctor["data"]["scope"]["binary"], "requested");
    let codes: Vec<_> = doctor["data"]["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["missing_artifact"]);

    // A missing archive never becomes a confident zero: the declared link is
    // still reported, scopes survive and the symbol scan is merely partial.
    let why = cli_with_input(dot, &["--build-dir", build, "why", "config", "client"], 0);
    assert_eq!(why["data"]["relationship"], "direct");
    assert_eq!(
        why["data"]["scopes"],
        json!([{"from": "config", "scopes": ["PUBLIC"], "to": "client"}])
    );
    assert_eq!(why["data"]["symbols"]["coverage"], "partial");
    let gaps: Vec<_> = why["data"]["symbols"]["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["code"].as_str().unwrap())
        .collect();
    assert!(gaps.contains(&"missing_artifact"));
    assert!(why["data"].get("removal_safe").is_none());
}
