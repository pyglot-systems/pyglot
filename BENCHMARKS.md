# Reproducing the benchmarks

Pyglot uses Criterion to measure selected scanner construction/scanning and parser construction/execution workloads. These commands reproduce the checked-in harness; results are local measurements, not general performance guarantees.

## Commands

Run from the repository root with the toolchain in [`rust-toolchain.toml`](rust-toolchain.toml):

```sh
cargo bench -p pyglot --bench lex -- --noplot
cargo bench -p pyglot --bench lex -- --noplot contextual/
cargo test -p pyglot --lib inactive_prefix_workload_reports_scanned_bytes_and_recognizer_restarts -- --nocapture
cargo test -p pyglot --lib forward_tokenization_inspects_linearly_with_shared_memo
cargo bench -p pyglot --features backend-bench --bench parser_backend -- --noplot
cargo bench -p pyglot --bench parser_runtime -- --noplot
cargo bench -p pyglot --features backend-bench-unprofiled --bench approved_parser_paths -- --noplot --save-baseline run-01
cargo bench -p pyglot --bench parser_allocations
# Consumability probe batching (one-shot; deterministic charges + wall-time medians)
cargo bench -p pyglot --features backend-bench --bench probe_batch_measurement
# Structural capability paths (per-path runtime; one-shot allocation/retention diagnostic)
cargo bench -p pyglot --bench structural_paths -- --noplot
cargo bench -p pyglot --bench structural_allocations
```

The lexical benchmark uses a short CI-friendly Criterion configuration (10 samples, 200 ms warm-up, 1 s measurement). The parser-backend benchmark uses Criterion defaults. Record the commit, `rustc --version --verbose`, operating system, CPU model, and Criterion estimates when sharing results. Keep comparisons on the same host and toolchain where practical; do not compare one isolated workload number as end-to-end throughput.

## What the measurements include

### Lexical scanner (`core/benches/lex.rs`)

- **`build/*`** constructs a `GlobalScannerPlan` from an already-built `LexicalSpec`. The source-language parse and `LexicalSpec` construction are outside the measured operation.
- **`scan/*`** scans a preallocated source with a prebuilt plan. Workloads cover representative language text, Unicode-heavy identifiers, overlap-heavy keywords, a maximal-munch backing-up case, and a large JSON-like input. Each scan runs to physical EOF and asserts that the input did not end in lexical failure. Criterion reports bytes/second from each exact UTF-8 input length.
- Source allocation and plan construction are excluded from steady scanning timings. The backing-up workload is a stress shape, not a general complexity result derived from a timing.
- The unit test `report_retained_automaton_memory_for_scanner_families` records `regex-automata` heap estimates for NFA-at-determinization and retained DFA storage. It does not report peak RSS, total plan storage, or construction-time peak memory.

### Contextual scanner (`core/benches/lex.rs`)

The `contextual/*` groups extend the existing lexical Criterion target; they add no benchmark framework or Cargo target. Their paired workload uses `A = /a/` plus `LONG = /a+b/` on 1,024 ASCII `a` bytes. The global plan allows both rules; the contextual plan admits only `A`. Both paths must emit the same 1,024 one-byte `A` tokens before timing. The inactive `LONG` expression can remain live through the tail, so this is a targeted rescan diagnostic, not representative-language throughput. A third variant, `contextual-prebound-memoized`, scans the same workload through `request_with`/`peek_with` with a caller-owned [`ContextualSuffixMemo`](core/src/lexer/suffix_memo.rs) that reuses negative suffix facts across restarts.

- **Full scan** runs all three variants once per iteration in a rotating order (global, plain contextual, memoized contextual) and returns the selected variant’s own elapsed scan duration, so every sample contains all variants under the same run conditions. It reports `Elements(1024)`; divide total scan time by 1,024 for the observed per-token scan cost. Plan creation, public context-handle construction, source allocation, and scanner construction are excluded. Both contextual variants include their normal peek/request and commit work; contextual requests still perform their per-call plan-bound handle validation. The memoized variant creates a fresh scanner and a fresh memo per timed unit — facts never survive into the next unit — and asserts its public memo diagnostic counters (`memo_hits() > 0`) after the timed region, never inside it.
- **Setup** measures global plan build, contextual plan build, and `ContextualScannerPlan::context` lookup on a prebuilt plan as separate Criterion ids. The lookup microbenchmark includes participant canonicalization, table search, and bound-handle creation; it is not included in the prebound scan groups. These are standalone per-path estimates, not an alternating-pair A/B comparison.
- **One-token costs** separately measure global `peek+bump`, contextual `request` only, and contextual `request+commit` on input `a`. Criterion `iter_batched` excludes scanner construction. These absolute path costs are reported apart from full-scan totals; because the ids are not alternating-paired, no subtractive commit-only delta or cross-id A/B claim is made.
- **Work counters** are collected separately by [`inactive_prefix_workload_reports_scanned_bytes_and_recognizer_restarts`](core/src/lexer/tests.rs), whose test-only counters observe each byte transition and each recognizer invocation in the same 1,024-byte workload. They are diagnostics, not instrumented timing results; release Criterion code has no counter updates. The counters are equal for both policies: the explicit context filters candidate acceptance but currently does **not** reduce DFA transition work or recognizer restarts on this inactive-prefix workload. The counters observe the plain `scan_at` path only; the memoized walk does not update them. The memoized variant’s own public diagnostics (checks, hits, endpoints inspected, fact entries) are asserted in the benchmark rather than timed, and its endpoint-inspection reduction — not the transition-byte counter — is the mechanism it measures.

The Criterion target reuses the lexical harness configuration (10 samples, 200 ms warm-up, 1 s measurement). The paired order mitigates run-level drift but does not remove cache, frequency, or scheduler noise. Keep every labeled result, including cases where the contextual path is slower or inconclusive. **Historical percentage changes are not reliable** across different runs, hosts, toolchains, inputs, or configurations. Make A/B claims only from the rotating paired full-scan samples, where every sample contains all three variants; use the other groups as separately reported absolute cost diagnostics, not comparisons or a general speedup claim.

#### Measured contextual result (suffix-memoization change)

