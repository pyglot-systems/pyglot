# Runtime-only calculator consumer

This standalone binary depends only on `pyglot-runtime`. It reads and validates a
separately produced parser artifact, accepts a pretokenized calculator stream,
and folds terminal/reduction events into an integer result. It does not import,
link, or invoke the grammar frontend or generator. The parser artifact is generated at
`examples/runtime-artifact/generated.plan`. Run the producer before compiling
the consumer tests, which embed this ignored file.

## Build, test, and run from the repository root

```sh
cargo tree -p runtime-artifact-consumer \
  --manifest-path examples/runtime-artifact-consumer/Cargo.toml
cargo run --locked --manifest-path examples/runtime-artifact/Cargo.toml -- \
  --artifact examples/runtime-artifact/generated.plan \
  --report /tmp/calculator-runtime-report.json
cargo test --manifest-path examples/runtime-artifact-consumer/Cargo.toml
cargo run --manifest-path examples/runtime-artifact-consumer/Cargo.toml -- \
  --artifact examples/runtime-artifact/generated.plan \
  --tokens '(,(,NUMBER:2,+,NUMBER:3,),*,NUMBER:4,)'
```

Observed dependency tree (the selected package has no generator dependency):

```text
runtime-artifact-consumer v0.1.0 (<repo>/examples/runtime-artifact-consumer)
└── pyglot-runtime v0.1.0 (<repo>/core/runtime)
```

The test suite also round-trips and executes a hand-authored nullable
`RuntimePlan` using only the runtime crate, preserving the original minimal-plan
lesson. Other tests exercise the generated calculator artifact, span-mapped
evaluation, unexpected input, true EOF, and a distinct lexical failure marker.

The token-list span domain is the UTF-8 byte range of each comma-delimited field
in `--tokens`; it is not a span into original calculator source. `NUMBER:<digits>`
provides a value-bearing terminal. A final `LEXERR` field simulates a token source
that fails to produce its next token and is not passed to the parser as a
terminal. The calculator grammar is intentionally fully parenthesized; it does
not implement ordinary precedence or a source lexer.

## Copy-out proof

The package keeps its relative path dependency on `core/runtime`. The following
copies only this consumer and the runtime crate into a temporary tree, then builds
and runs that copied tree against the external artifact path. No `pyglot` source
or producer crate is copied:

```sh
standalone="$(mktemp -d /tmp/pyglot-runtime-consumer.XXXXXX)"
mkdir -p "$standalone/examples/runtime-artifact-consumer" "$standalone/core"
cp examples/runtime-artifact-consumer/Cargo.toml "$standalone/examples/runtime-artifact-consumer/"
cp -R examples/runtime-artifact-consumer/src "$standalone/examples/runtime-artifact-consumer/"
cp -R core/runtime "$standalone/core/"
cargo tree -p runtime-artifact-consumer \
  --manifest-path "$standalone/examples/runtime-artifact-consumer/Cargo.toml"
cargo run --manifest-path "$standalone/examples/runtime-artifact-consumer/Cargo.toml" -- \
  --artifact "$PWD/examples/runtime-artifact/generated.plan" \
  --tokens '(,(,NUMBER:2,+,NUMBER:3,),*,NUMBER:4,)'
```

Recorded copy-out output (temporary root normalized):

```text
runtime-artifact-consumer v0.1.0 (<tmp>/examples/runtime-artifact-consumer)
└── pyglot-runtime v0.1.0 (<tmp>/core/runtime)
accepted calculator value: 20
```

`cargo run` in the copied tree is both the build and execution check. The copied
consumer's lockfile is generated locally. Its path-only lockfile contains only
`runtime-artifact-consumer` and `pyglot-runtime`, pins no third-party packages,
and remains untracked under the repository-wide ignore policy.

The decoded artifact is validated by `pyglot-runtime`; the consumer checks the
expected root/component names and terminal vocabulary. Those checks do not prove
a cryptographic or cross-version grammar identity: deploy the artifact produced
from the matching calculator grammar and runtime contract. The artifact is a
versioned backend-specific runtime format, not a stable cross-version interchange
promise.
