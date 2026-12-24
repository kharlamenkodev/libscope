#!/usr/bin/env bash
# Build the original and repaired CMake demos, run both executables, and
# verify the dependency graphs with the libscope CLI.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cargo build --quiet --locked --manifest-path "$root/Cargo.toml"
cli="$root/target/debug/libscope"

for variant in OFF ON; do
  b="$work/$variant"
  mkdir -p "$b/.cmake/api/v1/query"
  touch "$b/.cmake/api/v1/query/codemodel-v2"
  cmake -S "$root/example" -B "$b" -DLIBSCOPE_REPAIRED="$variant" --graphviz="$b/targets.dot"

  # Before compilation the requested archives are reported missing.
  before=$("$cli" -i "$b/targets.dot" --build-dir "$b" doctor)
  echo "$before" | jq -e '
    .data.scope.binary == "requested" and
    ([.data.gaps[].code] | index("missing_artifact")) != null
  ' > /dev/null || { echo "unexpected doctor result before build: $before" >&2; exit 1; }

  cmake --build "$b"

  # After compilation the same query finds the artifacts without any graph change.
  after=$("$cli" -i "$b/targets.dot" --build-dir "$b" doctor)
  echo "$after" | jq -e '
    ([.data.gaps[].code] | index("missing_artifact")) == null and
    .data.targets.config.artifacts[0].state == "present"
  ' > /dev/null || { echo "unexpected doctor result after build: $after" >&2; exit 1; }
  [ "$before" != "$after" ] || { echo "doctor result did not track compilation" >&2; exit 1; }

  out=$("$b/demo")
  [ "$out" = "log_calls=2" ] || { echo "unexpected demo output: $out" >&2; exit 1; }

  if [ "$variant" = OFF ]; then
    set +e
    cycles=$("$cli" -i "$b/targets.dot" cycles --fail)
    status=$?
    set -e
    [ "$status" -eq 1 ] || { echo "expected exit 1, got $status" >&2; exit 1; }
    echo "$cycles" | jq -e '
      (.data.cycles | length) == 1 and
      (.data.cycles[0].members | sort) == ["config", "logging", "parser"]
    ' > /dev/null || { echo "unexpected cycle result: $cycles" >&2; exit 1; }

    echo "$("$cli" -i "$b/targets.dot" graph)" | jq -e \
      '.data.edges | any(. == ["config", "parser", "PRIVATE"])' > /dev/null \
      || { echo "original graph is missing config -> parser" >&2; exit 1; }

    why_original=$("$cli" -i "$b/targets.dot" --build-dir "$b" why config parser)
    echo "$why_original" | jq -e '
      .data.relationship == "direct" and
      ([.data.symbols.references[]
        | select(
            .symbol.raw == "_Z5parsev" and
            .symbol.readable == "parse()" and
            .referring.member == "reload.cpp.o" and
            .referring.target == "config" and
            ([.providers[]
              | select(.target == "parser" and .member == "parser.cpp.o")
            ] | length) == 1
        )] | length) == 1
    ' > /dev/null || { echo "unexpected original why evidence: $why_original" >&2; exit 1; }
  else
    "$cli" -i "$b/targets.dot" cycles --fail > /dev/null
    echo "$("$cli" -i "$b/targets.dot" graph)" | jq -e \
      '.data.edges | all(. != ["config", "parser", "PRIVATE"])' > /dev/null \
      || { echo "repaired graph still has config -> parser" >&2; exit 1; }

    why_config=$("$cli" -i "$b/targets.dot" --build-dir "$b" why config parser)
    echo "$why_config" | jq -e '
      .data.relationship == "unreachable" and
      .data.symbols.references == []
    ' > /dev/null || { echo "unexpected repaired config evidence: $why_config" >&2; exit 1; }

    why_client=$("$cli" -i "$b/targets.dot" --build-dir "$b" why client parser)
    echo "$why_client" | jq -e '
      .data.relationship == "direct" and
      ([.data.symbols.references[]
        | select(
            .symbol.raw == "_Z5parsev" and
            .referring.member == "reload.cpp.o" and
            .referring.target == "client" and
            ([.providers[]
              | select(.target == "parser" and .member == "parser.cpp.o")
            ] | length) == 1
        )] | length) == 1
    ' > /dev/null || { echo "unexpected repaired client evidence: $why_client" >&2; exit 1; }
  fi
done

echo "demo OK: both builds print log_calls=2; only the original has the cycle"
