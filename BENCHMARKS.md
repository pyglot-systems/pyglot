# Reproducing the benchmarks

Pyglot uses Criterion to measure selected scanner construction/scanning and parser construction/execution workloads. These commands reproduce the checked-in harness; results are local measurements, not general performance guarantees.

## Commands

Run from the repository root with the toolchain in [`rust-toolchain.toml`](rust-toolchain.toml):

```sh
cargo bench -p pyglot --bench lex -- --noplot
cargo bench -p pyglot --features backend-bench --bench parser_backend -- --noplot
```

The lexical benchmark uses a short CI-friendly Criterion configuration (10 samples, 200 ms warm-up, 1 s measurement). The parser-backend benchmark uses Criterion defaults. Record the commit, `rustc --version --verbose`, operating system, CPU model, and Criterion estimates when sharing results. Keep comparisons on the same host and toolchain where practical; do not compare one isolated workload number as end-to-end throughput.

## What the measurements include

### Lexical scanner (`core/benches/lex.rs`)

- **`build/*`** constructs a `GlobalScannerPlan` from an already-built `LexicalSpec`. The source-language parse and `LexicalSpec` construction are outside the measured operation.
- **`scan/*`** scans a preallocated source with a prebuilt plan. Workloads cover representative language text, Unicode-heavy identifiers, overlap-heavy keywords, a maximal-munch backing-up case, and a large JSON-like input. Each scan runs to physical EOF and asserts that the input did not end in lexical failure. Criterion reports bytes/second from each exact UTF-8 input length.
- Source allocation and plan construction are excluded from steady scanning timings. The backing-up workload is a stress shape, not a general complexity result derived from a timing.
- The unit test `report_retained_automaton_memory_for_scanner_families` records `regex-automata` heap estimates for NFA-at-determinization and retained DFA storage. It does not report peak RSS, total plan storage, or construction-time peak memory.

### Parser backend (`core/benches/parser_backend.rs`)

- **`build/*`** measures canonical/derived LR and ELR helper artifacts and related compiled-plan helpers. It does **not** measure authored-source `ParserPlan::build`; the public JSON `ParserPlan` is constructed once during benchmark setup, outside the timed closures.
- **`artifact/*`** measures in-memory canonical grammar and parser-plan artifact export/import. It excludes filesystem I/O, process restart, and separate artifact-validation timing.
- **`execute/parser-plan-json-*`** measures the public `ParserPlan::parse` boundary on accepted, pre-tokenized small, long, and nested JSON token streams. Lexing and token allocation are outside the timed loop; the token source is reset for each parse.
- **`execute/lr-*` and `execute/elr-*`** compare the listed in-repository backend/runtime representations on shared token streams. They are implementation experiments, not a general comparison across parser generators.
- **`build+execute/elr-json/first-parse`** intentionally combines construction and one parse; do not compare it directly with isolated build or steady-state execution rows.
- Recursive and expression workloads compare interpreted and compiled ELR paths. The `backend-bench` feature enables profiling instrumentation, so measurements from this command include that feature’s effects and should be compared only with runs using the same feature/configuration.

The harness asserts that accepted-workload inputs remain accepted, so a no-op or invalid input cannot produce a plausible timing. The benchmark group printed by Criterion is `parser-backend`; the Cargo bench target is named `parser_backend`.

## Interpretation

These benchmarks isolate specific lifecycle phases and token shapes. Parser execution timings use a prebuilt plan and token source, not source-to-AST end-to-end throughput. Scanner timings include the scanning loop but exclude allocation of the source text and construction of its plan. Artifact timings use byte buffers rather than files or inter-process transport.

Criterion output depends on host load, CPU scaling, compiler, and configuration. Publish any measured result together with the workload name, repository revision, toolchain, host CPU/OS, and the full command. Do not treat an earlier run or a benchmark result from a cited paper as evidence for current Pyglot performance.
