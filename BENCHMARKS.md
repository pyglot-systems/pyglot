# Reproducing the benchmarks

Pyglot uses Criterion to measure selected scanner construction/scanning and parser construction/execution workloads. These commands reproduce the checked-in harness; results are local measurements, not general performance guarantees.

## Commands

Run from the repository root with the toolchain in [`rust-toolchain.toml`](rust-toolchain.toml):

```sh
cargo bench -p pyglot --bench lex -- --noplot
cargo bench -p pyglot --bench lex -- --noplot contextual/
cargo test -p pyglot --lib inactive_prefix_workload_reports_scanned_bytes_and_recognizer_restarts -- --nocapture
cargo bench -p pyglot --features backend-bench --bench parser_backend -- --noplot
cargo bench -p pyglot --bench parser_runtime -- --noplot
cargo bench -p pyglot --features backend-bench-unprofiled --bench approved_parser_paths -- --noplot --save-baseline run-01
cargo bench -p pyglot --bench parser_allocations
# Structural capability paths (per-path runtime; one-shot allocation/retention diagnostic)
cargo bench -p pyglot --bench structural_paths -- --noplot
cargo bench -p pyglot --bench structural_allocations
# ELR snapshot-mode experiments (benchmark-only)
cargo bench -p pyglot --features backend-bench --bench parser_snapshot_allocations
cargo bench -p pyglot --features backend-bench-unprofiled --bench parser_snapshot_runtime -- --noplot
cargo bench -p pyglot --features backend-bench-unprofiled --bench parser_snapshot_e2e -- --noplot
cargo bench -p pyglot --features backend-bench-unprofiled --bench parser_snapshot_e2e_allocations
```

The lexical benchmark uses a short CI-friendly Criterion configuration (10 samples, 200 ms warm-up, 1 s measurement). The parser-backend benchmark uses Criterion defaults. Record the commit, `rustc --version --verbose`, operating system, CPU model, and Criterion estimates when sharing results. Keep comparisons on the same host and toolchain where practical; do not compare one isolated workload number as end-to-end throughput.

## What the measurements include

### Lexical scanner (`core/benches/lex.rs`)

- **`build/*`** constructs a `GlobalScannerPlan` from an already-built `LexicalSpec`. The source-language parse and `LexicalSpec` construction are outside the measured operation.
- **`scan/*`** scans a preallocated source with a prebuilt plan. Workloads cover representative language text, Unicode-heavy identifiers, overlap-heavy keywords, a maximal-munch backing-up case, and a large JSON-like input. Each scan runs to physical EOF and asserts that the input did not end in lexical failure. Criterion reports bytes/second from each exact UTF-8 input length.
- Source allocation and plan construction are excluded from steady scanning timings. The backing-up workload is a stress shape, not a general complexity result derived from a timing.
- The unit test `report_retained_automaton_memory_for_scanner_families` records `regex-automata` heap estimates for NFA-at-determinization and retained DFA storage. It does not report peak RSS, total plan storage, or construction-time peak memory.

### Contextual scanner (`core/benches/lex.rs`)

The `contextual/*` groups extend the existing lexical Criterion target; they add no benchmark framework or Cargo target. Their paired workload uses `A = /a/` plus `LONG = /a+b/` on 1,024 ASCII `a` bytes. The global plan allows both rules; the contextual plan admits only `A`. Both paths must emit the same 1,024 one-byte `A` tokens before timing. The inactive `LONG` expression can remain live through the tail, so this is a targeted rescan diagnostic, not representative-language throughput.

- **Full scan** uses alternating pair order and returns each side’s own elapsed scan duration. It reports `Elements(1024)`; divide total scan time by 1,024 for the observed per-token scan cost. Plan creation, public context-handle construction, source allocation, and scanner construction are excluded. Both implementations include their normal peek/request and commit/bump work; contextual requests still perform their per-call plan-bound handle validation.
- **Setup** measures global plan build, contextual plan build, and `ContextualScannerPlan::context` lookup on a prebuilt plan as separate Criterion ids. The lookup microbenchmark includes participant canonicalization, table search, and bound-handle creation; it is not included in the prebound scan groups. These are standalone per-path estimates, not an alternating-pair A/B comparison.
- **One-token costs** separately measure global `peek+bump`, contextual `request` only, and contextual `request+commit` on input `a`. Criterion `iter_batched` excludes scanner construction. These absolute path costs are reported apart from full-scan totals; because the ids are not alternating-paired, no subtractive commit-only delta or cross-id A/B claim is made.
- **Work counters** are collected separately by [`inactive_prefix_workload_reports_scanned_bytes_and_recognizer_restarts`](core/src/lex/tests.rs), whose test-only counters observe each byte transition and each recognizer invocation in the same 1,024-byte workload. They are diagnostics, not instrumented timing results; release Criterion code has no counter updates. The counters are equal for both policies: the explicit context filters candidate acceptance but currently does **not** reduce DFA transition work or recognizer restarts on this inactive-prefix workload.

