//! CLI integration tests for the independent work and output budgets of
//! `suggest --max-evaluations N --limit K`. The evaluation budget scores
//! only the canonical prefix of the group's internal pairs; the result
//! budget keeps only the best K rows after scoring and sorting. Partial
//! results must identify themselves so a small sample cannot be mistaken
//! for an exhaustive ranking.
use libscope::cmake::parse;
use serde_json::{Value, json};
use std::fs;

mod common;
use common::{cli_with_input, dot, temp_dir};

fn write_fixture(tag: &str, targets: &[&str], edges: &[(&str, &str, &str)]) -> String {
    let path = temp_dir(tag).join("targets.dot");
    fs::write(&path, dot(targets, edges)).unwrap();
    path.to_str().unwrap().to_owned()
}

fn counts(result: &Value) -> (u64, u64, u64, bool, bool) {
    let data = &result["data"];
    (
        data["total_candidates"].as_u64().unwrap(),
        data["evaluated"].as_u64().unwrap(),
        data["returned"].as_u64().unwrap(),
        data["evaluation_truncated"].as_bool().unwrap(),
        data["output_truncated"].as_bool().unwrap(),
    )
}

/// Every returned row must agree with `simulate` on both deltas, matching
/// the same candidate subset the bounded run scored.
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
fn work_and_output_budgets_are_independent_on_the_demo() {
    let input = "tests/targets.dot";
    // Both budgets: two pairs scored, one row kept, both truncations
    // flagged.
    let both = cli_with_input(
        input,
        &[
            "suggest",
            "parser",
            "--max-evaluations",
            "2",
            "--limit",
            "1",
        ],
        0,
    );
    assert_eq!(counts(&both), (3, 2, 1, true, true));
    assert_eq!(both["data"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(both["data"]["total"], 1);
    // Selection order covers only the returned row, so the response size
    // stays bounded by --limit; the evaluated prefix stays reported via
    // `evaluated` and `evaluation_truncated`.
    assert_eq!(
        both["data"]["selection_order"],
        json!([{"from": "config", "to": "parser"}])
    );
    assert_rows_match_simulate(input, &both);

    // A result-only limit still evaluates every pair, but selection_order
    // still only lists the returned row.
    let only_limit = cli_with_input(input, &["suggest", "parser", "--limit", "1"], 0);
    assert_eq!(counts(&only_limit), (3, 3, 1, false, true));
    assert_eq!(
        only_limit["data"]["selection_order"],
        json!([{"from": "config", "to": "parser"}])
    );

    // A work-only limit returns every evaluated row, so selection_order
    // equals the evaluated prefix.
    let only_work = cli_with_input(input, &["suggest", "parser", "--max-evaluations", "2"], 0);
    assert_eq!(counts(&only_work), (3, 2, 2, true, false));
    assert_eq!(
        only_work["data"]["selection_order"],
        json!([
            {"from": "config", "to": "parser"},
            {"from": "logging", "to": "config"}
        ])
    );

    // Budgets above the group total reproduce the full result exactly.
    let full = cli_with_input(input, &["suggest", "parser"], 0);
    for args in [
        &[
            "suggest",
            "parser",
            "--max-evaluations",
            "99",
            "--limit",
            "99",
        ][..],
        &["suggest", "parser", "--max-evaluations", "3"][..],
    ] {
        let bounded = cli_with_input(input, args, 0);
        assert_eq!(counts(&bounded), (3, 3, 3, false, false));
        assert_eq!(bounded["data"]["rows"], full["data"]["rows"]);
    }

    // Every result limit returns exactly the ranked prefix of the full
    // result. The demo group is a three-way structural tie, so this pins
    // the tie behavior of the bounded top-K retention as well.
    let full_rows = full["data"]["rows"].as_array().unwrap();
    for k in 1..=3 {
        let limited = cli_with_input(input, &["suggest", "parser", "--limit", &k.to_string()], 0);
        assert_eq!(counts(&limited), (3, 3, k as u64, false, k < 3));
        assert_eq!(
            limited["data"]["rows"].as_array().unwrap(),
            &full_rows[..k],
            "--limit {k} must equal the full ranked prefix"
        );
        assert_eq!(
            limited["data"]["selection_order"].as_array().unwrap().len(),
            k
        );
    }
}

#[test]
fn invalid_budgets_exit_2() {
    for args in [
        &["suggest", "parser", "--max-evaluations", "0"][..],
        &["suggest", "parser", "--limit", "0"][..],
        &["suggest", "parser", "--max-evaluations", "nope"][..],
        &["suggest", "parser", "--limit", "-1"][..],
    ] {
        let result = cli_with_input("tests/targets.dot", args, 2);
        assert!(result["error"].as_str().is_some());
    }
}

#[test]
fn best_pair_outside_prefix_reports_partial_coverage() {
    // Four-node group: the canonically first pair (a, b) frees one
    // target, but the best pair (c, d) sits fifth in selection order, so
    // a one-pair budget cannot see it.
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
    let input = write_fixture("limits-prefix", targets, edges);

    // Full run: c -> d frees two targets, ranking it first; it is the
    // fifth pair of the canonical selection order.
    let full = cli_with_input(&input, &["suggest", "a"], 0);
    assert_eq!(counts(&full), (7, 7, 7, false, false));
    let best = &full["data"]["rows"][0];
    assert_eq!(
        (best["from"].as_str().unwrap(), best["to"].as_str().unwrap()),
        ("c", "d")
    );
    assert_eq!(best["freed"], 2);
    assert_eq!(
        full["data"]["selection_order"][4],
        json!({"from": "c", "to": "d"})
    );

    // Evaluating only the first pair scores (a, b), so the best pair
    // never appears and the answer flags partial coverage.
    let partial = cli_with_input(&input, &["suggest", "a", "--max-evaluations", "1"], 0);
    assert_eq!(counts(&partial), (7, 1, 1, true, false));
    assert_eq!(
        partial["data"]["selection_order"],
        json!([{"from": "a", "to": "b"}])
    );

    // A result-only limit on the full run returns just the best pair,
    // and selection_order must be bounded by --limit too: one entry, the
    // best pair in canonical-selection terms, not the evaluated prefix.
    let limited = cli_with_input(&input, &["suggest", "a", "--limit", "1"], 0);
    assert_eq!(counts(&limited), (7, 7, 1, false, true));
    assert_eq!(
        limited["data"]["selection_order"],
        json!([{"from": "c", "to": "d"}])
    );
    let row = &partial["data"]["rows"][0];
    assert_eq!(
        (row["from"].as_str().unwrap(), row["to"].as_str().unwrap()),
        ("a", "b")
    );
    assert_eq!(row["freed"], 1);
    assert_rows_match_simulate(&input, &partial);

    // Reordered DOT records select the same prefix and rank identically.
    let shuffled: &[(&str, &str, &str)] = &[
        ("d", "a", "PRIVATE"),
        ("c", "d", "PRIVATE"),
        ("a", "b", "PRIVATE"),
        ("b", "a", "PRIVATE"),
        ("a", "c", "PRIVATE"),
        ("d", "c", "PRIVATE"),
        ("b", "c", "PRIVATE"),
    ];
    let shuffled_input = write_fixture("limits-prefix-shuffled", targets, shuffled);
    let again = cli_with_input(
        &shuffled_input,
        &["suggest", "a", "--max-evaluations", "1"],
        0,
    );
    assert_eq!(again["data"]["rows"], partial["data"]["rows"]);
    assert_eq!(
        again["data"]["selection_order"],
        partial["data"]["selection_order"]
    );
}

#[test]
fn acyclic_group_reports_zero_candidates_under_budgets() {
    let targets = &["x", "y"];
    let edges: &[(&str, &str, &str)] = &[("x", "y", "PRIVATE")];
    let input = write_fixture("limits-acyclic", targets, edges);
    let result = cli_with_input(
        &input,
        &["suggest", "x", "--max-evaluations", "5", "--limit", "5"],
        0,
    );
    assert_eq!(counts(&result), (0, 0, 0, false, false));
    assert_eq!(result["data"]["rows"], json!([]));
    assert_eq!(result["data"]["selection_order"], json!([]));
}

#[test]
fn dense_group_budgets_are_deterministic_across_repeats() {
    // Complete digraph on 100 nodes without self-links: one SCC, 9,900
    // candidate pairs, and every removal leaves the group strongly
    // connected, so ranking falls back to canonical order.
    let n = 100;
    let targets: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
    let target_refs: Vec<&str> = targets.iter().map(String::as_str).collect();
    let mut edges = Vec::new();
    for i in 0..n {
        for j in 0..n {
            if i != j {
                edges.push((target_refs[i], target_refs[j], "PRIVATE"));
            }
        }
    }
    let input = write_fixture("limits-dense", &target_refs, &edges);

    let run = |args: &[&str]| cli_with_input(&input, args, 0);
    for evaluations in ["10", "100"] {
        let args: Vec<String> = vec![
            "suggest".into(),
            "t0".into(),
            "--max-evaluations".into(),
            evaluations.into(),
        ];
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let first = run(&args);
        let evaluated: u64 = evaluations.parse().unwrap();
        assert_eq!(counts(&first), (9900, evaluated, evaluated, true, false));
        // Canonical prefix order, best-ranked first under equal scores.
        assert_eq!(
            first["data"]["rows"].as_array().unwrap().len() as u64,
            evaluated
        );
        let order = &first["data"]["selection_order"];
        assert_eq!(order[0], json!({"from": "t0", "to": "t1"}));
        assert_eq!(order[1], json!({"from": "t0", "to": "t10"}));
        for _ in 0..2 {
            assert_eq!(run(&args)["data"]["rows"], first["data"]["rows"]);
        }
        assert_rows_match_simulate(&input, &first);

        // Combining the work budget with a result limit returns the
        // ranked prefix of the work-bounded result, and selection_order
        // is bounded by the result limit.
        let mut limited_args = args.clone();
        limited_args.extend(["--limit", "10"]);
        let limited = run(&limited_args);
        assert_eq!(
            counts(&limited),
            (9900, evaluated, 10, true, 10 < evaluated)
        );
        assert_eq!(
            limited["data"]["rows"].as_array().unwrap(),
            &first["data"]["rows"].as_array().unwrap()[..10]
        );
        assert_eq!(
            limited["data"]["selection_order"].as_array().unwrap().len(),
            10
        );
        assert_rows_match_simulate(&input, &limited);
    }
}

#[test]
fn deep_chain_regression_and_zero_candidates() {
    // 20,000-node chain: parsing and indexing stay linear and the group
    // of an interior node is acyclic, so budgets report zero candidates.
    let mut dot_text = String::from("digraph \"chain\" {\n");
    for i in 0..20000 {
        dot_text.push_str(&format!(
            "\"t{i}\" [ label = \"t{i}\", shape = octagon ];\n"
        ));
        if i > 0 {
            dot_text.push_str(&format!(
                "\"t{}\" -> \"t{i}\" [ style = dotted ] // t{} -> t{i} (PRIVATE)\n",
                i - 1,
                i - 1
            ));
        }
    }
    dot_text.push('}');
    let graph = parse(&dot_text).unwrap();
    assert!(graph.index().cycles().is_empty());

    let path = temp_dir("limits-chain").join("targets.dot");
    fs::write(&path, dot_text).unwrap();
    let input = path.to_str().unwrap();
    let result = cli_with_input(
        input,
        &[
            "suggest",
            "t10000",
            "--max-evaluations",
            "10",
            "--limit",
            "10",
        ],
        0,
    );
    assert_eq!(counts(&result), (0, 0, 0, false, false));
    assert_eq!(
        result["data"]["group"],
        json!({"members": ["t10000"], "links": 0})
    );
    assert_eq!(result["data"]["rows"], json!([]));
}
