#![allow(dead_code)]

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Run the real binary against `input` with `args`, assert the exit code and
/// that the unused stream stays empty, then return the parsed JSON.
pub fn cli_with_input(input: &str, args: &[&str], code: i32) -> Value {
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

pub fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "libscope-{}-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap_or("test"),
        tag
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Render a minimal CMake DOT dialect fixture. Node IDs equal target
/// names; `scopes` repeats a pair once per declared scope.
pub fn dot(targets: &[&str], edges: &[(&str, &str, &str)]) -> String {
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

pub type TargetSpec<'a> = (&'a str, &'a str, &'a [&'a str]);

/// Write a minimal File API reply tree: one index, one codemodel referencing
/// per-target replies. `configs` is (config name, [(target name, CMake type,
/// [artifact paths])]).
pub fn write_reply(root: &Path, configs: &[(&str, &[TargetSpec<'_>])]) {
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
