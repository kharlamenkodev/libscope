# Libscope

Inspect CMake target dependencies from a terminal, coding agent, or CI job.
One offline Rust binary reads the main CMake Graphviz export and produces versioned JSON or a searchable, self-contained HTML report.

## Install or update

Install or update without Rust or administrator privileges.

```sh
curl -fsSL https://raw.githubusercontent.com/kharlamenkodev/libscope/main/install.sh | sh
```

From a checkout, run `sh install.sh`. The installer selects the latest stable
GitHub release for Linux x86-64 (glibc), macOS Apple Silicon or macOS Intel.
It verifies the archive against the release’s SHA-256 manifest and checks the
binary version before replacing `~/.local/bin/libscope`. Run it again to update.
It prints PATH instructions when needed and leaves shell startup files alone.

For a release without a binary for your machine, build from the matching GitHub
tag with Rust, Cargo and your platform’s build tools. On macOS, install the Xcode
Command Line Tools. The source option is explicit so a checksum failure always
stops a binary install.

```sh
LIBSCOPE_FROM_SOURCE=1 sh install.sh
```

Set `LIBSCOPE_VERSION` to pin a tag and `LIBSCOPE_INSTALL_DIR` to choose an
absolute directory. Both options work with either installation method.

```sh
LIBSCOPE_VERSION=v0.3.0 LIBSCOPE_INSTALL_DIR="$HOME/bin" sh install.sh
"$HOME/bin/libscope" --version
```

The installer uses curl, tar and either sha256sum or shasum. Run
`sh tests/install.sh` for offline tests. The Installer workflow packages and
smoke-tests native binaries on all three platforms. When publishing a release,
attach the three archives and combine their checksum entries into one
`SHA256SUMS` file.

## Try it

Use stable Rust with edition 2024 support. The included fixture needs no C++ compiler.

```sh
cargo install --locked --path .
libscope -i tests/targets.dot summary
libscope -i tests/targets.dot cycles
libscope -i tests/targets.dot path client logging
libscope -i tests/targets.dot why config parser
libscope -i tests/targets.dot doctor
libscope -i build/targets.dot --build-dir build why config parser
libscope -i tests/targets.dot deps parser --reverse --transitive
libscope -i tests/targets.dot --without config parser cycles --fail
libscope -i tests/targets.dot impact parser
libscope -i tests/targets.dot hotspots --limit 10
libscope -i tests/targets.dot simulate config parser
libscope -i tests/targets.dot report demo-report.html
```

The example has four targets. The cycle is config → parser → logging → config.
Client depends on parser and sits outside the cycle. Removing config → parser in memory breaks the loop.

## Original and repaired demo builds

The `example` directory builds one source tree two ways. By default `reload()` is
compiled into `config` and `config` links `parser`, producing the cyclic build.
With `-DLIBSCOPE_REPAIRED=ON`, `reload()` moves into `client` and the
`config → parser` link disappears, so the cycle is gone without any simulated
removal. Both builds link the `demo` executable, which calls `run()` and
`reload()` and prints `log_calls=2` (each `log_error` call adds `verbosity()`,
so anything else exits nonzero).

From the repository root:

```sh
# Build both variants in isolated directories, run them, and check the
# graphs with the CLI: only the original reports the cycle.
bash tests/demo.sh

# Or drive a single variant yourself:
cmake -S example -B build/demo -DLIBSCOPE_REPAIRED=ON --graphviz="$PWD/build/demo/targets.dot"
cmake --build build/demo
build/demo
libscope -i build/demo/targets.dot cycles --fail
```

`cycles --fail` exits 1 on the original graph and 0 on the repaired one. The smoke test also asks `why config parser` with the build directory: the original build identifies `_Z5parsev` / `parse()` in `reload.cpp.o` of `libconfig.a`, provided by `parser.cpp.o` of `libparser.a`; in the repaired build that reference has moved with `reload.cpp.o` into `libclient.a`.

## Prove a repair end to end

`tests/repair.sh` is one reproducible walkthrough from finding a cycle to proving the repaired executable still works. It builds both variants in disposable directories and runs only the built CLI against the real CMake outputs; each stage echoes its name and a failure prints the captured CLI JSON. Run it from the repository root:

```sh
bash tests/repair.sh
```

The annotated sequence it performs:

1. **Runtime oracle.** Build the original and repaired demos, run both executables and require `log_calls=2`. This is the independent ground truth no graph query can replace.
2. **Investigate.** On the original build, `doctor` must report full coverage (no `missing_artifact`), `why config parser` must trace `_Z5parsev` (`parse()`) from `reload.cpp.o` in `libconfig.a` to `parser.cpp.o` in `libparser.a`, and `cycles --fail` must exit 1 with exactly the group `config, logging, parser`.
3. **Simulate.** `libscope -i targets.dot --without config parser cycles --fail` predicts a cycle-free graph and exits 0. The input DOT is never modified: a fresh `cycles --fail` on it must still exit 1 and the declared edge must remain. Simulation predicts; it never proves.
4. **Rebuild independently.** The repaired build is ground truth #2: its graph has no `config → parser` edge and no cycle, the simulated edge set equals the rebuilt one, `why config parser` is now `unreachable`, and the reference followed `reload.cpp.o` into `libclient.a` (checked with `nm -A -g` against the archives).
5. **Negative control.** A disposable copy of the build with `libparser.a` deleted must make `doctor` report `missing_artifact` and `why` report `coverage: "partial"` while keeping `relationship: "direct"` and the declared scopes. Missing evidence must never be presented as proof a link is unnecessary — if the walkthrough ever observed a confident zero here, it fails. The user's build products are never touched.

The same gate statuses and the negative control are also covered by `cargo test --locked --test repair` with local fixtures, so `cargo test` alone still catches regressions in the gate contract without a C++ toolchain.

## Use your own project

From the source root, substitute your normal build directory and configuration options. CMake runs project configuration code, so use a trusted checkout. Libscope itself never invokes CMake.

```sh
cmake -S . -B build --graphviz="$PWD/build/targets.dot"
libscope -i build/targets.dot summary
libscope -i build/targets.dot graph > build/graph.json
libscope -i build/targets.dot report build/dependencies.html
```

For large projects, merge these options into build/CMakeGraphVizOptions.cmake before export. They suppress the extra per-target files.

```cmake
set(GRAPHVIZ_GENERATE_PER_TARGET FALSE)
set(GRAPHVIZ_GENERATE_DEPENDERS FALSE)
```

Check for filters in that file and the source directory. Use the default node format. Export each relevant preset and platform separately. Scope follows the edge styles in the CMake export. A → B means A depends on B.

## Agent contract

Start with summary and request only the relevant subgraph or path. Pass global flags before the command. Use canonical target names from graph. No interactive prompts, background services, or network calls.

| Command | Result under data |
| --- | --- |
| summary | targets, links, cyclic_groups, cyclic_targets |
| graph | nodes keyed by name with [kind, aliases], edges as [from, to, scope] |
| cycles [--fail] | cycles with sorted members, count of distinct internal connections and one concrete closed path per group |
| deps NAME [--reverse] [--transitive] | sorted targets, optionally consumers or all reachable targets excluding the start |
| path FROM TO | shortest nonempty path or null if unreachable |
| impact NAME | direct and transitive consumer names, fan-in, fan-out, consumer count, scc_size, is_cyclic and cyclic_outgoing_links |
| hotspots [--limit N] | targets ranked by descending unique fan-in plus fan-out, then name; N defaults to 20 and must be at least 1; returned and total counts are reported |
| simulate FROM TO | from, to, removed_scopes, before group summary, after residual groups, cyclic targets before and after, largest remaining cyclic size and remaining cyclic links |
| suggest TARGET [--max-evaluations N] [--limit K] | target, group summary, cyclic targets before, candidate totals (total_candidates, evaluated, returned), truncation flags, the canonical selection_order, and ordered rows with per-row before/after counts, raw reductions and an evidence summary (see below) |
| why FROM TO | from, to, relationship, scopes per path hop, path and hops over declared links; with --build-dir, member-level ELF symbol observations and build coverage gaps; with --depfiles, header prerequisite evidence |
| doctor | scope, selected configuration, per-target artifact states, a header evidence summary and sorted evidence gaps |
| report FILE [--target TARGET] | path to a newly created HTML file, existing files are protected; --target embeds the ranked removals and their evidence for the selected group |

