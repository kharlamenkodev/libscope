use serde_json::Value;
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
