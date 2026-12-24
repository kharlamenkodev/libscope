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
  cmake --build "$b"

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
  else
    "$cli" -i "$b/targets.dot" cycles --fail > /dev/null
    echo "$("$cli" -i "$b/targets.dot" graph)" | jq -e \
      '.data.edges | all(. != ["config", "parser", "PRIVATE"])' > /dev/null \
      || { echo "repaired graph still has config -> parser" >&2; exit 1; }
  fi
done

echo "demo OK: both builds print log_calls=2; only the original has the cycle"
