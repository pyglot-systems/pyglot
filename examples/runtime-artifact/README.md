# Runtime artifact producer and deployment evidence

This standalone binary uses the same fully-parenthesized calculator grammar as
`core/src/syntax/grammar/tests/elr0_calculator.rs`. It builds a real
`pyglot::parser::ParserPlan`, emits `runtime_artifact_bytes`, decodes those bytes
through `pyglot::recognizer`, and executes a pretokenized sample through the decoded
plan. It writes the external artifact and emits a JSON report containing artifact
bytes, prepare/encode/decode/execute timings, and the runtime plan's retained-byte
estimate. With `--scanner-artifact <path>` it also authors this workload's lexical
specification, encodes the validated scanner tables into a second, independent
document (`PYGSAN`) and verifies that document before writing it: the decoded table
must cover the parser artifact's terminal vocabulary and must tokenize the sample
expression identically. The consumer process is a separate package under
`examples/runtime-artifact-consumer` that depends on this same `pyglot` package with
`default-features = false`, so it compiles the `recognizer` module only and cannot link the
generator even by accident.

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
  --scanner-artifact examples/runtime-artifact/generated.scan \
  --report /tmp/calculator-runtime-report-debug.json
cargo test --manifest-path examples/runtime-artifact-consumer/Cargo.toml
cargo run --manifest-path examples/runtime-artifact-consumer/Cargo.toml -- \
  --artifact examples/runtime-artifact/generated.plan \
  --tokens '(,(,NUMBER:2,+,NUMBER:3,),*,NUMBER:4,)'
cargo run --manifest-path examples/runtime-artifact-consumer/Cargo.toml -- \
  --artifact examples/runtime-artifact/generated.plan \
  --scanner-artifact examples/runtime-artifact/generated.scan \
  --source ' (12 + (3 * 4)) '
cargo run --manifest-path examples/runtime-artifact-build/Cargo.toml
```

The consumer should print `accepted calculator value: 20` for the pretokenized input
and `accepted calculator value: 24` for the source input, which it tokenizes itself
with the deployed scanner tables; the build-script witness should print
`executed 4173 artifact bytes built by this package's build script: accepted`, its
artifact having been authored during the build instead of shipped as a file. The
second artifact is optional: `generated.plan` alone keeps every command above the
parser-only deployment it always was.

The producer's `execute_ns` is the total for 1,000 parses over a fixed nine-token input;
`execute_ns_per_parse` is the integer average. Prepare, encode, and decode are
single wall-clock samples, not a statistically controlled benchmark. The retained
estimate comes from `RuntimePlan::estimated_retained_bytes`; it excludes allocator
metadata, alignment padding, and per-parse allocations.

The pretokenized route is deliberate and stays the measured one: `execute_ns` covers
the decoded plan's recognition work, and mixing tokenization into it would make the
number answer a different question. The `--source` route is the separate claim — a
generator-free process tokenizing a document from a second artifact — and the scanner
artifact's own size and shape are reported as their own fields instead. The runtime
artifact is loaded and validated by the consumer; no generator is invoked at consumer
startup. Both artifact formats are versioned and backend-specific. This example makes
no claim of cross-version or cross-backend portability.

## Feature modes and package boundaries

There is one `pyglot` package. The generator is the additive `generator` feature
(enabled by `default`), so the two deployment forms differ by which feature set the
dependency edge selects, not by which crate is on the path:

| Package | Edge on `pyglot` | What it selects |
| --- | --- | --- |
| this producer | default features | authoring frontends, ELR(1) construction, artifact encoding, runtime |
| `runtime-artifact-consumer` | `default-features = false` | the `recognizer` module only |
| `runtime-artifact-build` | `[build-dependencies]` with `features = ["generator"]`, `[dependencies]` with `default-features = false` | generator on the host, runtime-only on the target |

This directory is an independent Cargo workspace with a tracked `Cargo.lock`: its
generator dependency graph pins registry crates (`regex-automata`, `regex-syntax`,
`thiserror`, and their transitive dependencies) that affect reproducibility. The
consumer is a separate standalone workspace whose lock resolves to two local path
packages and no registry crate — the generator-only dependencies are optional and
stay unselected — so it remains untracked under the repository-wide `Cargo.lock`
ignore rule. The build witness carries both edges at once; the v2 feature resolver is
what keeps them apart, and `cargo tree -e build` versus `cargo tree -e normal` shows
the split. None of the three is a member of the root workspace, so root-level
`cargo test --workspace` does not include them; run the explicit commands above. The
consumer README records the dependency-tree and copied-out execution evidence.

### Limitation: feature unification is per dependency edge, not per package

