#!/usr/bin/env bash
# Deterministic input generator for the `suggest` benchmark. Writes two
# CMake Graphviz exports into the directory given as $1 (default: a fresh
# temporary directory) and prints that directory on the last line.
set -euo pipefail

out=${1:-$(mktemp -d)}
mkdir -p "$out"

# A 20,000-node chain: no cycles; exercises parsing, indexing and the
# zero-candidate path of suggest.
chain_n=20000
{
  echo 'digraph "bench-chain" {'
  for ((i = 0; i < chain_n; i++)); do
    echo "\"t$i\" [ label = \"t$i\", shape = octagon ];"
    if ((i > 0)); then
      echo "\"t$((i - 1))\" -> \"t$i\" [ style = dotted ] // t$((i - 1)) -> t$i (PRIVATE)"
    fi
  done
  echo '}'
} > "$out/chain.dot"

# A dense directed group: 200 nodes, every ordered pair connected, no
# self-links. One SCC with 39,800 candidate pairs.
dense_n=200
{
  echo 'digraph "bench-dense" {'
  for ((i = 0; i < dense_n; i++)); do
    echo "\"t$i\" [ label = \"t$i\", shape = octagon ];"
  done
  for ((i = 0; i < dense_n; i++)); do
    for ((j = 0; j < dense_n; j++)); do
      if ((i != j)); then
        echo "\"t$i\" -> \"t$j\" [ style = dotted ] // t$i -> t$j (PRIVATE)"
      fi
    done
  done
  echo '}'
} > "$out/dense.dot"

echo "$out"