On the paired inactive-prefix workload (`A = /a/`, inactive `LONG = /a+b/`, 1,024 ASCII `a` bytes), one Criterion run of `cargo bench -p pyglot --bench lex -- --noplot contextual/` on rustc 1.99.0-nightly (504869653 2026-08-03), Linux 7.2.11-zen1, AMD Ryzen 7 7840HS, with the harness configuration above:

| Variant | Median full-scan time | Per token | Throughput |
| --- | --- | --- | --- |
| `global-fast-path` | 858.83 µs | 838.7 ns | 1.19 Melem/s |
| `contextual-prebound` | 900.36 µs | 879.3 ns | 1.14 Melem/s |
| `contextual-prebound-memoized` | 223.30 µs | 218.1 ns | 4.59 Melem/s |

The memoized variant is **4.03× faster than the plain contextual request path** on this workload in the same run, with all variants rotating through each iteration. This is a measured improvement on this workload, not a general throughput claim. The theoretical bound is far larger — distinct facts are bounded by |Q|·(n+1), and convergent inactive stretches cost a constant number of endpoint inspections per restart — because the remaining per-token cost (proposal construction, commit, plan-bound handle validation, and the first DFA transitions of each walk) is unchanged. The structural shape is pinned deterministically by the lib test `forward_tokenization_inspects_linearly_with_shared_memo`: on a 512-byte all-`a` source the plain reference performs 131,328 byte scans (quadratic in the restart count), while the memoized path inspects at most 8·n endpoints and records at least n/2 hits. A standalone Python reference model of the same workload (an explanatory aid kept outside this repository) shows the same direction: 525,824 endpoint visits for the plain walk at n = 1,024 versus 3,071 with a shared memo (1,022 hits, 1,023 fact entries), and 8,394,752 versus 12,287 at n = 4,096.

#### Unsupported-mask fallback: direct delegation (2026-12-12)

The participation mask is fixed-width (128 rule bits), so a plan naming more
rules than that cannot be memoized. The memoized path previously still ran the
memoized walk under a placeholder zero mask: observationally identical, but
paying trail construction, per-iteration covers checks, and counter updates
that could never hit or store anything. It now delegates directly to ordinary
anchored recognition, so an unsupported plan runs the same recognition kernel
as the plain path, paying only the memoized API's fixed per-request dispatch
(the provenance pointer check and the supported/trail-budget check), and
observational identity with the plain path holds by construction.

- **Identity** is pinned by
  `unsupported_mask_memoized_stream_matches_plain_recognition` (a 129-rule
  plan; the full request stream including failure spans and EOF must match the
  plain path byte-for-byte, with every memo counter zero) and
  `plans_larger_than_the_fixed_mask_fall_back_without_divergence` (isolated
  walks at every offset, plus zero checks/hits/entries/rule-bits).
- **Bounded storage under adversarial context counts** is pinned by
  `adversarial_context_cycling_does_not_grow_the_fact_store`: cycling many
  participation masks over already-visited `(state, offset)` keys widens the
  stored masks (bounded by the rule count) but adds no fact entries and no new
  rule bits. Facts are purely additive, so a capacity-capped store would lose
  amortization only, never correctness.
- **Cost**: the `contextual/unsupported-mask-fallback` group pairs a plain
  scan with a memoized scan of the same 129-rule plan (256 two-byte tokens,
  alternating order within each sample). Post-fix, in one run: plain 16.145 µs
  [15.906–16.532], memoized 17.103 µs [16.848–17.587]. The residual is the
  memoized API's per-request dispatch (provenance pointer check and supported
  check), not fact bookkeeping. A separate one-shot comparison — recorded as
  the paired change of the
  `contextual/unsupported-mask-fallback/memoized-scan-delegates-to-plain`
  contrast, not produced by the 10-sample group harness — temporarily
  reverted the fallback to the zero-mask behavior and measured a mean paired
  change of +31.789% [CI +27.235%, +36.166%], with 1,023 memo checks per scan
  versus zero post-fix (point estimates 23.545 µs [23.117–23.820] versus
  17.103 µs; their ratio is not the tested quantity). The reverted baseline
  is no longer in the tree, so this cross-run comparison is directional
  evidence for the removed bookkeeping, not a re-derivable or steady-state
  claim.
- **Mask width**: widening the participation mask beyond the fixed 128 rule
  bits was reviewed and declined. The memoization contract keys facts by the
  context-free `(state, offset)` pair, so rule-mask width never enters a memo
  key, a fact comparison, or the amortization argument; plans wider than the
  mask keep correct recognition through the plain delegation above and simply
  do not amortize. The measured residual over plain is the fixed wrapper
  dispatch, not mask handling, so a wider mask would add representation width
  without changing either the residual or the fallback boundary. Revisit only
  if a measured workload just above the current boundary shows
  ordinary-recognition cost materially worse than a memoized path would be,
  and any widened representation must stay measurement-bound rather than
  become a general rule-count ceiling.

Reproduce the post-fix pair:

```sh
cargo bench -p pyglot --bench lex -- contextual/unsupported-mask-fallback
```

### Contextual plan validation (`core/benches/contextual_validation.rs`)

This target pairs the current shared-state contextual validator with the retired
product-BFS validator behind the `contextual-bench-reference` feature. Both sides
build the same `ContextualScannerPlan` through the same recognizer compilation and
context canonicalization and differ only in the validator that proves each context
deterministic, so the comparison is an equal-execution-boundary plan-build A/B. The
feature-gated product reference is benchmark-only; ordinary builds and production
plans use the shared traversal exclusively.

The synthetic fixture gives each of 12 contexts a rule `a{1,48}<suffix>` sharing a
long prefix, so the product traversal re-explores that prefix per logical
state/context pair (876 pairs, 73 reachable DFA states per context) while the
shared traversal visits each physical DFA state once. Validator agreement on the
validation report is pinned by the lib differential
`shared_and_product_validators_match_reports_errors_and_budget_boundaries` and the
`lexical_context_plan` integration suite; the benchmark only measures cost.

In one run (release Criterion, 10 samples, 200 ms warm-up, 1 s measurement; the
timed region includes the shared recognizer compilation on both sides; host
`rustc 1.99.0-nightly (504869653 2026-08-03)`, Linux kernel
`7.2.11-zen1-1-zen`, AMD Ryzen 7 7840HS — the workstream's recorded host and
toolchain):

