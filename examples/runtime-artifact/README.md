# Runtime artifact producer and deployment evidence

This standalone binary uses the same fully-parenthesized calculator grammar as
`core/src/grammar_source/tests/elr0_calculator.rs`. It builds a real
`pyglot::parser::ParserPlan`, emits `runtime_artifact_bytes`, decodes those bytes
through `pyglot-runtime`, and executes a pretokenized sample through the decoded
plan. It writes the external artifact and emits a JSON report containing artifact
bytes, prepare/encode/decode/execute timings, and the runtime plan's retained-byte
estimate. The consumer process is a separate package under
`examples/runtime-artifact-consumer` and does not link the generator.

## Development demo (debug profile)

`generated.plan` is this producer's output, not a checked-in fixture: generated
outputs never belong in Git. The path is ignored, so every flow below
regenerates it at run time before anything reads it. The consumer package's
test module embeds the artifact at compile time, so the producer run is ordered
before the consumer test in this sequence. From the repository root, test both
standalone packages and run the debug-profile demo. The producer's plain
`cargo run` invocation uses Cargo's default debug profile; its report is for a
functional smoke test, not the measurements below.

```sh
cargo test --locked --manifest-path examples/runtime-artifact/Cargo.toml
cargo run --locked --manifest-path examples/runtime-artifact/Cargo.toml -- \
  --artifact examples/runtime-artifact/generated.plan \
  --report /tmp/calculator-runtime-report-debug.json
cargo test --manifest-path examples/runtime-artifact-consumer/Cargo.toml
cargo run --manifest-path examples/runtime-artifact-consumer/Cargo.toml -- \
  --artifact examples/runtime-artifact/generated.plan \
  --tokens '(,(,NUMBER:2,+,NUMBER:3,),*,NUMBER:4,)'
```

The consumer should print `accepted calculator value: 20`. The producer's
`execute_ns` is the total for 1,000 parses over a fixed nine-token input;
`execute_ns_per_parse` is the integer average. Prepare, encode, and decode are
single wall-clock samples, not a statistically controlled benchmark. The retained
estimate comes from `RuntimePlan::estimated_retained_bytes`; it excludes allocator
metadata, alignment padding, and per-parse allocations.

The token sequence is deliberately pretokenized: scanner generation and source
lexing are not part of this measurement. The runtime artifact is loaded and
validated by the consumer; no generator is invoked at consumer startup. The
artifact format is versioned and backend-specific. This example makes no claim of
cross-version or cross-backend portability.

## Standalone package boundaries

This directory is an independent Cargo workspace with a tracked `Cargo.lock`:
its generator dependency graph pins registry crates (`regex-automata`,
`regex-syntax`, `thiserror`, and their transitive dependencies) that affect
reproducibility. The consumer is a separate standalone workspace and depends only
on `pyglot-runtime`; its generated lock contains only the two local path packages,
so it remains untracked under the repository-wide `Cargo.lock` ignore rule. Neither
package is a member of the root workspace, so root-level `cargo test --workspace`
does not include them; run the explicit test commands above. The consumer README
records the dependency-tree and copied-out standalone execution evidence.

## Scanner representation: stage-two investigation

Parser and scanner artifacts remain independent. `GlobalScannerPlan` currently
owns a compiled `RecognizerPlan`, the authored `LexicalSpec`, static validation
evidence, and a precomputed arbitration table. The recognizer holds one combined,
anchored dense DFA, its start state, and the backend-pattern-to-authored-rule
mapping. Scanner policy separately determines emitted terminal names versus
skipped rules, and the arbitration table resolves maximal-match accepting states.
`LexicalSpec` also retains authored patterns, dispositions, dominance, and source
provenance. DFA states, pattern IDs, lexical-rule IDs, and parser terminals are
different identity domains.

