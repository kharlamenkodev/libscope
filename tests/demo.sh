#!/usr/bin/env bash
# Build the original and repaired CMake demos, run both executables, and
# verify the dependency graphs with the libscope CLI.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

libscope_stage "build CLI"
cargo build --quiet --locked --manifest-path "$root/Cargo.toml"
cli="$root/target/debug/libscope"

for variant in OFF ON; do
  libscope_stage "configure and build demo variant $variant"
  libscope_configure_variant "$work" "$variant"

  # Before compilation the requested archives are reported missing.
  before=$("$cli" -i "$work/$variant/targets.dot" --build-dir "$work/$variant" doctor)
  echo "$before" | jq -e '
    .data.scope.binary == "requested" and
    ([.data.gaps[].code] | index("missing_artifact")) != null
  ' > /dev/null || libscope_fail "unexpected doctor result before build: $before"

  libscope_build_variant "$work" "$variant"

  # After compilation the same query finds the artifacts without any graph change.
  after=$("$cli" -i "$work/$variant/targets.dot" --build-dir "$work/$variant" doctor)
  echo "$after" | jq -e '
    ([.data.gaps[].code] | index("missing_artifact")) == null and
    .data.targets.config.artifacts[0].state == "present"
  ' > /dev/null || libscope_fail "unexpected doctor result after build: $after"
  [ "$before" != "$after" ] || libscope_fail "doctor result did not track compilation"

  out=$("$work/$variant/demo")
  [ "$out" = "log_calls=2" ] || libscope_fail "unexpected demo output: $out"

  if [ "$variant" = OFF ]; then
    set +e
    cycles=$("$cli" -i "$work/$variant/targets.dot" cycles --fail)
    status=$?
    set -e
    [ "$status" -eq 1 ] || libscope_fail "expected exit 1, got $status"
    echo "$cycles" | jq -e '
      (.data.cycles | length) == 1 and
      (.data.cycles[0].members | sort) == ["config", "logging", "parser"]
    ' > /dev/null || libscope_fail "unexpected cycle result: $cycles"

    echo "$("$cli" -i "$work/$variant/targets.dot" graph)" | jq -e \
      '.data.edges | any(. == ["config", "parser", "PRIVATE"])' > /dev/null \
      || libscope_fail "original graph is missing config -> parser"

    why_original=$("$cli" -i "$work/$variant/targets.dot" --build-dir "$work/$variant" why config parser)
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
    ' > /dev/null || libscope_fail "unexpected original why evidence: $why_original"
  else
    "$cli" -i "$work/$variant/targets.dot" cycles --fail > /dev/null
    echo "$("$cli" -i "$work/$variant/targets.dot" graph)" | jq -e \
      '.data.edges | all(. != ["config", "parser", "PRIVATE"])' > /dev/null \
      || libscope_fail "repaired graph still has config -> parser"

    why_config=$("$cli" -i "$work/$variant/targets.dot" --build-dir "$work/$variant" why config parser)
    echo "$why_config" | jq -e '
      .data.relationship == "unreachable" and
      .data.symbols.references == []
    ' > /dev/null || libscope_fail "unexpected repaired config evidence: $why_config"

    why_client=$("$cli" -i "$work/$variant/targets.dot" --build-dir "$work/$variant" why client parser)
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
    ' > /dev/null || libscope_fail "unexpected repaired client evidence: $why_client"
  fi
done

echo "demo OK: both builds print log_calls=2; only the original has the cycle"