| Variant | Point estimate | Interval |
| --- | ---: | --- |
| Product-BFS reference plan build | 428.82 µs | [421.65–440.70] |
| Shared-validator plan build | 243.44 µs | [236.70–252.16] |

The shared validator builds the same plan about **1.76× faster** end-to-end on this
fixture. This is a synthetic plan-build comparison, not a general speedup claim and
not a DFA-scanning result; the validator-only ratio is larger because recognizer
compilation is common to both sides and included in each measurement.

Reproduce:

```sh
cargo bench -p pyglot --features contextual-bench-reference --bench contextual_validation
```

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

### Runtime comparisons (`core/benches/approved_parser_paths.rs`)

Compares dense LR(1), direct ELR and generator-independent runtime
execution over shared accepted token streams. Workloads include JSON,
repetition, recursion, nullable productions, reduction chains and large
terminal vocabularies.

Separate routes measure preallocated terminal IDs, name adaptation,
public token sources, raw and validated runtime plans. Construction,
validation and token preparation must be distinguished from steady-state
execution. Compare equivalent lifecycle and token-interface boundaries.

The harness checks acceptance, measures individual Criterion paths and
uses alternating paired batches for controlled comparisons. Operation
counters are separate from unprofiled timing measurements.

Record the source revision, resolved dependencies, toolchain, host and
measurement configuration. Retain raw Criterion output outside version
control.

### Shared executor comparison and per-token identity accounting

`core/benches/runtime_executor_comparison.rs` times three execution routes over one identical input — a 128-token `A*` stream through the same compiled plan — with plan building, artifact encoding, and decode-and-validate timed separately outside the comparison. `warm/shared-runtime-plan` is the production `ParserPlan` facade carrying its `ValidatedPlan` forward (the route `parse` takes today); `warm/decoded-runtime-plan` executes the same decoded `RuntimePlan` directly; `warm/pre-migration-compiled-driver` is the pre-migration optimized core driver, the historical baseline. The three warm routes share the token source shape and the compiled tables, so this is an equivalent-execution-boundary comparison.

#### Runtime executor optimization: measured negative result (2026-12-12)

This record evaluates executor candidate revision `dc602590` against draft source `08fec24d`. The cross-revision `A*` comparison used the same `runtime_executor_comparison` harness source and the same `ParserPlan::parse` boundary: the plan was built before timing, the prebuilt 128-token `A` vector was reset for each parse, and preparation, artifact encoding, and artifact decode/validation were measured separately. The matched production `warm/shared-runtime-plan` row is the relevant revision-to-revision result.

The broader `approved_parser_paths` measurements use accepted, pre-tokenized workloads and the production parser facade over a prepared runtime artifact. Its direct ELR modes call the separate legacy parser loop. They bypass `RuntimeTokenSourceAdapter`, runtime terminal-ID translation, and standalone-runtime error projection (direct errors still pass through the core facade). Thus the first table compares equal inputs and warm plans but **not equivalent execution boundaries**; it is not a stack-representation A/B, and the gap cannot be attributed solely to persistent roots.

Both harnesses used release Criterion builds with `backend-bench-unprofiled` (the feature implies `backend-bench`, while profile-counter updates are compiled out of timed paths), 30 samples, 250 ms warm-up, and approximately 1 s of measurement per case. Criterion adapts the number of parse iterations to the route; counts below are the harness iterations printed by Criterion, not parser steps. Profile diagnostics ran separately. The direct-path logs marked their environment `exploratory-under-load`, so intervals are local measurements, not general performance guarantees. Host: `rustc 1.99.0-nightly (504869653 2026-08-03)`, Linux kernel `7.2.11-zen1-1-zen`, AMD Ryzen 7 7840HS with Radeon 780M Graphics.

Reproduce the three production-facade/direct-engine comparisons from the candidate source tree:

```sh
cargo bench -p pyglot --features backend-bench-unprofiled --bench approved_parser_paths -- json-list-512 --noplot
cargo bench -p pyglot --features backend-bench-unprofiled --bench approved_parser_paths -- right-recursion-128 --noplot
cargo bench -p pyglot --features backend-bench-unprofiled --bench approved_parser_paths -- reduction-chain-8 --noplot
```

For the cross-revision `A*` comparison, the maintained probe in the candidate source tree copies the same harness into a temporary Cargo package and changes only the path dependency root; all build and Criterion output goes under ignored `target/`:

```sh
bash core/benches/runtime_executor_probe.sh "$DRAFT_SOURCE" --save-baseline draft
bash core/benches/runtime_executor_probe.sh "$CANDIDATE_SOURCE" --baseline draft
```

The intervals below are Criterion `[low, point, high]` values. The first table is the candidate's production facade against the direct modes; no cross-route p-values are inferred from these separate estimates.

| Workload | Runtime `ParserPlan::parse` | Direct vector reference | Direct persistent arena | Direct hash-consed IDs |
| --- | ---: | ---: | ---: | ---: |
| JSON list, 512 elements (1,025 tokens) | 1,135.4 µs [1,127.0–1,143.6] | 2,166.8 µs [2,151.5–2,182.4] | 451.63 µs [444.17–458.99] | 593.00 µs [583.76–602.69] |
| Right recursion, depth 128 (128 tokens) | 147.83 µs [146.97–148.85] | 95.793 µs [94.587–96.865] | 51.834 µs [51.183–52.484] | 73.577 µs [72.973–74.331] |
| Reduction chain, 8 links (1 token) | 9.3013 µs [9.2133–9.4170] | 2.5835 µs [2.5538–2.6116] | 2.6099 µs [2.5725–2.6458] | 3.1104 µs [3.0699–3.1623] |

Criterion's adaptive iteration totals (vector/persistent/hash-consed/runtime) were 465/2,325/1,860/930 for JSON-list-512, about 11k/20k/13k/6,975 for right-recursion-128, and 388k/392k/315k/107k for reduction-chain-8. Runtime/direct median ratios for vector, persistent arena, and hash-consed IDs respectively were JSON 0.52×/2.51×/1.91×, right recursion 1.54×/2.85×/2.01×, and reduction chain 3.60×/3.56×/2.99×. The runtime beat only the vector reference on JSON-list-512.

The second table contains every route/phase measured by the same-facade `A*` probe. Ratios use the draft and candidate point estimates; Criterion's paired change test is shown separately. Its `p = 0.00` display is rounded, not a literal zero probability.