There is no public generator-free `GlobalScannerPlan` codec today. The locked
`regex-automata` 0.4.19 dense-DFA API does provide checked byte deserialization and
little-endian serialization, which is a possible substrate—not a Pyglot scanner
format or a cross-version promise. A Pyglot envelope would still need to bind the
DFA bytes to the start/match semantics, pattern-to-rule mapping, resolved
arbitration, and runtime-required rule-to-terminal/skip table, with explicit
limits and validation. It should serialize the resolved machine rather than regex
source that the consumer must recompile. It must preserve combined all-match
endpoint semantics and exact byte-class/UTF-8 behavior. It should not bundle
parser state: scanner output is still a terminal-name stream that can be composed
with any compatible parser at the application boundary.

| Distribution choice | Benefit | Cost / constraint |
| --- | --- | --- |
| External scanner file (preferred first implementation) | Scanner can be produced and replaced independently of the parser; the runtime-only process can validate a bounded artifact at startup. | Requires file deployment, loader/version checks, and explicit handling of mismatched emitted terminals. |
| Build-time embedding (`include_bytes!`) | No runtime file lookup; one self-contained executable. | Artifact bytes increase executable size, changing scanner policy requires rebuilding the consumer, and a generator-invoking build script would contaminate build dependencies. Embedding a separately produced file avoids that dependency but still couples deployment to a rebuild. |
| Runtime replacement | Can update scanner policy without rebuilding or restarting the application. | Requires an explicit validated-plan ownership/swap API, atomic update policy, and a rule for in-flight scanners; parser/scanner compatibility must remain a checked application concern. No hot-replacement service exists in this example. |

Stage one chooses external parser artifact files and pretokenized input. The
consumer does not yet include a scanner. No scanner artifact, capability profile,
or cross-version compatibility promise is introduced without a serialized
representation and measured deployment costs.

## Measurements

Observed in this workspace on x86-64 Linux. This release report was generated by
the exact command below, run from the repository root; it is separate from the
debug-profile demo above:

```sh
cargo run --release --locked --manifest-path examples/runtime-artifact/Cargo.toml -- \
  --artifact examples/runtime-artifact/generated.plan \
  --report /tmp/runtime-artifact-report-release.json
```

That invocation writes the artifact and report, and prints the same JSON. The
artifact path is the ignored generated-output location; it is recreated by this
command and is never tracked:

```json
{
  "workload": "fully-parenthesized calculator",
  "source_grammar_bytes": 83,
  "sample_token_count": 9,
  "artifact_bytes": 4821,
  "prepare_ns": 391063,
  "encode_ns": 15308,
  "decode_ns": 15570,
  "execute_iterations": 1000,
  "execute_ns": 6940769,
  "execute_ns_per_parse": 6940,
  "estimated_retained_bytes": 11599,
  "execution": "accepted"
}
```

Unstripped ELF64 PIE file sizes under each standalone package's `target/release`:

| File | Bytes |
| --- | ---: |
| `runtime-artifact-producer` | 2,027,848 |
| `runtime-artifact-consumer` | 674,336 |
| `generated.plan` | 4,821 |

The `generated.plan` row is the artifact file the measurement command writes at
its `--artifact` path (shown here at the example-directory location); it is
generated output, not a package binary.

Both executables used Cargo's default release profile with no LTO or strip override;
they are not a like-for-like size comparison because the producer intentionally
links the grammar frontend while the consumer links only the runtime. The first
package-local release builds took 11.76 s for the producer and 0.99 s for the
consumer. After a small final producer CLI/output-order refinement, its incremental
rebuild took 0.34 s; subsequent no-change incremental rebuilds took 0.05 s
for the producer and 0.03 s for the consumer.
These are workspace-local timings, not portable build-time guarantees.
Prepare/encode/decode are one timed sample; execute is a 1,000-parse loop with a
pretokenized source and no observer. The reported retained-byte estimate excludes
allocator metadata, alignment padding, and per-parse allocations; neither the
sizes nor timings establish cross-platform or cross-version behavior.