`default-features = false` excludes the generator along *that* edge. If another crate
in the same graph is an ordinary dependency that enables `generator` — a shared helper
that both generates and executes — the feature unifies into the target graph and the
generator is compiled into the executable again. Host-side generation therefore belongs
on a build-dependency edge (`examples/runtime-artifact-build`), which the v2 resolver
evaluates separately from the target's features, and not in a helper reached through an
ordinary dependency.

## Negative control: the generator is really gone

The claim "the consumer cannot reach the generator" is a compile-fail property, so it is
checked by compiling it. With `default-features = false` the authoring API is absent, not
merely discouraged:

```sh
mkdir -p /tmp/nc/src && cd /tmp/nc
printf '[package]\nname = "negative-control"\nversion = "0.1.0"\nedition = "2021"\n\n[workspace]\n\n[dependencies]\npyglot = { path = "<repo>/core", default-features = false }\n' > Cargo.toml
printf 'fn main() {\n    let _ = pyglot::parser::ParserPlan::build("(+ * NUMBER)");\n}\n' > src/main.rs
cargo check
```

Recorded diagnostic (the failure must name the gate, not be an unrelated error):

```text
error[E0433]: cannot find `parser` in `pyglot`
 --> src/main.rs:3:18
  |
3 |     let _ = pyglot::parser::ParserPlan::build("(+ * NUMBER)");
  |                     ^^^^^^ could not find `parser` in `pyglot`
  |
  = note: found an item that was configured out
 --> <repo>/core/src/lib.rs:65:9
   |
64 | #[cfg(feature = "generator")]
   |       --------------------- the item is gated behind the `generator` feature
65 | pub mod parser;
   |         ^^^^^^
```

## Scanner artifact deployment

`--scanner-artifact <path>` writes the second document. The producer authors the
calculator's lexical specification with `LexicalSpecBuilder` — `[0-9]+` emitting
`NUMBER`, one literal rule per calculator symbol, and a whitespace skip rule — builds
it through the single validation point `GlobalScannerPlan::build_default`, and encodes
the result with `runtime_artifact_bytes`. The lexer source language cannot express this
workload: a `-> TERMINAL` disposition takes an identifier, while the grammar's literal
alternatives contribute terminals spelled `(`, `+`, `/`. The builder lowers into the
same `LexicalSpec` model as the authored frontend, and the producer does not assume the
two documents agree — it decodes the bytes it just wrote, checks
`ScannerArtifact::matches_parser_vocabulary` against the decoded parser plan, and
tokenizes `(2+3)*4` with the *deployed* table before writing anything.

```json
{
  "scanner_artifact_bytes": 1967,
  "scanner_rule_count": 8,
  "scanner_state_count": 20,
  "scanner_byte_class_count": 17,
  "scanner_transition_cells": 360
}
```

