# Artifact deployment: generate once, execute without the generator

Objective: move a compiled parser across a process (or machine) boundary as
opaque bytes, and execute it in a build that contains no generator code. The
canonical executable evidence is the committed example trio; this tutorial
runs it and reads what each witness proves. Routes A and B move the parser;
Route C adds the second artifact that carries the scanner tables, so a
generator-free build tokenizes a source document as well as parsing it, and Route D
loads the two documents as one deployed language.
Outputs are recorded from this revision.

```text
generator build                     deployment target
ParserPlan::build(calculator.pyglot)
        │ runtime_artifact_bytes()
        ▼
   generated.plan  ──bytes──►  ValidatedPlan::from_bytes
 (versioned PYGRUN envelope)         │ parse_runtime_plan
                                     ▼
                              accepted / typed refusal
```

The worked language is the fully-parenthesized calculator
([`calculator.pyglot`](../../examples/runtime-artifact/calculator.pyglot)):

```text
axiom E;
terminal NUMBER;
E = NUMBER | "(" E Op E ")";
Op = "+" | "-" | "*" | "/";
```

## Route A — independently distributed artifact bytes

**Producer** (default features; full commands and the release-profile
measurements in its
[README](../../examples/runtime-artifact/README.md)):

```sh
cargo run --manifest-path examples/runtime-artifact/Cargo.toml -- \
  --artifact examples/runtime-artifact/generated.plan
```

It emits the artifact and a JSON report — on this run: `artifact_bytes: 4173`,
execution `accepted`, plus prepare/encode/decode/execute timings
(nanoseconds are machine-dependent and vary between runs; the byte identity
below does not). `generated.plan` is generated output and is never tracked;
the producer refuses to write until its own decode-and-execute smoke test has
passed, so a written artifact has already executed once through
`pyglot::recognizer`. The payload is canonical — the same grammar at this
revision re-produces the same bytes:

```sh
sha256sum examples/runtime-artifact/generated.plan
```

```text
669f27f7f8848b7a9e12ecfccfc5ba31df5281b905a6de3059b36b1c4f1d00a8  examples/runtime-artifact/generated.plan
```

One revision note: graph edge order is normalized at the graph owner, so
regenerating a grammar whose edges were added unsorted at this revision yields
different deployed bytes — same content and length, identical recognition, and
previously deployed artifacts still decode and execute unchanged. The
calculator witness bytes above are unaffected by that normalization.

A later revision note narrows the sentence above: the plan format is now at
version 2, bumped when the deployed payload stopped carrying a terminal goto
column the driver never read (a shift's destination is its action code), so an
artifact authored under version 1 is refused at the header as
`ArtifactError::UnsupportedVersion` instead of executing unchanged. The version
check sits at a fixed offset and is evaluated before any payload byte is
interpreted, so the refusal is typed in both directions — a version-2 reader on
version-1 bytes and a version-1 reader on version-2 bytes.

**Consumer** ([`examples/runtime-artifact-consumer`](../../examples/runtime-artifact-consumer/))
depends on the same `pyglot` package with `default-features = false`, receives
the bytes plus the token *names* (Route A keeps scanner policy entirely outside
the picture by supplying a pretokenized stream — Route C deploys it), and folds
the terminal `NUMBER:` values from accepted events:

```sh
cd examples/runtime-artifact-consumer
cargo run -- --artifact ../runtime-artifact/generated.plan \
  --tokens '(,(,NUMBER:6,*,(,NUMBER:7,+,NUMBER:8,),),-,NUMBER:1,)'
```

```text
accepted calculator value: 89
```

A rejected input reports the typed kind and target span, and exits 2:

```sh
cargo run -- --artifact ../runtime-artifact/generated.plan \
  --tokens '(,NUMBER:2,+,+,NUMBER:3,)'
```

```text
parse failed: UnexpectedToken at Some(TargetSpan { start: 13, end: 14 })
```

**The dependency-graph witness** — the compile-time half of the boundary claim:

```sh
cargo tree -e normal
```

```text
runtime-artifact-consumer v0.1.0 (.../examples/runtime-artifact-consumer)
└── pyglot v0.1.0 (.../core)
```

`pyglot` here has *no* child packages: `thiserror` and the `regex` crates
belong to the `generator` capability and are not reachable from the execution
build. `ValidatedPlan::from_bytes` is documented in
[`pyglot::recognizer`](../../core/src/recognizer/mod.rs) and carries a
generator-free doctest (`cargo test -p pyglot --no-default-features --doc`).

## Route B — build-script witness: generate during the build, ship no re-deriver

The same package split inside one crate: a build edge (compiled on the build
host) authors the artifact into `OUT_DIR`; the runtime edge (compiled for the
target) embeds the bytes and contains no way to regenerate them — useful when
the artifact ships in a binary and the host toolchain is gone.

```sh
cargo run --manifest-path examples/runtime-artifact-build/Cargo.toml
```

The build script reports through Cargo's diagnostic channel (the
`cargo:warning` line surfaces during compilation; a forced rebuild shows it —
an up-to-date build replays neither line), and the target binary then executes
the bytes the build host authored, with no generator compiled for the target:

