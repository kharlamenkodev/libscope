//! CLI integration tests for `suggest`. Ranking is structural only:
//! every distinct internal directed pair of the selected group is
//! evaluated independently against the unmodified group, then sorted by
//! descending cyclic-target reduction, descending largest-group
//! reduction, ascending from and ascending to. Each row is cross-checked
//! against the independent `simulate` oracle.
use serde_json::{Value, json};
use std::fs;

mod common;
use common::{cli_with_input, dot, temp_dir};

fn write_fixture(tag: &str, targets: &[&str], edges: &[(&str, &str, &str)]) -> String {
    let path = temp_dir(tag).join("targets.dot");
    fs::write(&path, dot(targets, edges)).unwrap();
    path.to_str().unwrap().to_owned()
}

/// (from, to) order of the returned rows.
fn row_pairs(result: &Value) -> Vec<(String, String)> {
    result["data"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["from"].as_str().unwrap().to_owned(),
                r["to"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// Every returned row must agree with `simulate` on both deltas.
fn assert_rows_match_simulate(input: &str, result: &Value) {
    let before = result["data"]["cyclic_targets_before"].as_u64().unwrap();
    for row in result["data"]["rows"].as_array().unwrap() {
        let from = row["from"].as_str().unwrap();
        let to = row["to"].as_str().unwrap();
        let sim = cli_with_input(input, &["simulate", from, to], 0);
        assert_eq!(
            row["cyclic_targets_after"],
            sim["data"]["cyclic_targets_after"],
        );
        assert_eq!(
            row["largest_remaining_cyclic_size"],
            sim["data"]["largest_remaining_cyclic_size"],
        );
        let after = row["cyclic_targets_after"].as_u64().unwrap();
        let largest = row["largest_remaining_cyclic_size"].as_u64().unwrap();
        assert_eq!(row["freed"].as_u64().unwrap(), before - after);
        assert_eq!(row["shrink"].as_u64().unwrap(), before - largest);
    }
}

#[test]
fn demo_ring_is_a_three_way_canonical_tie() {
    let result = cli_with_input("tests/targets.dot", &["suggest", "parser"], 0);
    assert_eq!(result["data"]["target"], "parser");
    assert_eq!(
        result["data"]["group"],
        json!({"members": ["config", "logging", "parser"], "links": 3})
    );
    assert_eq!(result["data"]["cyclic_targets_before"], 3);
    assert_eq!(result["data"]["total"], 3);
    // Equal on every structural score, so canonical names decide.
    assert_eq!(
        row_pairs(&result),
        vec![
            ("config".into(), "parser".into()),
            ("logging".into(), "config".into()),
            ("parser".into(), "logging".into()),
        ]
    );
    for row in result["data"]["rows"].as_array().unwrap() {
        assert_eq!(row["freed"], 3);
        assert_eq!(row["shrink"], 3);
        assert_eq!(row["cyclic_targets_after"], 0);
        assert_eq!(row["largest_remaining_cyclic_size"], 0);
    }
    assert_rows_match_simulate("tests/targets.dot", &result);
}

#[test]
fn alternate_path_and_largest_group_reduction_break_ties() {
    // A <-> B and B <-> C: only removing a -> b frees a target.
    let targets = &["a", "b", "c"];
    let edges: &[(&str, &str, &str)] = &[
        ("a", "b", "PRIVATE"),
        ("b", "a", "PRIVATE"),
        ("b", "c", "PRIVATE"),
        ("c", "b", "PRIVATE"),
    ];
    let input = write_fixture("suggest-chain", targets, edges);
    let result = cli_with_input(&input, &["suggest", "a"], 0);
    assert_eq!(result["data"]["group"]["members"], json!(["a", "b", "c"]));
    assert_eq!(result["data"]["total"], 4);
    let rows = result["data"]["rows"].as_array().unwrap();
    // In an a <-> b <-> c chain every single removal frees exactly one
    // target (the tail loses its way back) and shrinks the group to two.
    for row in rows {
        assert_eq!(row["freed"], 1);
        assert_eq!(row["shrink"], 1);
    }
    assert_rows_match_simulate(&input, &result);

    // An alternate path a -> c keeps the group connected when a -> b
    // disappears, so a -> b now frees nothing; a -> c still frees nothing
    // either but shrinks the largest group from three to two.
    let bridged: &[(&str, &str, &str)] = &[
        ("a", "b", "PRIVATE"),
        ("b", "a", "PRIVATE"),
        ("b", "c", "PRIVATE"),
        ("c", "b", "PRIVATE"),
        ("a", "c", "PRIVATE"),
    ];
    let input = write_fixture("suggest-bridged", targets, bridged);
    let result = cli_with_input(&input, &["suggest", "c"], 0);
    assert_eq!(result["data"]["total"], 5);
    let rows = result["data"]["rows"].as_array().unwrap();
    let row = |from: &str, to: &str| {
        rows.iter()
            .find(|r| r["from"] == from && r["to"] == to)
            .unwrap()
    };
    assert_eq!(row("a", "b")["freed"], 0);
    assert_eq!(row("a", "b")["shrink"], 0);
    // The alternate path keeps a in the cycle, so a -> b now frees
    // nothing; removing c -> b instead frees c.
    assert_eq!(row("c", "b")["freed"], 1);
    assert_eq!(row("c", "b")["shrink"], 1);
    assert_rows_match_simulate(&input, &result);
}

#[test]
fn zero_benefit_rows_rank_by_largest_group_reduction() {
    // T8's four-node split with an extra a -> c: removing d -> a splits
    // the group into two pairs, removing b -> c keeps all four together.
    // Both free zero targets, so d -> a must rank higher.
    let targets = &["a", "b", "c", "d"];
    let edges: &[(&str, &str, &str)] = &[
        ("a", "b", "PRIVATE"),
        ("b", "a", "PRIVATE"),
        ("c", "d", "PRIVATE"),
        ("d", "c", "PRIVATE"),
        ("b", "c", "PRIVATE"),
        ("d", "a", "PRIVATE"),
        ("a", "c", "PRIVATE"),
    ];
    let input = write_fixture("suggest-split", targets, edges);
    let result = cli_with_input(&input, &["suggest", "a"], 0);
    assert_eq!(
        result["data"]["group"],
        json!({"members": ["a", "b", "c", "d"], "links": 7})
    );
    assert_eq!(result["data"]["total"], 7);
    let rows = result["data"]["rows"].as_array().unwrap();
    let row = |from: &str, to: &str| {
        rows.iter()
            .find(|r| r["from"] == from && r["to"] == to)
            .unwrap()
    };
    assert_eq!(row("d", "a")["freed"], 0);
    assert_eq!(row("d", "a")["shrink"], 2);
    // The group splits into two pairs: four cyclic targets, none larger
    // than two.
    assert_eq!(row("d", "a")["cyclic_targets_after"], 4);
    assert_eq!(row("d", "a")["largest_remaining_cyclic_size"], 2);
    assert_eq!(row("b", "c")["freed"], 0);
    assert_eq!(row("b", "c")["shrink"], 0);
    let pos = |from: &str, to: &str| {
        rows.iter()
            .position(|r| r["from"] == from && r["to"] == to)
            .unwrap()
    };
    assert!(pos("d", "a") < pos("b", "c"));
    assert_rows_match_simulate(&input, &result);
}

#[test]
fn ranking_is_stable_under_reorder_duplicate_scope_and_member_choice() {
    let targets = &["x", "y", "z"];
    let edges: &[(&str, &str, &str)] = &[
        ("x", "y", "PUBLIC"),
        ("y", "z", "PRIVATE"),
        ("z", "x", "INTERFACE"),
    ];
    let first = write_fixture("suggest-stable", targets, edges);
    let result = cli_with_input(&first, &["suggest", "x"], 0);
    assert_eq!(result["data"]["total"], 3);

    // Same graph, DOT records reordered and one pair carrying a
    // duplicate scope, queried through another member of the same group.
    let reordered: &[(&str, &str, &str)] = &[
        ("z", "x", "INTERFACE"),
        ("y", "z", "PRIVATE"),
        ("x", "y", "PUBLIC"),
        ("x", "y", "INTERFACE"),
    ];
    let second = write_fixture("suggest-stable-reordered", targets, reordered);
    let again = cli_with_input(&second, &["suggest", "z"], 0);
    // The duplicate scope changes that row's removed_scopes but the
    // ranking itself must be identical.
    assert_eq!(row_pairs(&result), row_pairs(&again));
}

#[test]
fn unknown_target_exits_2_and_acyclic_target_has_no_candidates() {
    let unknown = cli_with_input("tests/targets.dot", &["suggest", "missing"], 2);
    assert!(
        unknown["error"]
            .as_str()
            .unwrap()
            .contains("unknown target missing")
    );

    // client sits outside every cycle: the group is the singleton with
    // zero internal connections and zero candidates, still exit 0.
    let acyclic = cli_with_input("tests/targets.dot", &["suggest", "client"], 0);
    assert_eq!(
        acyclic["data"]["group"],
        json!({"members": ["client"], "links": 0})
    );
    assert_eq!(acyclic["data"]["cyclic_targets_before"], 0);
    assert_eq!(acyclic["data"]["total"], 0);
    assert_eq!(acyclic["data"]["rows"], json!([]));
}