Those fields appear only when the flag is given. The document is `PYGSAN`, versioned
independently of `PYGRUN`, and carries the resolved machine: a byte-class partition, a
dense `states × (classes + end-of-input)` transition table, per-state dead/match flags,
the candidate rules of each accepting state, the dominance pairs, the terminal
vocabulary and each rule's disposition. It carries no regex source, no authored
provenance, no diagnostics and no arbitration result — the winner per accepting state
is derived at decode time from the shipped candidates and dominance pairs, and a state
whose candidates do not resolve to exactly one winner makes the whole artifact a typed
decode refusal. That is the deployment boundary: what the walk consults ships, what the
generator reasoned about does not, and a scanner table claiming a policy it cannot
execute — a contextual plan, whose participation set is a per-request argument — is
refused by name. See [`core/src/recognizer/scanner.rs`](../../core/src/recognizer/scanner.rs)
for the format and [`ARCHITECTURE.md`](../../ARCHITECTURE.md#reusable-artifacts) for the
boundary.

| Distribution choice | Benefit | Cost / constraint |
| --- | --- | --- |
| External scanner file (implemented here) | Scanner can be produced and replaced independently of the parser; the runtime-only process can validate a bounded artifact at startup. | Requires file deployment, loader/version checks, and explicit handling of mismatched emitted terminals — which is why the pairing check is a typed refusal (`UnmatchedTerminals`) rather than a warning. |
| Build-time embedding (`include_bytes!`) | No runtime file lookup; one self-contained executable. | Artifact bytes increase executable size, changing scanner policy requires rebuilding the consumer, and a generator-invoking build script would contaminate build dependencies. Embedding a separately produced file avoids that dependency but still couples deployment to a rebuild. |
| Runtime replacement | Can update scanner policy without rebuilding or restarting the application. | Requires an explicit validated-plan ownership/swap API, atomic update policy, and a rule for in-flight scanners; parser/scanner compatibility must remain a checked application concern. No hot-replacement service exists in this example. |

The deployed scanner is measured by the same instrument as the deployed plan:
`cargo run -p pyglot --no-default-features --example dispatch_shape_metrics --
--scanner-artifact <file> <plan-file>` reports its shape, transition-row occupancy and
load-phase allocations in the vocabulary the parser's two dense tables are reported
in, and prints the per-plan pairing verdict. The generator-side counterpart is the
JSON above: the producer records what it shipped rather than a second measurement
framework.

## Measurements

Every figure in this section — the report below, the executable size table and the
build times — is one recording: produced on this host (x86-64 Linux, the nightly
toolchain pinned by `rust-toolchain.toml`) at revision `44fc6ef7` by the exact
command below, run from the repository root, separate from the debug-profile demo
above. It is a record of that run, not an invariant: the `*_ns` fields are single
wall-clock samples that move run to run, and the unstripped executable sizes move by
tens to hundreds of bytes from revision to revision, so a later revision re-records
this section rather than reconciling it. The machine-readable form of the record is
the JSON object the `--report` path writes and stdout echoes; the size table below
has no such counterpart — the measurement tooling writes no size record — so the
table inherits this same revision-and-host qualifier.

```sh
cargo run --release --locked --manifest-path examples/runtime-artifact/Cargo.toml -- \
  --artifact examples/runtime-artifact/generated.plan \
  --scanner-artifact examples/runtime-artifact/generated.scan \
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
  "artifact_bytes": 4173,
  "prepare_ns": 475650,
  "encode_ns": 24255,
  "decode_ns": 37100,
  "execute_iterations": 1000,
  "execute_ns": 7036931,
  "execute_ns_per_parse": 7036,
  "estimated_retained_bytes": 10931,
  "scanner_artifact_bytes": 1967,
  "scanner_rule_count": 8,
  "scanner_state_count": 20,
  "scanner_byte_class_count": 17,
  "scanner_transition_cells": 360,
  "execution": "accepted"
}
```

This report includes the `--scanner-artifact` fields; the parser-only report is the
same object without them, and `generated.plan` is byte-identical either way.

The artifact bytes moved with the wire format, and both figures are recorded here: the
`FORMAT_VERSION` 1 producer encoded this grammar to 4,821 bytes
(`sha256 6288b2ea10f09469888e1606301e41e25f89622b996795a1a9be14ce09cbc300`), the version-2
payload encodes it to 4,173 bytes
(`sha256 669f27f7f8848b7a9e12ecfccfc5ba31df5281b905a6de3059b36b1c4f1d00a8`). The 648-byte
difference is exactly the terminal goto column the payload no longer carries — a 4-byte
count prefix plus 161 `u32` entries — because a shift's destination is its action code and
no reader ever consulted that table. Byte equality at an unchanged version is a regression
check, not a compatibility promise; at a changed version the refusal is immediate and typed
in both directions (`ArtifactError::UnsupportedVersion`), because the version sits at a
fixed header offset and is checked before any payload byte is read.

Unstripped ELF64 PIE file sizes under each standalone package's `target/release`,
from the same revision-`44fc6ef7` recording on this host:

| File | Bytes |
| --- | ---: |
| `runtime-artifact-producer` | 3,995,160 |
| `runtime-artifact-consumer` | 758,872 |
| `runtime-artifact-build-app` | 688,176 |
| `generated.plan` | 4,173 |
| `generated.scan` | 1,967 |

The `generated.plan` and `generated.scan` rows are the artifact files the measurement
command writes at its `--artifact` and `--scanner-artifact` paths (shown here at the
example-directory location); they are generated output, not package binaries. The
producer's size grew by roughly 1.8 MB over the pre-scanner recording because that
package previously never named the lexical module: authoring the calculator's lexer
pulls the recognizer and its automata backend onto the producer's link line, which is
exactly the cost the two-document split keeps off the consumer. The consumer grew by
~32 KB for the decoded scanner codec and walk.

All three executables used Cargo's default release profile with no LTO or strip
override; they are not a like-for-like size comparison, because the producer
intentionally links the grammar frontend while the consumer links only the runtime, and
the build witness additionally embeds the 4,173-byte artifact it authored during its own
build. Clean package-local release builds on this host took 14 s for the producer,
2 s for the consumer and 7 s for the build-script witness, whose extra cost is the
host-side generator edge. These are workspace-local timings on one host and toolchain, not portable build-time
guarantees; the sizes are of unstripped executables and shift with profile, toolchain
and codegen-unit layout, not with the presence of generator code (the consumer binary
exposes no generator symbol, as recorded above).
Prepare/encode/decode are one timed sample; execute is a 1,000-parse loop with a
pretokenized source and no observer. The reported retained-byte estimate excludes
allocator metadata, alignment padding, and per-parse allocations; neither the
sizes nor timings establish cross-platform or cross-version behavior.
