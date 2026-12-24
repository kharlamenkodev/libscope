use libscope::cmake::parse;
use serde_json::{Value, json};
use std::process::Command;

fn cli_with_input(input: &str, args: &[&str], code: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_libscope"))
        .args(["-i", input])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    let (data, empty) = if code == 2 {
        (out.stderr, out.stdout)
    } else {
        (out.stdout, out.stderr)
    };
    assert!(empty.is_empty());
    let result: Value = serde_json::from_slice(&data).unwrap();
    assert_eq!(result["schema_version"], 1);
    result
}

fn cli(args: &[&str], code: i32) -> Value {
    cli_with_input("tests/targets.dot", args, code)
}
#[test]
fn cli_contract() {
    assert_eq!(
        cli(&["cycles", "--fail"], 1)["data"]["cycles"][0]["path"],
        json!(["config", "parser", "logging", "config"])
    );
    assert_eq!(
        cli(&["--without", "config", "parser", "cycles", "--fail"], 0)["data"]["cycles"],
        json!([])
    );
    assert_eq!(
        cli(&["deps", "parser", "--reverse"], 0)["data"]["targets"],
        json!(["client", "config"])
    );
    assert_eq!(
        cli(&["deps", "client", "--transitive"], 0)["data"]["targets"],
        json!(["config", "logging", "parser"])
    );
    assert_eq!(
        cli(&["path", "client", "logging"], 0)["data"]["path"],
        json!(["client", "parser", "logging"])
    );
    assert!(cli(&["path", "config", "client"], 0)["data"]["path"].is_null());
    assert!(cli(&["deps", "missing"], 2)["error"].is_string());
    assert!(cli(&["bad-command"], 2)["error"].is_string());
}
#[test]
fn why_relationships() {
    let direct = cli_with_input("tests/fixtures/scopes.dot", &["why", "config", "parser"], 0);
    assert_eq!(direct["data"]["relationship"], "direct");
    assert_eq!(direct["data"]["path"], json!(["config", "parser"]));
    assert_eq!(direct["data"]["hops"], 1);
    assert_eq!(
        direct["data"]["scopes"],
        json!([{"from": "config", "to": "parser", "scopes": ["PRIVATE"]}])
    );
    let indirect = cli_with_input(
        "tests/fixtures/scopes.dot",
        &["why", "client", "logging"],
        0,
    );
    assert_eq!(indirect["data"]["relationship"], "indirect");
    assert_eq!(
        indirect["data"]["path"],
        json!(["client", "parser", "logging"])
    );
    assert_eq!(indirect["data"]["hops"], 2);
    assert_eq!(
        indirect["data"]["scopes"],
        json!([
            {"from": "client", "to": "parser", "scopes": ["INTERFACE", "PUBLIC"]},
            {"from": "parser", "to": "logging", "scopes": ["PRIVATE"]}
        ])
    );
    let unreachable = cli_with_input("tests/fixtures/scopes.dot", &["why", "config", "client"], 0);
    assert_eq!(unreachable["data"]["relationship"], "unreachable");
    assert!(unreachable["data"]["path"].is_null());
    assert!(unreachable["data"]["hops"].is_null());
    assert_eq!(unreachable["data"]["scopes"], json!([]));
}

#[test]
fn why_cycles_self_links_and_invalid() {
    let fixture = "tests/fixtures/scopes.dot";
    let cycle = cli_with_input(fixture, &["why", "config", "config"], 0);
    assert_eq!(cycle["data"]["relationship"], "indirect");
    assert_eq!(
        cycle["data"]["path"],
        json!(["config", "parser", "logging", "config"])
    );
    let self_link = cli_with_input(fixture, &["why", "plugin", "plugin"], 0);
    assert_eq!(self_link["data"]["relationship"], "direct");
    assert_eq!(self_link["data"]["path"], json!(["plugin", "plugin"]));
    let missing = cli_with_input(fixture, &["why", "config", "missing"], 2);
    assert!(missing["error"].is_string());
}

#[test]
fn why_scopes_follow_path_order() {
    let result = cli_with_input("tests/fixtures/path-order.dot", &["why", "z", "b"], 0);
    assert_eq!(result["data"]["path"], json!(["z", "a", "b"]));
    assert_eq!(
        result["data"]["scopes"],
        json!([
            {"from": "z", "to": "a", "scopes": ["PRIVATE"]},
            {"from": "a", "to": "b", "scopes": ["PUBLIC"]}
        ])
    );
}

#[test]
fn why_without_and_shuffle_stay_deterministic() {
    let fixture = "tests/fixtures/scopes.dot";
    let removed = cli_with_input(
        fixture,
        &["--without", "config", "parser", "why", "config", "parser"],
        0,
    );
    assert_eq!(removed["data"]["relationship"], "unreachable");
    assert_eq!(removed["without"], json!([["config", "parser"]]));
    assert!(removed["data"]["path"].is_null());
    for args in [
        &["why", "client", "logging"][..],
        &["why", "config", "config"][..],
        &["why", "plugin", "plugin"][..],
    ] {
        assert_eq!(
            cli_with_input(fixture, args, 0)["data"],
            cli_with_input("tests/fixtures/scopes-shuffled.dot", args, 0)["data"]
        );
    }
}

#[test]
fn deep_graph() {
    use std::fmt::Write;
    let mut dot = String::new();
    for i in 0..20000 {
        writeln!(dot, r#""{i}" [ label = "lib{i}", shape = octagon ];"#).unwrap();
        if i > 0 {
            writeln!(dot, r#""{}" -> "{i}""#, i - 1).unwrap();
        }
    }
    let g = parse(&dot).unwrap();
    assert!(g.index().cycles().is_empty());
    assert_eq!(
        g.index().dependencies("lib0", false, true).unwrap().len(),
        19999
    );
}
#[test]
fn overlapping_and_self_links() {
    let mut g = parse(include_str!("targets.dot")).unwrap();
    assert!(g.without("logging", "client").is_err());
    let mut dot = include_str!("targets.dot").to_owned();
    dot.push_str("\n\"node1\" -> \"node3\"\n\"node0\" -> \"node0\"\n");
    let mut g = parse(&dot).unwrap();
    assert_eq!(g.index().cycles().len(), 2);
    g.without("parser", "logging").unwrap();
    assert_eq!(g.index().cycles()[1].members, ["config", "parser"]);
}
#[test]
fn invalid_input() {
    assert!(parse("digraph {}").is_err());
    assert!(parse(&format!("{}\n\"a\" -> \"b\"", include_str!("targets.dot"))).is_err());
}
