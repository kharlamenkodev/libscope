# Benchmarks

Measured with `bash scripts/bench-suggest.sh` (fixtures from
`scripts/gen-suggest-bench.sh`, both deterministic). The script builds the
release binary, then runs `suggest` on each fixture with
`--max-evaluations N` and reports elapsed wall time and peak resident
memory from `/usr/bin/time -v`.

These numbers describe one documented runner. They are not universal
runtime limits, and no timing threshold is asserted in CI until a
representative legacy build is measured.

## Runner

- Commit: `79a45fd` (T11 baseline) with the T12 changes uncommitted on top
- Toolchain: rustc 1.94.0 (4a4ef493e 2026-03-02), edition 2024
- Hardware: Linux kharlamenk-vps-1 6.8.0-149-generic x86_64 (Ubuntu)
- Build flags: `cargo build --locked --release` (default release profile)
- Binary: `target/release/libscope`

## Fixtures

- `chain.dot` — 20,000-node chain `t0 -> t1 -> ... -> t19999`, no cycles;
  queried at target `t10000`, so `suggest` reports zero candidates and the
  run measures parsing, indexing and the acyclic path.
- `dense.dot` — complete directed group on 200 nodes without self-links
  (39,800 edges, one SCC, 39,800 candidate pairs); queried at target `t0`.
  Every removal leaves the group strongly connected, so all scores tie and
  ranking falls back to canonical order.

## Measurements (MAX_EVALUATIONS = 1000)

| Case | Candidates | Evaluated | Elapsed | Peak RSS |
| --- | --- | --- | --- | --- |
| chain-20000 | 0 | 0 | 0.10 s | 23,636 KB |
| dense-200 | 39,800 | 1,000 | 17.6 s | 27,092 KB |

## Observations

- The 20,000-node chain parses and indexes in about a tenth of a second;
  the acyclic group reports zero candidates with both truncation flags
  false, independent of the budget flags.
- On the dense group each evaluated candidate re-runs Kosaraju on the
  group, so cost grows linearly with the evaluation budget at roughly
  15–20 ms per candidate on this runner. A 10,000-evaluation run of the
  same fixture took 178 s (peak RSS 66,136 KB), consistent with that
  per-candidate cost.
- The output limit (`--limit`) is applied after scoring and sorting and
  does not change evaluation cost; peak RSS is dominated by the input DOT
  and the pair list, not by the result size.

## Reproduce

```sh
bash scripts/bench-suggest.sh          # default budget 1000
bash scripts/bench-suggest.sh 10000    # larger evaluation budget
```

The generator writes `chain.dot` and `dense.dot` into a fresh temporary
directory (or the directory passed as its first argument) and prints the
directory path.