| Route / phase | Draft (low–point–high) | Candidate (low–point–high) | Candidate/draft | Criterion change | Iterations (draft/candidate) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Warm production `ParserPlan::parse` | 24.198–24.718–25.318 µs | 58.794–59.376–59.995 µs | 2.40× | +135.04%, p < 0.05 | ~42k/~16k |
| Warm decoded runtime plan | 23.702–24.149–24.730 µs | 59.708–60.267–60.943 µs | 2.50× | +147.02%, p < 0.05 | ~40k/~15k |
| Direct reference vector | 16.085–16.283–16.488 µs | 16.764–17.144–17.550 µs | 1.05× | +6.46%, p < 0.05 | ~62k/~57k |
| Direct persistent arena | 17.275–17.852–18.417 µs | 17.116–17.418–17.772 µs | 0.98× | −1.59%, p = 0.20 (not significant) | ~60k/~57k |
| Direct hash-consed IDs | 28.923–29.364–29.723 µs | 29.153–29.562–30.034 µs | 1.01× | +2.84%, p < 0.05 | ~35k/~33k |
| Parser-plan preparation | 16.263–16.447–16.664 µs | 19.218–19.518–19.849 µs | 1.19× | +18.91%, p < 0.05 | ~57k/~49k |
| Artifact encoding | 696.30–704.68–714.75 ns | 756.33–782.88–810.23 ns | 1.11× | +10.94%, p < 0.05 | ~1.4M/~1.3M |
| Artifact load/decode/validation | 1.3706–1.3886–1.4047 µs | 1.5175–1.5350–1.5528 µs | 1.11× | +10.87%, p < 0.05 | ~725k/~659k |

**Verdict: no performance claim survives.** The candidate's production facade measured 2.40× slower than draft on the matched `A*` case and slower than every optimized direct mode on all three broader workloads. This establishes a negative result for these measured paths, not a general slowdown factor. `perf` and `cargo-flamegraph` were unavailable; the measurements do not identify the root DAG, closure cache, adapter, or any other component as the bottleneck.

The separate JSON-list runtime profile recorded 1,540 steps/closure activations, 1,531 closure-cache hits and 9 misses, 1,539 candidate rho-ID copies, zero full-rho clones, 1,540 stack roots created with zero reuse, 1,535 reclaimed, and a peak of 1,027 live roots. It also recorded 515 guard retentions, 513 releases, zero copied stack frames/bytes, and zero per-parse nonterminal-map builds. These counts establish which mechanisms ran; they are not timing attribution.

