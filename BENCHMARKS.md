# Benchmark measurement guide

The benchmark suite intentionally separates three costs. Results are local
measurements (Criterion output is not a performance guarantee).

## Current coverage

| Question | Existing measurement | What is included | What is not included |
| --- | --- | --- | --- |
| Lexical construction | `lex` `build/*` | Build a `GlobalScannerPlan` from an already-created `LexicalSpec` | Creating/parsing a lexical source file; scanner plan serialization |
| Lexical steady state | `lex` `scan/*` | Repeated scanning with a prebuilt plan and preallocated source text | Plan construction, source allocation, parser execution |
| Backend construction | `parser_backend` `build/*` | Canonical/derived LR and ELR helper plans and compiled artifacts | The public authored-source path (`ParserPlan::build`) |
| Backend artifact lifecycle | `parser_backend` `artifact/*` | In-memory canonical and parser-plan artifact export/import | File-system I/O, process restart, artifact validation as a separately reported phase |
| Backend steady state | `parser_backend` `execute/*` | Repeated tokenized-input execution with prebuilt backend plans | Lexing, token allocation, public `ParserPlan::parse` boundary |

Run the existing measurements with:

```text
cargo bench -p pyglot --bench lex -- --noplot
cargo bench -p pyglot --features backend-bench --bench parser_backend -- --noplot
```

The backend bench's `build+execute/elr-json/first-parse` is deliberately a
combined cold-start scenario. It must not be compared directly with either the
`build/*` or `execute/*` rows when attributing cost.

## Interpretation and gaps

A benchmark run should report the workload and lifecycle phase alongside the
number. In particular, a low `execute/*` result only describes the current
pre-tokenized, prebuilt-plan runtime; it is not end-to-end parse throughput.
Likewise, artifact export/import currently measures byte-buffer operations and
regeneration, not disk or IPC latency.

The public lifecycle is covered by the `parser-backend` benchmark: authored
`ParserPlan::build(include_str!(...))` is constructed outside steady-state
loops, `ParserPlan::artifact_bytes()` and `ParserPlan::from_artifact_bytes`
have separate artifact rows, and reusable-token-source `ParserPlan::parse`
execution has dedicated small/long/nested rows. The parse rows assert that the
checked-in accepted inputs remain accepted, preventing a no-op or accidentally
invalid workload from producing misleading throughput.

A future file-backed variant may add explicit read/write timings, but should
retain the in-memory rows so storage effects are not conflated with parser
work. No alternate parser architecture is implied by this measurement plan.

The benchmark corpus should include at least the checked-in JSON grammar and
three token-stream shapes already used by `parser_backend` (short, long, and
nested). Every steady-state case should assert acceptance (or an explicitly
named failure) so an optimized-away or accidentally invalid workload cannot
produce a misleading throughput number.

## Campaign findings

The compiled ELR path removes static action/flow graph lookup, but candidate
propagation, origin/`rho` handling, closure fixed points, reduction eligibility,
and restoration remain dynamic by design. Existing profiles show these dominate
remaining work; dense candidate-flow indexing is rejected because it is both
slower and substantially larger than packed rows on the JSON workload.

The runtime now also uses compiled closure recipes when creating initial
candidates (not only after shifts/reductions), while retaining the interpreted
path for differential testing. Dispatch symbol IDs use deterministic maps for
artifact identity plus hash-map indexes for hot terminal/goto lookup; validation
cross-checks both representations. Canonical grammar fingerprints sort
adjacency edges consistently with wire serialization, fixing parser-plan
export/import identity failures. These changes preserve the public `ParserPlan`
lifecycle and semantic provenance contracts; run the full workspace tests before
comparing new measurements. On the current capped machine, the packed
candidate-flow lookup fell from roughly 162 ns to 146 ns (about 10%) with the
hash index; retained payload rose because the index is intentionally traded for
runtime lookup cost. The dense alternative remains far larger and slower.
