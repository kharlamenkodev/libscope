//! CLI integration tests for `simulate`, cross-checked against an
//! independent oracle: a second DOT export without the removed pair, run
//! through the plain `cycles` command and restricted to the original
//! member set.
use serde_json::{Value, json};
use std::fs;

mod common;
use common::{cli_with_input, temp_dir};

/// Render a minimal CMake DOT dialect fixture. Node IDs equal target
/// names; `scopes` repeats a pair once per declared scope.
fn dot(targets: &[&str], edges: &[(&str, &str, &str)]) -> String {
    let mut out = String::from("digraph \"fixture\" {\n");
    for target in targets {
        out.push_str(&format!(
            "\"{target}\" [ label = \"{target}\", shape = octagon ];\n"
        ));
    }
    for (from, to, scope) in edges {
        let style = match *scope {
            "PRIVATE" => "dotted",
            "INTERFACE" => "dashed",
            _ => "solid",
        };
        out.push_str(&format!(
            "\"{from}\" -> \"{to}\" [ style = {style} ] // {from} -> {to} ({scope})\n"
        ));
    }
    out.push('}');
    out
}

fn without_pair<'a>(
    edges: &'a [(&'a str, &'a str, &'a str)],
    from: &str,
    to: &str,
) -> Vec<(&'a str, &'a str, &'a str)> {
    edges
        .iter()
        .copied()
        .filter(|(a, b, _)| !(*a == from && *b == to))
        .collect()
}

/// Run `cycles` on a freshly written DOT file (already without the removed
/// pair) and return the groups whose members all lie inside `members`, as
/// (members, links) pairs.
fn oracle(targets: &[&str], edges: &[(&str, &str, &str)], members: &[&str]) -> Vec<Value> {
    let path = temp_dir("oracle").join("targets.dot");
    fs::write(&path, dot(targets, edges)).unwrap();
    let cycles = cli_with_input(path.to_str().unwrap(), &["cycles"], 0)["data"]["cycles"]
        .as_array()
        .unwrap()
        .clone();
    cycles
        .into_iter()
        .filter(|g| {
            g["members"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| members.contains(&m.as_str().unwrap()))
        })
        .map(|g| json!({"members": g["members"], "links": g["links"]}))
        .collect()
}

/// Assert the optimized `simulate` residual groups match the full-graph
/// oracle and that the reported after-counts are consistent.
fn assert_matches_oracle(
    result: &Value,
    targets: &[&str],
    edges: &[(&str, &str, &str)],
    members: &[&str],
) {
    let expected = oracle(targets, edges, members);
    assert_eq!(result["data"]["after"], json!(expected));
    let after = result["data"]["after"].as_array().unwrap();
    assert_eq!(
        result["data"]["cyclic_targets_after"],
        after
            .iter()
            .map(|g| g["members"].as_array().unwrap().len())
            .sum::<usize>()
    );
    assert_eq!(
        result["data"]["largest_remaining_cyclic_size"],
        after
            .iter()
            .map(|g| g["members"].as_array().unwrap().len())
            .max()
            .unwrap_or(0)
    );
    assert_eq!(
        result["data"]["remaining_cyclic_links"],
        after
            .iter()
            .map(|g| g["links"].as_u64().unwrap())
            .sum::<u64>()
    );
}

#[test]
fn demo_config_removal_breaks_cycle_and_self_loop_removal() {
    let result = cli_with_input("tests/targets.dot", &["simulate", "config", "parser"], 0);
    assert_eq!(result["data"]["from"], "config");
    assert_eq!(result["data"]["to"], "parser");
    assert_eq!(result["data"]["removed_scopes"], json!(["PRIVATE"]));
    assert_eq!(
        result["data"]["before"]["members"],
        json!(["config", "logging", "parser"])
    );
    assert_eq!(result["data"]["before"]["links"], 3);
    assert_eq!(result["data"]["cyclic_targets_before"], 3);
    assert_eq!(result["data"]["cyclic_targets_after"], 0);
    assert_eq!(result["data"]["after"], json!([]));
    assert_eq!(result["data"]["largest_remaining_cyclic_size"], 0);
    assert_eq!(result["data"]["remaining_cyclic_links"], 0);

    // The sole self-loop disappears the same way.
    let self_link = cli_with_input(
        "tests/fixtures/scopes.dot",
        &["simulate", "plugin", "plugin"],
        0,
    );
    assert_eq!(self_link["data"]["before"]["members"], json!(["plugin"]));
    assert_eq!(self_link["data"]["before"]["links"], 1);
    assert_eq!(self_link["data"]["cyclic_targets_before"], 1);
    assert_eq!(self_link["data"]["cyclic_targets_after"], 0);
}