Success writes one JSON object to stdout. Exit 0 means success. Exit 1 means cycles --fail found cycles and still returned the result. Exit 2 means invalid input, arguments or I/O failure, with a JSON error on stderr. Help and version are human-readable. Repeat --without FROM TO to model multiple direct link removals together. This drops all scopes for each pair and never modifies the input. The HTML report represents the resulting graph.

impact reports who depends on one target, computed on the collapsed directed index where duplicate scopes of the same pair become a single connection. fan_in and fan_out count unique incoming and outgoing connections; an explicit self-link counts once in each direct direction. direct_consumers are the sorted immediate consumers and transitive_consumers all sorted reachable consumers, excluding the target itself even on cycles, so consumers are never double counted. scc_size is the size of the target's strongly connected component, is_cyclic is true for multi-target components and for singletons with a self-link, and cyclic_outgoing_links counts the target's own outgoing connections into its component (distinct from the total links inside the component).

hotspots ranks targets by descending unique fan-in plus fan-out, breaking ties by canonical name. The requested number of rows is selected by that cheap ranking before expensive transitive consumer traversals run, so limiting work also bounds runtime. The selection order is: rank all targets by connectivity, take the first N, then compute transitive consumer counts only for those rows. Both commands read the DOT alone, respect --without, and report unknown targets with exit 2; a hotspots --limit below 1 is rejected with exit 2.

simulate FROM TO previews removing one declared connection that lies inside a cyclic group. before summarizes the original group (sorted members and distinct internal connections); after lists every residual cyclic group restricted to the original member set, sorted by size then members, with exact before/after cyclic target counts, the largest remaining cyclic group size (zero when no cycle remains) and the remaining cyclic links. Only the affected group is recomputed: a single internal removal can split a group but never merges separate groups, erases isolated nodes, or alters other groups, and the input DOT is never modified. removed_scopes lists every declared scope of the removed pair. A missing pair, an unknown target, or a pair that does not belong to a cyclic group exits 2 with an error JSON that points at --without FROM TO, which remains the way to remove arbitrary direct links before any command runs.

suggest TARGET ranks the candidate removals inside the cyclic group containing one target, resolved by canonical target name. Every distinct internal directed pair of the group is enumerated once in canonical order and evaluated independently against the unmodified group; the input DOT is never changed. Rows carry compact before/after counts (cyclic_targets_before, cyclic_targets_after, largest_remaining_cyclic_size) plus the raw reductions freed (cyclic targets dropped) and shrink (largest cyclic group shrunk by). Ordering is descending freed, descending shrink, then ascending from and to, so equally useful candidates stay deterministic; candidates with no improvement are kept so every available choice is visible. A known acyclic target returns its singleton group with zero candidates (every count zero, both truncation flags false) and still exits 0; an unknown target exits 2.

The two budgets are independent. `--max-evaluations N` scores only the first N pairs of the canonical selection order — evaluation stops before the next pair is scored, even when `--limit` is small — and `--limit K` keeps only the best K rows after scoring and sorting. Omitting either leaves that side unlimited. The result reports total_candidates (distinct internal pairs of the selected group), evaluated, returned, evaluation_truncated (true when N stopped scoring early) and output_truncated (true when K dropped rows), plus selection_order, the evaluated pairs in canonical order, kept separate from the benefit ranking of rows. A truncated result is a partial sample of the prefix, never an exhaustive ranking; when evaluation_truncated is true the best pair of the group may be unscored. Both flags must be at least 1; zero, negative or non-numeric values are rejected with exit 2. With budgets at or above the group totals the rows equal the unbounded result exactly.

The ranking is purely structural, computed on declared links alone: no candidate is advertised as safe to remove or as a globally optimal repair, and missing build or symbol evidence is never treated as a rank advantage. Rows are previews only — run simulate FROM TO on one pair to see its full residual cyclic groups, then confirm any real change with an actual rebuild and test run.

