# Build-script artifact witness (host generator, execution-only target)

This is the deployment form where the *build* machine may hold the generator but the
*deployed artifact* may not: the application authors its own parser artifact inside
`build.rs` and embeds the bytes with `include_bytes!(concat!(env!("OUT_DIR"), …))`, so
the shipped executable carries a compiled dispatch table and no authoring code.

It is the witness for the one claim that a single package makes possible and two packages
made awkward: the same `pyglot` package is used on both sides of the host/target boundary,
selected by feature per dependency edge.

```toml
[build-dependencies]
pyglot = { path = "../../core", features = ["generator"] }

[dependencies]
pyglot = { path = "../../core", default-features = false }
```

Feature separation between a build script and the target it builds requires
`resolver = "2"`; with the v1 resolver the host and target feature sets are unified and
the generator reappears in the target graph.

## Run

```sh
cargo run --manifest-path examples/runtime-artifact-build/Cargo.toml
cargo tree -e normal -p runtime-artifact-build-app \
  --manifest-path examples/runtime-artifact-build/Cargo.toml
cargo tree -e normal,build -p runtime-artifact-build-app \
  --manifest-path examples/runtime-artifact-build/Cargo.toml
```

Recorded output:

```text
warning: runtime-artifact-build-app@0.1.0: authored 4173 artifact bytes for the target to execute
executed 4173 artifact bytes built by this package's build script: accepted
```

`build.rs` builds `ParserPlan::build(CALCULATOR_GRAMMAR)` — the same grammar as the other
two examples — calls `runtime_artifact_bytes`, and writes the result to `$OUT_DIR`. The
target decodes and executes it over the same nine pretokenized tokens the file-based
consumer uses, so a successful run means the bytes authored by the host-side generator
are accepted by the generator-free executor.

## What the two graphs show

Target graph (`-e normal`) — one local package, no features, no external crates:

```text
runtime-artifact-build-app v0.1.0 (<repo>/examples/runtime-artifact-build)
└── pyglot v0.1.0 (<repo>/core)
```

Host graph (`-e normal,build`) — the generator edge appears only under
`[build-dependencies]`, annotated `default,generator`, and pulls the generator-only
dependencies with it:

```text
runtime-artifact-build-app v0.1.0 (<repo>/examples/runtime-artifact-build)
└── pyglot v0.1.0 (<repo>/core)
[build-dependencies]
└── pyglot v0.1.0 (<repo>/core) default,generator
    ├── regex-automata v0.4.19 …
    ├── regex-syntax v0.8.12 …
    └── thiserror v1.0.69
        └── thiserror-impl v1.0.69 (proc-macro)
```

The bytes are the same bytes: the artifact this build script authors is byte-identical to
the file the producer example writes (`4173` bytes,
`sha256 669f27f7f8848b7a9e12ecfccfc5ba31df5281b905a6de3059b36b1c4f1d00a8`). Same package,
same grammar, one format version — an accidental divergence in encoding between host and
target would show up here as a decode failure or a length change, not as a passing run.

## The limitation this witness exists to make visible

The resolver splits *edges*, not *packages*. An ordinary dependency of this application
that itself enables `generator` — a shared helper crate that both authors and executes
plans — unifies `generator` into the target feature set, and the generator is compiled
into the shipped executable even though this package asked for `default-features = false`.
That is standard Cargo feature unification, not a defect of this layout, and it is the
reason host-side generation belongs on a build edge like this one rather than behind a
helper crate reached through an ordinary dependency. The compile-time witnesses that
catch it are the same two used here: `cargo tree -e normal` for the graph, and the
compile-fail control recorded in
[`../runtime-artifact/README.md`](../runtime-artifact/README.md) for the API surface.

`build.rs` reruns on a grammar change (`cargo:rerun-if-changed` names the grammar source
it embeds). The artifact is generated output and is never tracked; a clean checkout
produces it during the build.
