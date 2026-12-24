use serde_json::json;

mod common;
use common::{cli_with_input, temp_dir};

#[test]
fn impact_on_fixture_cycle() {
    let result = cli_with_input("tests/targets.dot", &["impact", "parser"], 0);
    let data = &result["data"];
    assert_eq!(data["direct_consumers"], json!(["client", "config"]));
    assert_eq!(data["fan_in"], 2);
    assert_eq!(data["fan_out"], 1);
    assert_eq!(
        data["transitive_consumers"],
        json!(["client", "config", "logging"])
    );
    assert_eq!(data["consumer_count"], 3);
    assert_eq!(data["scc_size"], 3);
    assert_eq!(data["is_cyclic"], true);
    assert_eq!(data["cyclic_outgoing_links"], 1);
}

#[test]
fn impact_diamond_self_loop_isolated_and_duplicate_scopes() {
    // a feeds a diamond into d, e has a self-link, f is isolated, and the
    // a -> b pair is declared in two scopes.
    let dot = r#"
digraph "metrics" {
node [ fontsize = "12" ];
"node0" [ label = "a", shape = octagon ];
"node1" [ label = "b", shape = octagon ];
"node2" [ label = "c", shape = octagon ];
"node3" [ label = "d", shape = octagon ];
"node4" [ label = "e", shape = octagon ];
"node5" [ label = "f", shape = octagon ];
"node0" -> "node1" [ style = solid ]
"node0" -> "node1" [ style = dotted ]
"node0" -> "node2" [ style = dotted ]
"node1" -> "node3" [ style = dotted ]
"node2" -> "node3" [ style = dotted ]
"node4" -> "node4" [ style = dotted ]
}
"#;
    let path = temp_dir("metrics-diamond").join("metrics.dot");
    std::fs::write(&path, dot).unwrap();
    let path = path.to_str().unwrap();

    // Duplicate scopes collapse to one connection: the diamond is not
    // double counted.
    let d = cli_with_input(path, &["impact", "d"], 0)["data"].clone();
    assert_eq!(d["direct_consumers"], json!(["b", "c"]));
    assert_eq!(d["fan_in"], 2);
    assert_eq!(d["transitive_consumers"], json!(["a", "b", "c"]));
    assert_eq!(d["consumer_count"], 3);
    assert_eq!(d["scc_size"], 1);
    assert_eq!(d["is_cyclic"], false);
    assert_eq!(d["cyclic_outgoing_links"], 0);

    // A self-linked singleton is a cycle of one and counts once per
    // direct direction.
    let e = cli_with_input(path, &["impact", "e"], 0)["data"].clone();
    assert_eq!(e["fan_in"], 1);
    assert_eq!(e["fan_out"], 1);
    assert_eq!(e["direct_consumers"], json!(["e"]));
    assert_eq!(e["transitive_consumers"], json!([]));
    assert_eq!(e["consumer_count"], 0);
    assert_eq!(e["scc_size"], 1);
    assert_eq!(e["is_cyclic"], true);
    assert_eq!(e["cyclic_outgoing_links"], 1);

    let f = cli_with_input(path, &["impact", "f"], 0)["data"].clone();
    assert_eq!(f["fan_in"], 0);
    assert_eq!(f["fan_out"], 0);
    assert_eq!(f["consumer_count"], 0);
    assert_eq!(f["scc_size"], 1);
    assert_eq!(f["is_cyclic"], false);

    let a = cli_with_input(path, &["impact", "a"], 0)["data"].clone();
    assert_eq!(a["fan_out"], 2);
    assert_eq!(a["transitive_consumers"], json!([]));
}

#[test]
fn hotspots_ranking_ties_and_limits() {
    let fixture = "tests/targets.dot";
    // parser: 2+1, config: 1+1, logging: 1+1, client: 0+1. Ties fall back to
    // canonical names; default output stays bounded at 20 rows.
    let result = cli_with_input(fixture, &["hotspots"], 0);
    let data = &result["data"];
    assert_eq!(data["total"], 4);
    assert_eq!(data["returned"], 4);
    let rows: Vec<_> = data["hotspots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["target"].clone(), r["connectivity"].clone()))
        .collect();
    assert_eq!(
        rows,
        vec![
            (json!("parser"), json!(3)),
            (json!("config"), json!(2)),
            (json!("logging"), json!(2)),
            (json!("client"), json!(1)),
        ]
    );

    let limited = cli_with_input(fixture, &["hotspots", "--limit", "2"], 0);
    assert_eq!(limited["data"]["total"], 4);
    assert_eq!(limited["data"]["returned"], 2);
    assert_eq!(
        limited["data"]["hotspots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["target"].clone())
            .collect::<Vec<_>>(),
        vec![json!("parser"), json!("config")]
    );

    let zero = cli_with_input(fixture, &["hotspots", "--limit", "0"], 2);
    assert!(zero["error"].is_string());
}

#[test]
fn impact_respects_without_and_rejects_unknown_target() {
    let result = cli_with_input(
        "tests/targets.dot",
        &["--without", "config", "parser", "impact", "parser"],
        0,
    );
    let data = &result["data"];
    assert_eq!(data["direct_consumers"], json!(["client"]));
    assert_eq!(data["transitive_consumers"], json!(["client"]));
    assert_eq!(data["consumer_count"], 1);
    assert_eq!(data["is_cyclic"], false);

    let missing = cli_with_input("tests/targets.dot", &["impact", "missing"], 2);
    assert!(missing["error"].is_string());
}
