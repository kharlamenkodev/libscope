#!/usr/bin/env bash
# T6 walkthrough: prove a complete cycle repair from investigation to an
# independently rebuilt, runtime-verified executable.
#
# Stages:
#   1. build        build the CLI and both demo variants in distinct directories
#   2. runtime      both executables print the expected counter (oracle)
#   3. investigate  original doctor coverage, cycle gate and symbol evidence
#   4. simulate     in-memory removal predicts a cycle-free graph, input untouched
#   5. rebuild      repaired graph has no cycle; evidence moved with reload.cpp.o
#   6. control      a disposable build missing an archive stays partial, not zero
#
# Each failure names its stage and prints the captured CLI output or JSON.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

libscope_stage "build CLI and both demo variants"
cargo build --quiet --locked --manifest-path "$root/Cargo.toml"
cli="$root/target/debug/libscope"
for variant in OFF ON; do
  libscope_configure_variant "$work" "$variant"
  libscope_build_variant "$work" "$variant"
done
original="$work/OFF"
repaired="$work/ON"

libscope_stage "runtime oracle: both executables print log_calls=2"
for b in "$original" "$repaired"; do
  out=$("$b/demo")
  [ "$out" = "log_calls=2" ] || libscope_fail "unexpected demo output from $b: $out"
done

libscope_stage "investigate the original build"
doctor=$("$cli" -i "$original/targets.dot" --build-dir "$original" doctor)
echo "$doctor" | jq -e '
  .data.scope.binary == "requested" and
  ([.data.gaps[].code] | index("missing_artifact")) == null
' > /dev/null || libscope_fail "original build has coverage gaps: $doctor"

why_original=$("$cli" -i "$original/targets.dot" --build-dir "$original" why config parser)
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
' > /dev/null || libscope_fail "lost original symbol evidence: $why_original"

set +e
cycles_original=$("$cli" -i "$original/targets.dot" cycles --fail)
status=$?
set -e
[ "$status" -eq 1 ] || libscope_fail "original cycle gate should exit 1, got $status: $cycles_original"
echo "$cycles_original" | jq -e '
  (.data.cycles | length) == 1 and
  (.data.cycles[0].members | sort) == ["config", "logging", "parser"]
' > /dev/null || libscope_fail "unexpected original cycles: $cycles_original"

libscope_stage "simulate removing config -> parser in memory"
simulated=$("$cli" -i "$original/targets.dot" --without config parser cycles --fail)
echo "$simulated" | jq -e '
  .data.cycles == [] and .without == [["config", "parser"]]
' > /dev/null || libscope_fail "simulated removal did not break the cycle: $simulated"

# The prediction never modifies the input: the declared cycle and edge remain.
set +e
still=$("$cli" -i "$original/targets.dot" cycles --fail)
status=$?
set -e
[ "$status" -eq 1 ] || libscope_fail "input cycle gate should still exit 1, got $status"
echo "$still" | jq -e '(.data.cycles | length) == 1' > /dev/null \
  || libscope_fail "simulation leaked into the input graph: $still"
echo "$("$cli" -i "$original/targets.dot" graph)" | jq -e \
  '.data.edges | any(. == ["config", "parser", "PRIVATE"])' > /dev/null \
  || libscope_fail "input graph lost the declared config -> parser link"

libscope_stage "rebuild the repaired variant independently"
cycles_repaired=$("$cli" -i "$repaired/targets.dot" cycles --fail)
echo "$cycles_repaired" | jq -e '.data.cycles == []' > /dev/null \
  || libscope_fail "repaired build still reports a cycle: $cycles_repaired"
echo "$("$cli" -i "$repaired/targets.dot" graph)" | jq -e \
  '.data.edges | all(. != ["config", "parser", "PRIVATE"])' > /dev/null \
  || libscope_fail "repaired graph still declares config -> parser"

# The independently rebuilt graph agrees with the simulation prediction.
repaired_edges=$("$cli" -i "$repaired/targets.dot" graph | jq -c '.data.edges')
echo "$("$cli" -i "$original/targets.dot" --without config parser graph)" | jq -e \
  --argjson repaired "$repaired_edges" '.data.edges == $repaired' > /dev/null \
  || libscope_fail "simulated graph and rebuilt graph disagree"

why_config=$("$cli" -i "$repaired/targets.dot" --build-dir "$repaired" why config parser)
echo "$why_config" | jq -e '
  .data.relationship == "unreachable" and
  .data.symbols.references == []
' > /dev/null || libscope_fail "repaired config still sees parser: $why_config"

why_client=$("$cli" -i "$repaired/targets.dot" --build-dir "$repaired" why client parser)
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
' > /dev/null || libscope_fail "evidence did not move with reload.cpp.o: $why_client"

# The moved reference is present in the original config archive and follows
# reload.cpp.o into the repaired client archive.
nm -A -g "$original/libconfig.a" | grep -q 'libconfig.a.*_Z5parsev' \
  || libscope_fail "original config archive lost the _Z5parsev reference"
nm -A -g "$repaired/libconfig.a" | grep -q '_Z5parsev' \
  && libscope_fail "repaired config archive still references _Z5parsev"
nm -A -g "$repaired/libclient.a" | grep -q 'libclient.a.*_Z5parsev' \
  || libscope_fail "repaired client archive lacks the moved _Z5parsev reference"

libscope_stage "negative control: requested archive missing"
# A disposable copy of the original build with the provider archive removed.
# Coverage must turn partial and the declared relation must survive; missing
# evidence must never be reported as a confident zero.
control="$work/control"
cp -r "$original" "$control"
rm "$control/libparser.a"

doctor_control=$("$cli" -i "$control/targets.dot" --build-dir "$control" doctor)
echo "$doctor_control" | jq -e '
  .data.scope.binary == "requested" and
  ([.data.gaps[].code] | index("missing_artifact")) != null
' > /dev/null || libscope_fail "doctor missed the missing archive: $doctor_control"

why_control=$("$cli" -i "$control/targets.dot" --build-dir "$control" why config parser)
echo "$why_control" | jq -e '
  .data.relationship == "direct" and
  (.data.scopes | length) > 0 and
  .data.symbols.coverage == "partial" and
  ([.data.symbols.gaps[].code] | index("missing_artifact")) != null and
  .data.removal_safe != true
' > /dev/null || libscope_fail "missing evidence became a confident zero: $why_control"

# The user's build products are untouched: the original build still works.
out=$("$original/demo")
[ "$out" = "log_calls=2" ] || libscope_fail "original executable changed: $out"
[ -f "$original/libparser.a" ] || libscope_fail "negative control deleted a user archive"

echo "repair OK: investigation, simulation, independent rebuild and runtime all agree"
