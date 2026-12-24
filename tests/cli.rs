use libscope::cmake::parse;
use serde_json::{Value, json};
use std::process::Command;

fn cli(args: &[&str], code: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_libscope"))
        .args(["-i", "tests/targets.dot"])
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