Each row also carries an `evidence` summary, joined after ranking so it can never change the order or the scores. With `--build-dir`, `symbols` counts the unique referring (artifact, member, raw symbol) tuples of FROM whose candidate providers include TO, with `coverage` complete or partial and the scan gaps. For symbols, `ambiguous` is counted per pair (references that name TO among their candidates), while `unresolved` is counted per referring target: a reference no selected artifact defines has no provider to filter on, so it stays visible as uncertainty on every row of FROM. With `--depfiles`, `headers` counts the unique (translation unit, header) prerequisite tuples consumed by FROM and owned by TO, with ambiguous and unknown records of FROM kept visible. `observed` distinguishes an explicit zero (the source was collected and saw nothing) from a null source (not requested, or unavailable); when coverage is partial, `lower_bound` is true and the count is an explicit lower bound, never proof of absence. Each requested source is collected once per invocation. `estimated_effort` is always null: effort is never derived from structural scores or evidence counts. Without `--build-dir` and `--depfiles` the evidence fields are null and the rows are identical to a ranking computed from the DOT alone.

report FILE [--target TARGET] writes the same self-contained offline HTML report; with --target the report embeds a `suggest` section with exactly the rows `suggest TARGET` returns for the same flags, so a reviewer can compare structural benefit with the observed symbol and header evidence in one offline file. The cyclic-group view lists the ranked rows with expandable per-row evidence details and gaps; opening a report with networking disabled shows the same content, because no remote resource is ever fetched. An unknown --target, invalid input or a protected existing output file exits 2 and leaves any existing output file byte-identical: the report is only written after every query succeeded.

why reports the declared relationship for one target pair. `direct` means a declared link connects the pair, `indirect` means a shortest declared path needs at least one intermediate target, and `unreachable` means no declared path exists; the path and hops fields are null in that case. scopes lists every declared scope for each consecutive pair on the path. Without --build-dir the command reads only the DOT export, writes no files, and never reports a link as safe to remove.

With --build-dir, why also scans the selected build's static archives and standalone ELF relocatable objects once per invocation. The `symbols` field is separate from the declared fields and is marked `measured_on_selected_build`, including when --without changes the declared path. Each reference contains its lossless raw identity, a readable demangled name when possible, the referring archive member, the binding strength of the reference itself (`weak`), and every exact-byte candidate provider. Identical provider observations are deduplicated by target, artifact and member, and `resolution` reports `unresolved`, `single_candidate` or `ambiguous` independently of binding strength and coverage. A reference with no candidate is reported as `unresolved` at consumer scope; it is never presented as proof that a dependency is unnecessary. `requested_provider` records the target the query asked about and `requested_provider_candidate` says whether it is among the candidates; alternatives from other targets are always retained so ambiguity stays explainable. `coverage` is `complete` when every selected artifact scanned successfully and `partial` when any gap was recorded; an omitted scan is reported by the absence of the `symbols` field, so unknown coverage is never a numeric zero. `partial` can mean a scan failed or degraded, or simply that a non-linkable target kind (for example an object library) was present in the selected build. A provider is only a candidate visible in the selected artifacts; archive evidence cannot prove which definition the final linker selected, and an ambiguous provider or a weak reference is a reason to inspect, not to remove a link. Missing requested artifacts remain coverage gaps. Present artifacts that are not eligible for member-level scanning are listed under `unsupported_artifacts`. Corrupt, unsupported, thin-archive or opaque-LTO artifacts and unreadable archive members become typed gaps under `symbols.gaps` while their valid siblings stay inspectable, so a partial scan never masquerades as empty evidence.

doctor reports which evidence was requested and what a selected build actually provides. Pass --build-dir before the subcommand to inspect an existing CMake build directory and --config NAME to select one configuration; a build with several configurations rejects an omitted selection with exit 2, as does an unknown name. Without --build-dir the binary scope is reported `not_requested` and the result carries no missing-binary warnings. Libscope never runs CMake and never modifies the build tree.

Setup recipe: the build must already contain CMake File API replies. To produce them, create a stateless codemodel-v2 query before configuring:

```sh
mkdir -p build/.cmake/api/v1/query
touch build/.cmake/api/v1/query/codemodel-v2
cmake -S . -B build            # re-run to regenerate the reply
libscope -i build/targets.dot --build-dir build doctor
```

doctor maps canonical DOT target names to the referenced codemodel target replies, resolves relative artifact paths against the build root and records each artifact as present, missing or unreadable. Interface and utility targets have no expected archive and never produce a missing warning. Gaps are sorted and carry a recovery hint; a successful partial-coverage run still exits 0. Gap codes:

- `no_file_api_reply` — the build directory has no File API reply; set up the query above and re-run CMake.
- `malformed_reply` — an index or codemodel reply is not valid JSON; regenerate the build directory with a supported CMake version.
- `incomplete_reply` — the index does not reference codemodel-v2 or a target lacks its referenced reply; re-run CMake configuration.
- `missing_target_reply` — a referenced target reply is missing or unreadable; re-run CMake configuration.
- `unmatched_dot_target` / `unmatched_build_target` — the DOT export and the selected configuration disagree; export the graph from the same configuration with cmake --graphviz.
- `missing_artifact` — a requested archive or executable was not compiled yet; run cmake --build. Exit stays 0 so the coverage gap stays visible.
- `unreadable_artifact` — the artifact exists but cannot be read; check file permissions.
- `unsupported_kind` — object libraries and unknown target kinds provide no linkable artifact.
- `ambiguous_mapping` — one artifact path is produced by multiple targets; inspect the build for duplicate outputs.
- `read_failure` — a present artifact could not be read; check file permissions and filesystem errors.
- `unsupported_format` — an artifact or member is not a static archive or relocatable ELF object, or could not be identified at all; replace the artifact to make its evidence complete.
- `unreadable_member` — one archive member could not be read or parsed; valid siblings are still scanned and stay inspectable.
- `opaque_lto` — an artifact or member is an opaque LTO object (`.gnu.lto`/`.llvm.lto` sections or raw bitcode); member-level symbols are unavailable unless it is compiled with fat LTO objects.
- `unsupported_thin_archive` — a thin archive embeds no member objects and arbitrary external member paths are never followed.

doctor runs the same requested scan diagnostics as why for every present, scannable artifact, so both commands agree about the same artifact gaps.

### Header prerequisites from dependency files

Pass `--depfiles DIR` before `why` or `doctor` (it requires `--build-dir`) to
read compiler-generated dependency files and surface compile-time coupling
that binary evidence cannot see: a pair can carry header evidence while
having zero known binary references, and a header-only relationship never
adds or removes a declared link.

Supported input is the documented GCC/Clang Make-style subset produced by
`-MD`/`-MMD`: one or more `targets: prerequisites` rules per file,
backslash-newline continuations, backslash-escaped spaces and backslashes,
and empty phony rules, which are ignored. Every regular file under `DIR` is
read recursively; no make or compiler is ever executed. Any other shape is
reported as a `malformed_depfile` gap rather than partially parsed.

Path assumptions: CMake drives the compiler with the build directory as
working directory, so relative prerequisite paths in a dependency file are
normalized against the build root reported by the codemodel (falling back to
`--build-dir`). Per the CMake File API reference, target-level `paths` and
`source` entries may be relative to the codemodel top-level source and build
directories; they are resolved against those roots (with `.` for the top
level itself). A relative source path that cannot be resolved because no
root is available is an explicit `unresolved_source_root` gap, because
ownership cannot be established.

A dependency file lists prerequisites; it never proves which include was
direct, so every record is emitted with `direct_include: false`. A rule's
consumer is matched only through unique source ownership or an unambiguous
object-name mapping (a `<name>.o` rule output whose `<name>` matches a source
file owned by exactly one target); ownership is never inferred from the
nearest directory. Header ownership comes only from explicit target source
metadata: one owner is `known`, several owners keep every candidate as
`ambiguous`, and no owner is `unknown`. Ambiguous and unknown records stay
visible in the output but are counted separately from `confirmed_pairs`, so
they can never be attributed to one provider by accident.