```text
warning: runtime-artifact-build-app@0.1.0: authored 4173 artifact bytes for the target to execute
executed 4173 artifact bytes built by this package's build script: accepted
```

The build script does not exercise refusal paths — byte-shape refusals are
real but live on the consumer side: malformed bytes must come back from
`ValidatedPlan::from_bytes` as a typed error, never as a plan, which the
consumer package pins with the compile-fail control recorded in
[`../runtime-artifact/README.md`](../../examples/runtime-artifact/README.md).

The two dependency edges, from
[`examples/runtime-artifact-build/README.md`](../../examples/runtime-artifact-build/README.md):
`cargo tree -e normal` shows the target reaching only the execution module
(no `thiserror`, no `regex-*`); `cargo tree -e normal,build` adds the build
edge with the generator's crates (`regex-automata`, `regex-syntax`,
`thiserror`) under it. The host side of the split is the *default feature set
named explicitly* (`features = ["generator"]`) plus a comment — the default
makes the package build by itself, and the explicit name records why.

## Route C — a second artifact, so the target tokenizes too

A scanner table is its own document, not a section of a parser artifact: it is
authored by a different operation, versioned independently, and paired with a
plan by nothing but terminal *name*. The producer authors the calculator's
lexical specification programmatically — the lexer-source form cannot spell the
terminals `(`, `+`, `/`, which this grammar's literal alternatives contribute —
validates it through `GlobalScannerPlan::build_default`, and encodes it:

```sh
cargo run --manifest-path examples/runtime-artifact/Cargo.toml -- \
  --artifact examples/runtime-artifact/generated.plan \
  --scanner-artifact examples/runtime-artifact/generated.scan
```

The report gains the scanner's own shape fields (`scanner_artifact_bytes:
1967`, `scanner_rule_count: 8`, `scanner_state_count: 20`,
`scanner_byte_class_count: 17`, `scanner_transition_cells: 360`), and nothing is
written until three checks have passed on the bytes in memory: they decode, their
terminal vocabulary covers the decoded parser plan
(`ScannerArtifact::matches_parser_vocabulary`), and the *deployed* table tokenizes
the sample expression `(2+3)*4` as `( NUMBER + NUMBER ) * NUMBER`. The
parser artifact's bytes are unchanged by the flag — `generated.plan` stays
`sha256 669f27f7…` — because the two documents are genuinely independent.

```sh
cd examples/runtime-artifact-consumer
cargo run -- --artifact ../runtime-artifact/generated.plan \
  --scanner-artifact ../runtime-artifact/generated.scan \
  --source ' (12 + (3 * 4)) '
```

```text
accepted calculator value: 24
```

That run decodes two artifacts, pairs them, tokenizes the text with
`DeployedScanner` and hands the cursor to the same `parse_runtime_plan` the
pretokenized route uses. `DeployedScanner` implements the runtime's own
`RuntimeTokenSource`, so the executor holds no view that distinguishes it; the
leading and trailing spaces are crossed as skipped trivia and committed only with
the token that follows them.

What the second artifact refuses is as informative as what it accepts:

```sh
cargo run -- --artifact ../runtime-artifact/generated.plan \
  --scanner-artifact ../runtime-artifact/generated.scan --source '(2 + ?)'
