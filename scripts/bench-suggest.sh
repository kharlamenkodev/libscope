#!/usr/bin/env bash
# Benchmark `libscope suggest` on a release build against a 20,000-node
# chain and a dense 200-node directed group. Reports elapsed wall time and
# peak resident memory per run. No timing threshold is asserted: numbers
# are recorded in docs/benchmarks.md for a documented runner only.
#
# Usage: bash scripts/bench-suggest.sh [MAX_EVALUATIONS]  (default 1000)
set -euo pipefail
cd "$(dirname "$0")/.."

max_eval_value=${1:-1000}

cargo build --locked --release
bin=target/release/libscope
work=$(bash scripts/gen-suggest-bench.sh)

run() {
  local name=$1 input=$2 target=$3
  echo "== $name =="
  echo "input: $input (target $target, --max-evaluations $max_eval_value)"
  /usr/bin/time -f "elapsed=%es max_rss_kb=%M" "$bin" \
    -i "$work/$input" suggest "$target" --max-evaluations "$max_eval_value" \
    > /dev/null
}

uname -a
rustc --version
git rev-parse HEAD
run "chain-20000" chain.dot t10000
run "dense-200" dense.dot t0
echo "fixtures: $work"