The Criterion target reuses the lexical harness configuration (10 samples, 200 ms warm-up, 1 s measurement). The paired order mitigates run-level drift but does not remove cache, frequency, or scheduler noise. Keep every labeled result, including cases where the contextual path is slower or inconclusive. **Historical percentage changes are not reliable** across different runs, hosts, toolchains, inputs, or configurations. Make A/B claims only from the alternating paired full-scan samples; use the other groups as separately reported absolute cost diagnostics, not comparisons or a general speedup claim.

### Parser backend (`core/benches/parser_backend.rs`)

- **`build/*`** measures canonical/derived LR and ELR helper artifacts and related compiled-plan helpers. It does **not** measure authored-source `ParserPlan::build`; the public JSON `ParserPlan` is constructed once during benchmark setup, outside the timed closures.
- **`artifact/*`** measures in-memory canonical grammar and parser-plan artifact export/import. It excludes filesystem I/O, process restart, and separate artifact-validation timing.
- **`execute/parser-plan-json-*`** measures the public `ParserPlan::parse` boundary on accepted, pre-tokenized small, long, and nested JSON token streams. `execute/parser-plan-json-list-512` adds a 512-element array to expose larger stack/candidate workloads. Lexing and token allocation are outside the timed loop; the token source is reset for each parse.
- **`parser_runtime`** measures the production public `ParserPlan::parse` path without the `backend-bench` profiling feature. It includes a small JSON case, a pretokenized 512-element JSON list, and a depth-128 expression; plan construction and token allocation are outside the timed loop.
- **`parser_allocations`** is a separate one-shot diagnostic that counts allocator calls and requested bytes during one public parse per workload. It is not a timing harness; its counting global allocator is isolated to that executable, and input/plan setup occurs before each measurement window.
- **`execute/lr-*` and `execute/elr-*`** compare the listed in-repository backend/runtime representations on shared token streams. They are implementation experiments, not a general comparison across parser generators.
- **`build+execute/elr-json/first-parse`** intentionally combines construction and one parse; do not compare it directly with isolated build or steady-state execution rows.
- Recursive and expression workloads compare interpreted and compiled ELR paths. The `backend-bench` feature enables profiling instrumentation, so measurements from this command include that feature’s effects and should be compared only with runs using the same feature/configuration.

The harness asserts that accepted-workload inputs remain accepted, so a no-op or invalid input cannot produce a plausible timing. The benchmark group printed by Criterion is `parser-backend`; the Cargo bench target is named `parser_backend`.

### Paired runtime benchmark (`core/benches/approved_parser_paths.rs`)

This isolated target is a benchmark for the dense-LR versus persistent-arena ELR slice. It registers exactly two timed implementations per accepted JSON token stream: the benchmark-only dense LR(1) reference built from the same checked-in JSON grammar via right-linearization, and the production `ParserPlan` runtime invoked with const mode `1` (persistent arena). `DenseLrBenchmarkPlan` constructs only the canonical LR reference and dense table; it does not construct any other representation or stack-mode artifacts. The ELR side uses `ParserPlan::build`, not `ElrBenchmarkPlan`, to construct the production parser plan.

The `json-small`, `json-long`, `json-nested`, and 512-item list fixtures share token names across both implementations. Plans, token vectors, and named-token to LR-ID conversion are outside timing. The dense LR closure runs over a preallocated `&[u32]`; the ELR closure resets a preallocated `VecTokenSource` and calls the hidden benchmark-only `parse_with_snapshot_root_mode::<1>` entry point. Thus this is steady-state tokenized recognition, not lexing, plan construction, source-to-AST latency, or a perfectly identical input-interface cost comparison. Every fixture is asserted accepted by both runtimes before it is registered.

The target fixes 30 Criterion samples, 500 ms warm-up, and 2 s measurement per benchmark. Run three independent invocations with distinct `--save-baseline` names for controlled repeats; retain Criterion `sample.json` and `estimates.json` for each repeat. For example:

```sh
taskset -c 2 cargo bench -p pyglot --features backend-bench-unprofiled --bench approved_parser_paths -- --noplot --save-baseline run-01
taskset -c 2 cargo bench -p pyglot --features backend-bench-unprofiled --bench approved_parser_paths -- --noplot --save-baseline run-02
taskset -c 2 cargo bench -p pyglot --features backend-bench-unprofiled --bench approved_parser_paths -- --noplot --save-baseline run-03
```

Pinning the process to one logical CPU is recommended where available.

### ELR snapshot-mode experiments

These targets are benchmark-only alternatives to the production vector-root path. The hidden `ParserPlan::parse_with_snapshot_root_mode` entry point in `core/src/parser.rs` is available only with `backend-bench`; `ROOT_MODE` values 0, 1, and 2 select vector, persistent-arena, and hash-consed-ID snapshots. The default feature set is unchanged, and ordinary `ParserPlan::parse` continues to select the production vector-root path.

- **`parser_snapshot_runtime`** (`core/benches/parser_snapshot_runtime.rs`) measures direct parsing of pre-tokenized streams with plans and token vectors prepared before timing. It uses `backend-bench-unprofiled` so release benchmark runs omit profile-counter updates; this is not a scanner or text-construction measurement.
- **`parser_snapshot_allocations`** (`core/benches/parser_snapshot_allocations.rs`) is a one-shot requested-allocation diagnostic for selected pre-tokenized parser workloads, built with `backend-bench`. It is not a timing run, RSS measurement, or peak-live-memory measurement.
- **`parser_snapshot_e2e`** (`core/benches/parser_snapshot_e2e.rs`) compares three paths for the same accepted workloads and snapshot modes: pre-tokenized parser execution, scanner-plus-parser over prebuilt text, and text construction plus scanner/parser. Parser and scanner plans are prepared outside timing; text construction is included only in the last path. The scanner uses small, benchmark-specific literal-only plans, so this is not an application-level pipeline.
- **`parser_snapshot_e2e_allocations`** (`core/benches/parser_snapshot_e2e_allocations.rs`) reports one-shot requested allocation traffic for those three paths. Setup is outside the measurement window except that text construction is included in its named path; the figures are not RSS or peak-live memory.

`backend-bench` enables profiling instrumentation. `backend-bench-unprofiled` implies it but compiles profile updates out of release benchmark runs; unit-test builds intentionally keep instrumentation so profile assertions continue to run. Do not compare profiled and unprofiled rows as if they were paired strategy measurements. The snapshot benchmarks do not change production mode selection.

This revision also contains a separate production token-storage change: `TerminalSymbol` now shares its `SimpleSymbol` backing with `Arc` (`core/src/pilot/token.rs`), preserving structural equality while making clones cheaper and construction allocate shared storage. Account for that independent change when comparing results across revisions; do not attribute its allocation/clone tradeoff to snapshot modes.

### Structural capability paths (`structural_paths`, `structural_allocations`)

`structural_paths` is a Criterion timing run over a fixed 512-item JSON-list workload that isolates each lifecycle path separately: parser-plan generation, ordinary recognition, structural plan preparation (schema), role-contract preparation, observed parsing with a discarding observer, tree construction, document construction, query compilation, query execution, and prepared-plan reuse across documents. It shows whether an optional structural capability leaks cost into ordinary recognition; comparisons are only valid within the same grammar, input, and host.

`structural_allocations` is a one-shot requested-allocation diagnostic over the same grammar at 128/512/2048 items. It reports allocation calls/bytes per path, retained live tree storage at 2048 items (node count, per-node bytes, one parent-edge id per non-root node, source bytes, schema kind count) using live `Vec` lengths rather than capacities, and per-document averages when a prepared plan and query are reused. These are not RSS, peak-live-memory, or wall-clock figures.

## Interpretation

These benchmarks isolate specific lifecycle phases and token shapes. Parser execution timings use a prebuilt plan and token source, not source-to-AST end-to-end throughput. Scanner timings include the scanning loop but exclude allocation of the source text and construction of its plan. Artifact timings use byte buffers rather than files or inter-process transport.

Criterion output depends on host load, CPU scaling, compiler, and configuration. Publish any measured result together with the workload name, repository revision, toolchain, host CPU/OS, and the full command. Do not treat an earlier run or a benchmark result from a cited paper as evidence for current Pyglot performance.