`why FROM TO` gains a `headers` section with per-record provenance
(`compiler_depfile`), the consumer source, the normalized prerequisite, the
ownership status and the selected configuration, plus counts and gaps. Known
owners other than `TO` drop out of a pair query while ambiguous and unknown
records remain visible. `doctor` reports a compact summary under `headers`
(`requested`, counts and gaps). Gap codes: `missing_depfiles_dir`,
`unreadable_depfile`, `malformed_depfile` and `unresolved_source_root`.


```json
{"schema_version":1,"without":[],"data":{"cyclic_groups":1,"cyclic_targets":3,"links":4,"targets":4}}
```

### Manual offline check for the enriched report

Generate a report with `libscope -i tests/targets.dot report review.html --target parser` (add `--build-dir`/`--depfiles` for evidence) and open `review.html` in a browser with networking disabled, for example `chromium --disable-features=NetworkService` or Firefox with Wi-Fi off. Verify by hand: the cyclic-group view shows the ranked rows in the same order as `suggest parser`; each row's evidence details expand to coverage, counts, lower-bound wording and gaps, and collapse again; target names in rows, details and navigation all match the JSON output even for long or unusual names; and the plain `report FILE` (no `--target`) still loads with the old navigation intact. No request may appear in the browser's network log.

## Design and limits

- src/cmake.rs imports the default CMake DOT dialect using regex. General DOT and custom node syntax are outside the contract.
- src/build.rs selects a configuration from CMake File API replies and reports artifact coverage as typed gaps. It reads an existing build only and invents no artifact paths.
- src/symbols.rs reads static archives and standalone ELF relocatable objects through the object crate, matches exact symbol bytes before demangling, and reports referring members plus candidate providers with binding strength, provider count and scan coverage as independent facts. Weak references, duplicate providers, unresolved symbols, thin archives, opaque LTO objects and unreadable members stay explicit; scan failures become typed gaps while valid siblings remain inspectable, never proof of absence.
- src/headers.rs parses the GCC/Clang Make-style dependency-file subset without executing make or compilers, normalizes relative prerequisite paths against the build root and derives header ownership only from explicit File API target sources. Prerequisite records never claim a direct include; ambiguous and unknown ownership stay visible and outside confirmed counts.
- src/lib.rs holds the target metadata, scoped links, petgraph index and queries. Iterative Kosaraju finds strongly connected components. Breadth-first search finds paths. src/metrics.rs computes impact and hotspot rankings on the collapsed directed index: one SCC membership map per invocation, unique neighbor counts, per-target cyclic outgoing links distinct from component link totals, and hotspots selected by connectivity before transitive traversals. Enumerating all simple cycles can be exponential, so the report exposes all internal links and one example per cyclic component. Plain and enriched HTML reports share one data generator (Graph::html_report); only the enriched report embeds a `suggest` section, and embedded JSON keeps its less-than escaping in both.
- src/suggest.rs ranks candidate removals inside one cyclic group and joins observed symbol and header evidence per (from, to) row after sorting, collecting each requested source once per invocation. Ranking stays purely structural; zero, unknown and partial coverage stay distinguishable per row.
- src/main.rs handles clap arguments, serde_json output, exit codes and file I/O. report.html is embedded at compile time.
- The graph describes configured CMake links. Linker symbol resolution, implicit header coupling, plugins loaded at runtime, and other builds need separate evidence. A simulated removal does not prove a build will succeed.

## Benchmarks

`bash scripts/bench-suggest.sh [MAX_EVALUATIONS]` builds the release binary and
times `suggest` on two deterministic generated fixtures: a 20,000-node chain
(no cycles, zero candidates) and a dense 200-node directed group (39,800
candidate pairs). It reports elapsed wall time and peak resident memory via
`/usr/bin/time -v`. Recorded measurements live in [docs/benchmarks.md](docs/benchmarks.md);
they describe one documented runner and are not universal runtime limits, so
no timing threshold is asserted in CI.

Run cargo fmt --check, cargo clippy --locked --all-targets -- -D warnings and cargo test --locked before contributing.