#[test]
fn unrelated_group_stays_outside_the_result() {
    let bytes_before = fs::read("tests/fixtures/scopes.dot").unwrap();
    let result = cli_with_input(
        "tests/fixtures/scopes.dot",
        &["simulate", "config", "parser"],
        0,
    );
    // The plugin self-loop is a real cycle elsewhere but outside the
    // original member set, so the result stays empty.
    assert_eq!(result["data"]["cyclic_targets_before"], 3);
    assert_eq!(result["data"]["after"], json!([]));
    assert_matches_oracle(
        &result,
        &["client", "config", "logging", "parser", "plugin"],
        &[
            ("client", "parser", "PUBLIC"),
            ("client", "parser", "INTERFACE"),
            ("parser", "logging", "PRIVATE"),
            ("logging", "config", "PUBLIC"),
            ("plugin", "plugin", "PUBLIC"),
        ],
        &["config", "logging", "parser"],
    );
    // The unrelated group and the input bytes are untouched.
    let cycles = cli_with_input("tests/fixtures/scopes.dot", &["cycles"], 0);
    assert_eq!(cycles["data"]["cycles"].as_array().unwrap().len(), 2);
    assert_eq!(fs::read("tests/fixtures/scopes.dot").unwrap(), bytes_before);
}

#[test]
fn split_into_two_groups_and_surviving_alternate_path() {
    let targets = &["a", "b", "c", "d"];
    let edges: &[(&str, &str, &str)] = &[
        ("a", "b", "PRIVATE"),
        ("b", "a", "PRIVATE"),
        ("c", "d", "PRIVATE"),
        ("d", "c", "PRIVATE"),
        ("b", "c", "PRIVATE"),
        ("d", "a", "PRIVATE"),
    ];
    let path = temp_dir("split").join("targets.dot");
    fs::write(&path, dot(targets, edges)).unwrap();
    let result = cli_with_input(path.to_str().unwrap(), &["simulate", "b", "c"], 0);

    assert_eq!(
        result["data"]["before"]["members"],
        json!(["a", "b", "c", "d"])
    );
    assert_eq!(result["data"]["before"]["links"], 6);
    // Removing b -> c leaves A <-> B and C <-> D.
    assert_eq!(
        result["data"]["after"],
        json!([
            {"members": ["a", "b"], "links": 2},
            {"members": ["c", "d"], "links": 2}
        ])
    );
    assert_eq!(result["data"]["cyclic_targets_after"], 4);
    assert_eq!(result["data"]["largest_remaining_cyclic_size"], 2);
    assert_eq!(result["data"]["remaining_cyclic_links"], 4);
    assert_matches_oracle(&result, targets, &without_pair(edges, "b", "c"), targets);

    // An alternate path keeps the original group intact.
    let mut bridged = edges.to_vec();
    bridged.push(("b", "d", "PRIVATE"));
    let path = temp_dir("split-bridged").join("targets.dot");
    fs::write(&path, dot(targets, &bridged)).unwrap();
    let result = cli_with_input(path.to_str().unwrap(), &["simulate", "b", "c"], 0);
    assert_eq!(
        result["data"]["after"],
        json!([{"members": ["a", "b", "c", "d"], "links": 6}])
    );
    assert_eq!(result["data"]["cyclic_targets_after"], 4);
    assert_eq!(result["data"]["largest_remaining_cyclic_size"], 4);
    assert_matches_oracle(&result, targets, &without_pair(&bridged, "b", "c"), targets);
}

#[test]
fn duplicate_scopes_disappear_together_and_input_is_unchanged() {
    let targets = &["x", "y"];
    let edges: &[(&str, &str, &str)] = &[
        ("x", "y", "PUBLIC"),
        ("x", "y", "INTERFACE"),
        ("y", "x", "PRIVATE"),
    ];
    let dir = temp_dir("duplicate-scopes");
    let path = dir.join("targets.dot");
    fs::write(&path, dot(targets, edges)).unwrap();
    let bytes_before = fs::read(&path).unwrap();

    let result = cli_with_input(path.to_str().unwrap(), &["simulate", "x", "y"], 0);
    // Both declared scopes of the removed connection are reported.
    assert_eq!(
        result["data"]["removed_scopes"],
        json!(["INTERFACE", "PUBLIC"])
    );
    assert_eq!(result["data"]["before"]["members"], json!(["x", "y"]));
    assert_eq!(result["data"]["cyclic_targets_before"], 2);
    assert_eq!(result["data"]["cyclic_targets_after"], 0);
    assert_matches_oracle(&result, targets, &without_pair(edges, "x", "y"), targets);

    // The input file is never modified.
    assert_eq!(fs::read(&path).unwrap(), bytes_before);
}

#[test]
fn missing_or_noncyclic_pair_exits_2_with_guidance() {
    let missing = cli_with_input("tests/targets.dot", &["simulate", "config", "missing"], 2);
    assert!(
        missing["error"]
            .as_str()
            .unwrap()
            .contains("unknown target missing")
    );
    let absent = cli_with_input("tests/targets.dot", &["simulate", "parser", "config"], 2);
    let message = absent["error"].as_str().unwrap();
    assert!(message.contains("no direct link parser -> config"));
    assert!(message.contains("--without"));
    let noncyclic = cli_with_input("tests/targets.dot", &["simulate", "client", "parser"], 2);
    let message = noncyclic["error"].as_str().unwrap();
    assert!(message.contains("does not belong to a cyclic group"));
    assert!(message.contains("--without"));
}