cargo run -- --artifact ../runtime-artifact/generated.plan \
  --scanner-artifact ../runtime-artifact/generated.scan \
  --source '(99999999999999999999 + 1)'
```

```text
parse failed: LexicalFailure at Some(TargetSpan { start: 5, end: 6 })
calculator fold failed: NUMBER lexeme "99999999999999999999" at byte 1 is not a 64-bit signed integer: number too large to fit in target type
```

Both exit 2. `?` is in no rule, so the deployed cursor reports a lexical failure
at its byte and the parser rejects the input; it does not skip a character to carry
on. The second line is the application's own boundary: the core hands out a terminal
name and a span, and this calculator decides that `NUMBER` means a decimal `i64`, so
an over-wide lexeme is a typed fold error rather than a narrowed integer.

The same measurement vocabulary reaches the scanner table from the generator-free
side, because the codec lives in `recognizer`:

```sh
cargo run -p pyglot --no-default-features --example dispatch_shape_metrics -- \
  --scanner-artifact examples/runtime-artifact/generated.scan \
  examples/runtime-artifact/generated.plan
```

```text
scanner shape name=…generated.scan
  rules=8 skip_rules=1 emitted_rules=7 terminals=7 byte_classes=17 alphabet_width=18 states=20 accepting_states=10 match_states=10 dead_states=1 candidate_cells=10 dominance_pairs=0
  table[scanner_transition] name=…generated.scan rows=20 row_width=18 addressable_cells=360 occupied_cells=190 (52.7778%) empty_cells=170 empty_rows=9 max_row_occupancy=18
  histogram[scanner_transition] … bucket_width=4 rows=20 max_row_occupied=18 : [0,4)=9 [4,8)=0 [8,12)=1 [12,16)=0 [16,20)=10
  bytes: artifact_bytes=1967 estimated_retained_bytes=1904
  pairing scanner=…generated.scan plan=…generated.plan: covered
```

Deploying the scanner adds no dependency to the minimal build, which the
dependency graph states directly:

```sh
cargo tree -p pyglot --no-default-features -e normal
```

```text
pyglot v0.1.0 (…/core)
```

`pyglot` with the generator off has no dependency at all; the same package with
default features lists `regex-automata`, `regex-syntax` and `thiserror` under it.
That is the shape of the claim: a deployed scanner walks a byte table, it never
compiles a pattern.

A transition cell counts as occupied when its target is not a dead state — the
scanner's counterpart of an actionable dispatch cell, since entering a dead state
ends the attempt whatever byte caused it. The pairing line is the only claim the two
documents make about each other; a terminal the plan may ask for and the table
cannot emit is reported per plan and fails the run (`UnmatchedTerminals`, pinned by
`core/tests/scanner_artifact_deployment.rs`).

## Route D — the two documents as one deployed language

A host whose answer to a text document is just acceptance should not have to
remember to hand the two documents to each other. The host writes them as a pair,
and the target loads the pair:

```rust
use pyglot::recognizer::RuntimeLanguage;
use pyglot::syntax::environment::TextLanguage;

