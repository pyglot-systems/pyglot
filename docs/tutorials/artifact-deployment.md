# Artifact deployment: generate once, execute without the generator

Objective: move a compiled parser across a process (or machine) boundary as
opaque bytes, and execute it in a build that contains no generator code. The
canonical executable evidence is the committed example trio; this tutorial
runs it and reads what each witness proves. Outputs are recorded from this
revision.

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

It emits the artifact and a JSON report — on this run: `artifact_bytes: 4821`,
execution `accepted`, plus prepare/encode/decode/execute timings
(nanoseconds are machine-dependent and vary between runs; the byte identity
below does not). `generated.plan` is generated output and is never tracked;
the producer refuses to write until its own decode-and-execute smoke test has
passed, so a written artifact has already executed once through
`pyglot::runtime`. The payload is canonical — the same grammar at this
revision re-produces the same bytes:

```sh
sha256sum examples/runtime-artifact/generated.plan
```

```text
6288b2ea10f09469888e1606301e41e25f89622b996795a1a9be14ce09cbc300  examples/runtime-artifact/generated.plan
```

One revision note: graph edge order is normalized at the graph owner, so
regenerating a grammar whose edges were added unsorted at this revision yields
different deployed bytes — same content and length, identical recognition, and
previously deployed artifacts still decode and execute unchanged. The
calculator witness bytes above are unaffected.

**Consumer** ([`examples/runtime-artifact-consumer`](../../examples/runtime-artifact-consumer/))
depends on the same `pyglot` package with `default-features = false`, receives
the bytes plus the token *names* (scanner policy is not part of this artifact;
the sample stream is pretokenized), and folds the terminal `NUMBER:` values
from accepted events:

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
[`pyglot::runtime`](../../core/src/runtime/mod.rs) and carries a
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
warning: runtime-artifact-build-app@0.1.0: authored 4821 artifact bytes for the target to execute
executed 4821 artifact bytes built by this package's build script: accepted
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
  published constants of the `runtime` module, with the dispatch table's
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
- **No cross-version promise.** The format is versioned and backend-specific;
  this tutorial makes no portability claim the examples do not test.

The consumer's tests additionally cover the hand-authored route — a valid
artifact assembled without any generator — as the compile-fail and
round-trip evidence recorded in the two example READMEs.