Several candidate mechanisms remain independently useful correctness or contract evidence, but not a speed result: prepared indexes are plan-bound and nonserialized; positive-length closure memoization is bounded and has an exact fallback plus differential tests; persistent roots compare exact configuration identity for cycle detection and expose explicit ownership/copy counters. A copy-out CI smoke generated a real artifact, copied only the consumer and `pyglot-runtime` (that revision's separate runtime package; the runtime has since been consolidated into the `pyglot` package as `pyglot::recognizer`, deployed through `default-features = false`), checked the dependency tree, passed five consumer tests, and accepted calculator value 20. That smoke was part of the measured slower candidate and is not integrated in the current draft; it tests the artifact-consumer boundary, not parse throughput.

On the candidate revision, `cargo test --workspace` and `cargo test --workspace --features pyglot/legacy-elr1-reference` each passed 493 tests with 2 ignored; runtime default passed 59 unit plus 3 integration tests, and `backend-bench` passed 60 unit plus 5 integration tests. These checks support the candidate's correctness properties but do not offset the measured regression. Treat the runtime-versus-direct rows as confounded, theoretical benefits as unmeasured, and root-DAG attribution as unresolved.

#### Snapshot-representation candidate (evaluated, deferred)

A further snapshot-representation change was deferred. The measured matched
direct-engine comparison does not establish a performance bottleneck
attributable to snapshot representation; the bundled candidate regressed the
production facade. Preserve exact configuration equality and require
equivalent-boundary measurements before changing the current guard.

The only equivalent-boundary stack-representation measurement is the direct
snapshot-mode A/B recorded above: persistent arena 0.98× and hash-consed IDs
1.01× against the vector reference, so optimized snapshot representations are
neutral-to-slower on the recorded workloads and do not establish a performance
win that would justify added snapshot complexity. The facade regression is
confounded by the adapter, terminal-ID translation, error projection and the
whole mechanism bundle, and is not attributable to snapshot representation. A
root/stack snapshot change is not a production default without sampling
attribution and parser-level cycle-path evidence (neither exists). Revisit only
if an equivalent-boundary measurement identifies snapshot storage, copying or
accumulation as a bottleneck on a workload that stresses deep non-consuming
growth. The experiment's code was retired at the current revision: the
snapshot-mode benchmark targets, the persistent-arena and hash-consed guard
storage representations, and their benchmark-only driver entry points are
removed; the record above stands as the published negative evidence.

### ELR snapshot-mode experiments (retired)

The snapshot-representation A/B (vector against persistent-arena and hash-consed-ID guard storage in the direct ELR driver) is complete and its code is retired: the four `parser_snapshot_*` benchmark targets, the `parse_with_snapshot_root_mode` entry point, the `RuntimeStackSnapshotMode` selection, and the alternate guard representations no longer exist in this source tree, so the reproduction commands that ran them are gone with them. The verdict and the equivalent-boundary numbers (persistent arena 0.98×, hash-consed IDs 1.01× against the vector reference) live in the negative-result record above and remain the canonical owner of that evidence. Re-running `approved_parser_paths` at this revision compares the production facade against the surviving vector-compiled direct engine (row label `direct-compiled-elr`), not the retired persistent-arena leg the historical tables quote.

`backend-bench` enables profiling instrumentation. `backend-bench-unprofiled` implies it but compiles profile updates out of release benchmark runs; unit-test builds intentionally keep instrumentation so profile assertions continue to run. Do not compare profiled and unprofiled rows as if they were paired strategy measurements.

This revision also contains a separate production token-storage change: `TerminalSymbol` now shares its `SimpleSymbol` backing with `Arc` (`core/src/pilot/token.rs`), preserving structural equality while making clones cheaper and construction allocate shared storage. Account for that independent change when comparing results across revisions; do not attribute its allocation/clone tradeoff to snapshot modes.

### Consumability probe batching

`core/benches/probe_batch_measurement.rs` is a one-shot measurement (no Criterion) that times two routes to the same answers over the *same* boundaries, with the same `ValidatedPlan` handle, so grammar build, artifact encoding, decode and structural validation are preparation outside every timed region:

- **single** — `atoms` calls to `probe_consumability`, each replaying `prefix + candidate` from the seed: what a caller does today to enumerate the atoms consumable at a boundary.
- **batch** — one call to `probe_batch_consumability`: the prefix is replayed once, closed into a boundary, and forked per candidate atom.

Reported per group are the deterministic charge counts (one unit per recognition step at the executor loop top, one per closure activation) and wall-time medians of 15 samples per boundary per route, summarised as a min/median/max distribution across the boundaries in the group. The two counts measure different things and only the first is machine-independent: charge units *exclude* the per-atom fork itself (one clone of the boundary's frame stack and digest chain per atom, each frame's candidate vector shared by reference count), which appears in wall time only, while candidate-specific work — the reductions an atom triggers and its shift or shift closure — is charged and paid per atom on both routes. The harness asserts what it measures: batch and single answers must agree atom for atom at every boundary it times, and the reported `charge_saved` must equal `Σ (atoms − 1) × prefix_charged`.

Host: `rustc 1.99.0-nightly (504869653 2026-08-03)`, Linux kernel `7.2.11-zen1-1-zen`, AMD Ryzen 7 7840HS with Radeon 780M Graphics, release (bench-profile) build with `backend-bench`. Corpus: the five generated pilots `core/tests/probe_consumability.rs` pins, every token sequence up to length three, restricted to the 258 failing boundaries that file asserts (the harness refuses to run if it sees a different count), plus two six-token prefixes taken from a longest accepting input of two of the pilots — these grammars accept nothing longer, which is why the long-prefix rows are six tokens.

Ratios below are batch/single on the per-boundary medians. `charge_*` are totals over the group, in charge units.

| Grammar / prefix length | Boundaries | Atoms | Charge single | Charge batch | Charge saved | Single µs (min/med/max) | Batch µs (min/med/max) | Ratio (med) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 (`Start = A B`) / 0 | 8 | 24 | 48 | 32 | 16 | 0.7/0.8/0.8 | 0.7/0.7/0.7 | 0.89 |
| 0 / 1 | 4 | 12 | 48 | 24 | 24 | 1.3/1.3/1.3 | 0.9/0.9/0.9 | 0.68 |
| 0 / 2 | 2 | 6 | 36 | 16 | 20 | 1.7/1.7/1.7 | 1.0/1.1/1.1 | 0.63 |
| 1 (`Item = A` rho split) / 0 | 14 | 56 | 112 | 70 | 42 | 1.6/1.6/1.7 | 1.1/1.1/1.1 | 0.70 |
| 1 / 1 | 21 | 84 | 354 | 165 | 189 | 2.3/2.4/5.3 | 1.3/1.6/3.3 | 0.57 |
| 1 / 2 | 3 | 12 | 96 | 33 | 63 | 3.7/7.5/7.5 | 1.7/1.7/3.4 | 0.45 |
| 2 (`L X (S X)* R`) / 0 | 64 | 320 | 640 | 384 | 256 | 1.3/1.4/1.5 | 1.1/1.2/1.3 | 0.83 |
| 2 / 1 | 16 | 80 | 320 | 128 | 192 | 2.2/2.3/2.4 | 1.3/1.3/1.4 | 0.59 |
| 2 / 2 | 3 | 15 | 90 | 30 | 60 | 3.0/3.0/3.0 | 1.5/1.5/1.6 | 0.51 |
| 2 / 3 | 1 | 5 | 40 | 12 | 28 | 3.8/3.8/3.8 | 1.7/1.7/1.7 | 0.44 |
| 3 (`"[" Item ("," Item)* "]"`) / 0 | 64 | 320 | 640 | 384 | 256 | 1.7/1.8/1.9 | 1.4/1.4/1.5 | 0.81 |
| 3 / 1 | 16 | 80 | 320 | 128 | 192 | 3.7/3.8/3.8 | 1.9/1.9/2.0 | 0.51 |
| 3 / 2 | 3 | 15 | 102 | 42 | 60 | 5.4/5.5/5.6 | 2.8/2.8/2.8 | 0.51 |
| 3 / 3 | 1 | 5 | 50 | 14 | 36 | 8.0/8.0/8.0 | 2.8/2.8/2.8 | 0.35 |
| 4 (`S = A T \| B`) / 0 | 14 | 56 | 112 | 70 | 42 | 1.3/1.3/1.3 | 1.1/1.1/1.2 | 0.88 |
| 4 / 1 | 21 | 84 | 336 | 147 | 189 | 2.2/2.2/2.6 | 1.4/1.4/1.6 | 0.62 |
| 4 / 2 | 3 | 12 | 78 | 33 | 45 | 3.5/3.6/3.6 | 1.9/2.0/2.0 | 0.55 |
| 2 / 6 (`L X S X S X`) | 1 | 5 | 70 | 18 | 52 | 7.4 | 2.6 | 0.36 |
| 3 / 6 (`[ NUMBER , NUMBER , NUMBER`) | 1 | 5 | 94 | 26 | 68 | 13.5 | 4.5 | 0.33 |

**Reading, stated narrowly.** The table is one representative run. Three different ranges are reported here and they must not be read as one: the charge columns are exact and identical across runs; the *per-group median* ratios moved by at most 0.03 across the three recorded runs; and the `ratio (min/max)` columns are *per-boundary* extremes inside a single run, so their spread reflects both boundary-to-boundary variation and sub-microsecond measurement noise (the slowest batch boundary in the recorded runs measured 1.35× the reference, in the grammar-2 empty-prefix group). The two six-token rows are single boundaries, so their median ratio *is* their ratio: 0.29/0.36/0.35 and 0.31/0.33/0.33 across the three runs. The benefit is what the accounting predicts and nothing more: the batch route stops replaying the consumed prefix once per atom, which is `(atoms − 1) × prefix_charged` of the reference's charge units, and pays `atoms` exact stack-and-digest clones instead. So the ratio tracks prefix length and atom count, and the corpus shows exactly that. Median batch/single wall ratios by consumed-prefix length, taking the minimum and maximum across the grammars: 0.70–0.89 at the empty prefix (where the reference's prefix replay is a single seed-closure charge and the saving is minimal), 0.51–0.68 at one token, 0.45–0.63 at two, 0.35–0.44 at three, and 0.33–0.36 at the six-token prefixes.