let authored = TextLanguage::build(source)?;
let (plan, scanner) = authored.runtime_artifact_pair()?;
let deployed = RuntimeLanguage::load(&plan, &scanner)?;
deployed.recognize(" (12 + (3 * 4)) ")?;
```

This is a composition of the two documents above, not a third format: they stay
two files with independent versions and independent replacement lifetimes, and
diagnostic evidence still travels inside the parser document, so a host that built
it calls the same `load` with a two-section `PYGRUN` and the same scanner bytes.
What the composition adds is one place where the pair is checked against itself —
the load. Each document is validated first, so a malformed file is reported as its
own defect and never blamed on the pairing; then a scanner whose vocabulary cannot
cover the plan is refused (`RuntimeLanguageError::Scanner(UnmatchedTerminals(…))`).
A hole between two independently replaced files is therefore a typed load failure,
never a token the executor cannot produce halfway through an input. After the
load, recognition resolves nothing about identity beyond what a standalone
`DeployedScanner` already did per token: the pairing guarantees coverage, it does
not cache a name-to-id map.

The two routes a host uses when it needs more than acceptance are unchanged:
tokenizing alone is `ScannerArtifact::scanner`, and recognition over a host-supplied
token source with an observer is `LoadedArtifact` with `parse_runtime_plan` — which
is what this example's calculator fold keeps doing, because it wants a value per span
before it parses, an interpretation the core does not own.

Parity across the composition is pinned from both sides:
`core/tests/scanner_artifact_deployment.rs` requires the authored `TextLanguage` and
the loaded `RuntimeLanguage` to answer the same inputs identically — acceptance,
failure class, offending span and the complete typed next-atom expectation — and
`core/tests/scanner_artifact_execution.rs` performs the same load with hand-authored
bytes, where no generator exists to have produced anything.

## What the artifact does and does not promise

- **Span coverage.** The payload digest covers the `PLAN` payload slice —
  the bytes actually decoded and executed — not the whole envelope. The
  defense against extension is the loader's typed refusal, not digest span:
  `ValidatedPlan::from_bytes` is the strict whole-artifact loader and refuses
  an envelope carrying trailing sections (`ArtifactError::TrailingBytes`);
  where trailing sections are classified — the projection capability — an
  unknown leading section is refused by name (`UnrecognizedSection`) while
  the independently validated plan beside it still loads. Bytes from an
  unknown producer can never ride along silently beside a valid plan digest.
- **Bounds.** Envelopes are capped at 64 MiB (`MAX_PLAN_ARTIFACT_BYTES`) and
  each counted section at `MAX_PLAN_SECTION_ITEMS` = 1,000,000 entries — both
  published constants of the `recognizer` module, with the dispatch table's
  reach pinned to states × symbols by `RuntimePlan::validate`; over-budget is
  a typed refusal, never a degraded plan.
- **Lexical failures cross the boundary as token facts.** A failing token is
  reported as a token name that cannot become a terminal — its text is
  retained; a scanner-less consumer sees exactly that terminal-unknown
  failure. The token stream may also be a terminal *named* `EOF`: it stays
  ordinary input, and completion is the genuine end of the stream (the two
  never share a representation).
- **Absent evidence stays absent.** A bare graph-built or byte-loaded plan
  carries no authored roles and no diagnostic projection; requesting them
  yields absence, never a reconstruction (see
  [programmatic composition](programmatic-composition.md) for the
  graph-shaped counterpart of that rule).
- **Scanner deployment is global-scanner deployment.** The `PYGSAN` envelope
  carries the resolved machine the walk consults — byte classes, dense
  transitions, dead/match flags, per-state candidate rules, dominance pairs,
  terminal vocabulary, dispositions — and derives arbitration at decode; an
  accepting state whose candidates do not resolve to one winner is a typed
  refusal (`UnresolvedCompetition`, `ArbitrationCycle`), never a tie broken by
  declaration order. DFA construction, contextual plans, participation masks,
  suffix memoization, authored patterns with their provenance and conflict
  witnesses stay generator-side; a table claiming a policy this module cannot
  execute is refused by name (`UnsupportedPolicy`). The scanner envelope has its
  own version (`SCANNER_FORMAT_VERSION`) and its own bounds
  (`MAX_SCANNER_ARTIFACT_BYTES`, `MAX_SCANNER_SECTION_ITEMS`), and state and rule
  ids inside it are artifact-local table positions, exactly as plan ids are
  plan-local.
- **No cross-version promise.** The format is versioned (`FORMAT_VERSION`,
  currently `2`) and backend-specific, and the loader refuses a foreign version
  at the header rather than interpreting its bytes: `FORMAT_VERSION` went to `2`
  with the removal of the never-read terminal goto column, and version-1
  artifacts are refused as `ArtifactError::UnsupportedVersion`, not upgraded. The
  scanner document keeps its own version and was untouched by that change. This
  tutorial makes no portability claim the examples do not test.

The consumer's tests additionally cover the hand-authored route — a valid
artifact assembled without any generator — as the compile-fail and
round-trip evidence recorded in the two example READMEs.