Three limits follow from the same numbers. The saving is in *control actions*, not in candidate-specific work: the reductions an atom triggers and the shift or shift closure it produces are charged and executed per atom on both routes, so a boundary whose cost is dominated by per-atom reductions will not gain proportionally. The benefit is corpus-shaped: these pilots are small, their vocabularies are three to four atoms, and they accept no input longer than seven tokens, so the long-prefix rows are short by construction; on a boundary whose prefix replay is cheap the fork cost can dominate, and a minority of individual sub-microsecond boundaries measured slower for the batch than for the reference (per-group maximum ratios up to 1.35 at the empty-prefix groups) — those are the noise-dominated cases, and the per-length medians are the rows to read. Finally, the batch route requires a `ValidatedPlan`, so a caller that hands the single probe an unvalidated plan per atom additionally avoids per-atom validation; that saving is real but deliberately *not* in these numbers, because both routes here were given the validated handle.

### Structural capability paths (`structural_paths`, `structural_allocations`)

`structural_paths` is a Criterion timing run over a fixed 512-item JSON-list workload that isolates each lifecycle path separately: parser-plan generation, ordinary recognition, structural plan preparation (schema), role-contract preparation, observed parsing with a discarding observer, tree construction, document construction, query compilation, query execution, and prepared-plan reuse across documents. It shows whether an optional structural capability leaks cost into ordinary recognition; comparisons are only valid within the same grammar, input, and host.

`structural_allocations` is a one-shot requested-allocation diagnostic over the same grammar at 128/512/2048 items. It reports allocation calls/bytes per path, retained live tree storage at 2048 items (node count, per-node bytes, one parent-edge id per non-root node, source bytes, schema kind count) using live `Vec` lengths rather than capacities, and per-document averages when a prepared plan and query are reused. These are not RSS, peak-live-memory, or wall-clock figures.

### Dispatch shape and preparation cost (`dispatch_shape_metrics`, `plan_metrics --prepare-cost`)

Two one-shot instrumentation binaries make the preparation and dispatch work of the production ELR(0)-driver runtime over validated artifacts readable. They measure; they do not re-decide anything. Both include one shared measurement module (`core/tools/measure/support/measure_support.rs`, included by `#[path]`, no new library surface), so a line recorded from either host uses the same definitions:

```sh
# The deployed artifact a consumer loads (the producer writes it; it is a generated output, never tracked)
cargo run -p runtime-artifact-producer --manifest-path examples/runtime-artifact/Cargo.toml -- --artifact target/measurement/calculator.plan
cargo run -p pyglot --example dispatch_shape_metrics -- --label calculator target/measurement/calculator.plan
# The same artifact through the generator-free build: identical shape report, identical allocation counters
cargo run -p pyglot --no-default-features --example dispatch_shape_metrics -- --label calculator target/measurement/calculator.plan
# A stored artifact for the deployed host, from a tracked command (one input per run)
cargo run -p pyglot --example plan_metrics -- --write-artifact target/measurement/chain512.plan --chain 512
cargo run -p pyglot --example dispatch_shape_metrics -- --label chain-512 target/measurement/chain512.plan
# Generator-side preparation phases, the recognition/sidecar byte split, and the dense-shape report
cargo run -p pyglot --example plan_metrics -- --prepare-cost --with-diagnostics --dense-shape \
    --label json core/tests/fixtures/json/json.pyglot \
    --label libtest core/tests/fixtures/libtest/libtest.pyglot \
    --label calculator examples/runtime-artifact/calculator.pyglot --chain 128 --chain 512
```

**What is measured.** (1) *Plan shape*: state, rule, node, edge, terminal, nonterminal, reduction and pilot-transition counts, plus per-state payload totals (candidate entries, lookahead atoms, base nodes, widest state). (2) *Dense-table occupancy*: for each of the two deployed tables, addressable versus occupied cells, empty cells, explicitly counted zero-occupied rows, the widest row, and a per-row histogram; for the action table additionally the shift/reduce/error split. (3) *Deployed section bytes*: the recognition envelope and the diagnostic sidecar. (4) *Preparation work*: allocation calls and requested bytes per phase — the deterministic primary readings — plus process high-water memory and wall-clock, which are printed as secondary readings and recorded below only against the command form that produced them.

**Definitions the numbers depend on.** A cell is *occupied* when it carries an action or a target instead of an empty slot: an action code that is neither `0` (empty) nor `u32::MAX` (conflict/error sentinel), or a goto entry whose stored `state id + 1` is non-zero. Occupancy means something different per table, and the tools print that distinction as part of their reading key: the **action** table is read for every decision and **nonterminal_goto** is indexed after a reduction (`state × nonterminals + lhs_column`), so for both an occupied cell is a cell recognition can act on. There is no third table. A deployed payload used to carry a terminal goto column that the driver never read — a shift's destination is the action code itself (`code − 1`, `core/src/recognizer/driver.rs`) — and that column was dropped with the format-version bump, so the `states × T` of carried-but-unread density these figures used to report is no longer part of the artifact at all; the removal and its measured byte delta are recorded in the change that made it. The sentinel column is therefore counted separately and never as occupied, because a compact layout still could not drop the column it occupies. Histogram bucket `i` covers rows whose occupied count lies in `[i·w, (i+1)·w)` with `w = 4` by default (`--bucket-width` on the deployed host); past 16 printed buckets the tail is aggregated into one labelled bucket. Two cell framings are reported side by side: `deployed_addressable_cells = states·(T+1) + states·N` is what the two separate dense arrays the artifact actually carries address, while `merged_dense_reference_cells = states·(T+1+N)` is what one merged dense table over the same column domains would address. With the terminal goto column gone the two framings are equal by construction; the second is kept as the executable check that they stay equal, asserted in `core/tests/dispatch_shape_measurement.rs`.

**What is not measured, and not claimed.** No byte size of an individual field group inside the PLAN payload: the payload is one untagged field sequence, so a per-group byte figure outside the codec would duplicate private wire layout and drift silently — groups are reported as item counts, and the only derived byte figure is the dense `u32` payload (`4 bytes × entries` across the two arrays, count prefixes excluded), labelled as derived. Byte numbers carry their exactness class: the recognition section is codec-exact (the codec's canonical re-encode of the decoded plan), the sidecar section is the derived remainder, valid only when the printed canonical-prefix check holds. These numbers are groundwork for a later dispatch-layout decision; they are not a compact-dispatch proposal, do not show that any alternative representation would be faster or smaller, and do not measure recognition throughput at all (recognition is unchanged and unpinned by these numbers).

**Mechanism, and why not `/usr/bin/time`.** Memory is counted in-process: each host installs a pass-through counting `GlobalAlloc` wrapper (measurement instrumentation, never in the library) that records allocation calls, requested bytes and the live-bytes high-water, and reads `VmHWM`/`VmRSS` from `/proc/self/status` — no libc dependency, no new dependency at all. `/usr/bin/time -v` does not exist on the recording host, and a subprocess wrapper would report one number for the whole process anyway; the same scoping is obtained directly by running one preparation phase per process, which the deployed host does (read, decode, validate, classify — one phase). Allocation calls and requested bytes are exact per phase; `peak_live_bytes` and `VmHWM` are process high-water marks, so they belong to a phase only in a one-phase process and they depend on the whole command line rather than on the phase — recorded below as secondary figures with the command form that produced them.

**Provenance (recorded run).** `rustc 1.99.0-nightly (504869653 2026-08-03)` `x86_64-unknown-linux-gnu`, commit-hash `504869653f510b279c542e65ccd1ea9710c119ba`, commit-date 2026-08-03, LLVM 22.1.8; `model name : AMD Ryzen 7 7840HS w/ Radeon 780M Graphics`; Linux kernel `7.2.11-zen1-1-zen`; debug-profile `cargo run` (an allocation-counting binary, not a release build); pinned toolchain channel `nightly-2026-08-04`. The shape counts, occupancy histograms, cell and byte totals, and the allocation calls and requested bytes of each phase are deterministic for that build and these inputs. The live-bytes peak, the resident-set numbers and every wall-clock figure are secondary: they depend on the process as a whole and on the machine, and they are reported below only together with the command form that produced them. The definitions these tables rest on — occupied versus empty versus error cells, the bucket boundaries, both cell framings, and the recognition/sidecar byte split including the fact that the strict recognition-only decode refuses a two-section envelope — are pinned executably on a hand-authored three-state plan by `core/tests/dispatch_shape_measurement.rs`, which runs in the generator-free build too.

Dense-table occupancy (`--dense-shape`, identical to the deployed host's report — verified byte-identical for `chain-512` across both hosts). `empty rows` are rows with zero occupied cells; `T`/`N` are dispatch terminals and nonterminals, the action table has `T+1` columns because end-of-input is a column of its own. There is no terminal-goto column in this table or in the payload: the artifact's third dense array (addressable cells `states × T`) was removed with the format-version bump, because a shift's destination is its action code and nothing read that table (see the definitions above). Its former figures are recorded in the change that removed it, not here.

| Grammar | states | T | N | action cells | action occupied | shift / reduce cells | nonterm-goto cells / occupied (empty rows) | widest action row |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| calculator | 23 | 7 | 2 | 184 | 49 (26.6304%) | 29 / 20 | 46 / 9 (14) | 4 |
| json | 49 | 11 | 6 | 588 | 114 (19.3878%) | 63 / 51 | 294 / 27 (39) | 8 |
| libtest | 24 | 9 | 7 | 240 | 82 (34.1667%) | 30 / 52 | 168 / 21 (11) | 6 |
| chain-128 | 129 | 1 | 127 | 258 | 129 (50.0000%) | 1 / 128 | 16383 / 127 (128) | 1 |
| chain-512 | 513 | 1 | 511 | 1026 | 513 (50.0000%) | 1 / 512 | 262143 / 511 (512) | 1 |

Cell totals and byte mass. `dense share` is the derived dense `u32` payload bytes over the artifact bytes; `error cells` were `0` in every recorded row (no conflicts in these grammars) and are omitted as a column for that reason only.

| Grammar | deployed cells | occupied (share) | empty cells | merged dense reference cells | dense payload bytes | artifact bytes | dense share |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| calculator | 230 | 58 (25.2174%) | 172 | 230 | 920 | 4173 | 22.05% |
| json | 882 | 141 (15.9864%) | 741 | 882 | 3528 | 10922 | 32.30% |
| libtest | 408 | 103 (25.2451%) | 305 | 408 | 1632 | 8437 | 19.34% |
| chain-128 | 16641 | 256 (1.5384%) | 16385 | 16641 | 66564 | 87768 | 75.84% |
| chain-512 | 263169 | 1024 (0.3891%) | 262145 | 263169 | 1052676 | 1137624 | 92.53% |

Recognition versus diagnostic sidecar (`--with-diagnostics`: one plan, encoded twice through the codec, so the difference is exactly the appended section).

| Grammar | recognition bytes | two-section bytes | sidecar bytes | appended prefix |
| --- | ---: | ---: | ---: | :--- |
| calculator | 4173 | 4405 | 232 | true |
| json | 10922 | 11280 | 358 | true |
| libtest | 8437 | 8739 | 302 | true |
| chain-128 | 87768 | 87832 | 64 | true |
| chain-512 | 1137624 | 1137688 | 64 | true |

Preparation work: the deterministic half. `calls` and `requested bytes` are the counting allocator's per-phase deltas, and repeated runs of one command line reproduce them exactly. The memory and time figures of the same rows are secondary and are kept out of this table, in the paragraph below.

| Phase (host) | input | allocation calls | requested bytes |
| --- | --- | ---: | ---: |
| plan_build (generator) | json | 5483 | 777760 |
| plan_build (generator) | libtest | 4742 | 690104 |
| plan_build (generator) | calculator | 2337 | 331183 |
| plan_build (generator) | chain-128 | 34825 | 5523061 |
| plan_build (generator) | chain-512 | 335032 | 51361749 |
| artifact_encode (generator) | json | 28 | 49174 |
| artifact_encode (generator) | libtest | 28 | 47233 |
| artifact_encode (generator) | calculator | 26 | 25345 |
| artifact_encode (generator) | chain-128 | 29 | 358560 |
| artifact_encode (generator) | chain-512 | 33 | 5353632 |
| artifact_decode (generator host, in-process) | json | 583 | 30492 |
| artifact_decode (generator host, in-process) | libtest | 451 | 25439 |
| artifact_decode (generator host, in-process) | calculator | 294 | 15343 |
| artifact_decode (generator host, in-process) | chain-128 | 1051 | 140734 |
| artifact_decode (generator host, in-process) | chain-512 | 4123 | 1336894 |
| artifact_load (deployed host) | calculator.plan | 306 | 35892 |
| artifact_load (deployed host) | chain-512.plan | 4143 | 6668814 |

Secondary memory and time, each group keyed to the command form that produced it. A live-bytes peak is the *process* high-water, so it is a property of a whole command line rather than of the phase: three repeats of one command line reproduced every peak below exactly, while a different command line for the same phase moved it between 2 bytes and just over a kilobyte (1048 bytes) and left the allocation calls and requested bytes byte-identical. The three measured pairs are given after the groups, each keyed to the two command forms compared. (a) The block's last command exactly as written, all five inputs in one process: live-bytes high-water 178379 after `json`, 309506 after `libtest`, 946042 after `chain-128`, 6921600 after `chain-512`; `VmHWM` 6520–6884 KiB across the first three inputs and 11644–13156 KiB around `chain-512`; `plan_build` wall 2.062–7.120 ms (three authored grammars), 90.532–98.464 ms, 1676.358–1741.819 ms. (b) The same command with **one input per process** (same flags, one `--label NAME <file>` or one `--chain N`), where `plan_build` is the first phase and its peak is genuinely that phase's: 178003 (`json`), 153684 (`libtest`), 80044 (`calculator`), 945768 (`chain-128`), 6921336 (`chain-512`) live bytes; `VmHWM` 6364–11840 KiB; `plan_build` wall 2.499–6.509 ms, 88.023–89.439 ms, 1713.581–1728.334 ms. (c) The block's second and fourth `dispatch_shape_metrics` commands, one artifact per process — the only host whose preparation phase is single-phase by construction: `calculator.plan` 24905 live bytes, `VmHWM` 3096–3156 KiB, 0.400–0.407 ms, and the generator-free build of the same host reproduces 306 calls and 35892 bytes at 2952–3136 KiB / 0.389–0.404 ms; `chain-512.plan` 4551948 live bytes, `VmHWM` 6460–6572 KiB, 43.253–43.960 ms. `VmHWM` is KiB resident from `/proc/self/status`. Measured command-line sensitivity, each pair keyed to the command forms compared: the block's last command reaches 178379 as written and 177331 with `--dense-shape` dropped (+1048 for that one flag, at the `json` build); the same flags with one input per process reach 178003 for that same `json` build against 178379 for it inside the five-input run (+376 for the four other inputs sharing the process); and the deployed host on one file under three spellings of the same path — plain, with a `.` component, with a `..` component (`cargo run` executes the child at the package root, so the recorded relative spellings are re-run as their absolute equivalents) — peaks at 24905, 24907 and 24918 (+2 and +13 for the spelling alone). Every one of those runs still reported 5483 calls and 777760 requested bytes, or 306 and 35892 for the deployed host.

Both `artifact_load` rows read a stored file, and both files now come from tracked commands: `calculator.plan` from the producer command above, and `chain-512.plan` from `cargo run -p pyglot --example plan_metrics -- --write-artifact chain512.plan --chain 512`, whose bytes are those of the current wire format (1137624 bytes, sha256 `ccfb4243ba75c30c678aa65c702e7040c87a531b6d2290ba152fcc6a26f716d8`).

**Reading, stated narrowly.** Three things follow from these counts without any interpretation beyond the definitions above. First, on the three authored grammars the deployed tables address four to six times as many cells as they hold actions in (25.22%, 15.99% and 25.25% occupied), and the merged dense reference framing addresses *exactly* the cells the deployed two arrays do — 230, 882 and 408 in both framings — because the single goto table a payload carries re-addresses rows the action table already addresses; a merged table is now a framing change with no addressable-cell difference to endorse either way. Second, the mass is not uniform across shapes: on the right-chain family the nonterminal goto table dominates, so at `chain-512` 0.3891% of the addressed cells are occupied and the dense payload is 92.53% of the artifact's bytes, against 22.05% of a 4173-byte `calculator` envelope; the same row shows one state with 511 goto targets and every other state with one, which is exactly the shape a histogram — not an average — is needed to see. Third, the diagnostic sidecar is a small fraction of a deployed artifact on these grammars (232 of 4173 bytes for calculator, 358 of 10922 for json), it is appended without disturbing the recognition bytes (`appended_prefix=true` in every row), and it shrinks to 64 bytes when the build recorded no diagnostic entries — so recognition-only deployment is what the byte numbers describe.

The preparation rows separate two costs that are easy to conflate. Generator-side `plan_build` is where the work is (5.5 MB of requested allocations at `chain-128`, 51 MB at `chain-512`); encoding and the deployed route are one to three orders of magnitude smaller in requests, and the deployed host's own load of a stored `chain-512` artifact holds a 4.55 MB live-bytes high-water for a 1.14 MB file, which is the decoded plan's own dense arrays plus the grammar payload. None of this is a claim about parse speed: nothing in this section measures recognition, and the earlier parser-execution benchmarks above use different instrumentation and different inputs. A future dispatch-layout decision needs its own measurement against these as a baseline; nothing here pre-decides it.

## Interpretation

These benchmarks isolate specific lifecycle phases and token shapes. Parser execution timings use a prebuilt plan and token source, not source-to-AST end-to-end throughput. Scanner timings include the scanning loop but exclude allocation of the source text and construction of its plan. Artifact timings use byte buffers rather than files or inter-process transport.

Criterion output depends on host load, CPU scaling, compiler, and configuration. Publish any measured result together with the workload name, repository revision, toolchain, host CPU/OS, and the full command. Do not treat an earlier run or a benchmark result from a cited paper as evidence for current Pyglot performance.
