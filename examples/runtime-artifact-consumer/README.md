# Runtime-only calculator consumer

This standalone binary depends on the `pyglot` package with
`default-features = false`, which is the generator-independent `runtime` module and
nothing else. It reads and validates a separately produced parser artifact, accepts a
pretokenized calculator stream, and folds terminal/reduction events into an integer
result. It does not import, link, or invoke the grammar frontend or generator: in that
feature mode the generator modules are not compiled, so the exclusion cannot be broken
by an accidental import. The parser artifact is generated at
`examples/runtime-artifact/generated.plan`. Run the producer before compiling the
consumer tests, which embed this ignored file.

## Build, test, and run from the repository root

```sh
cargo tree -e normal -p runtime-artifact-consumer \
  --manifest-path examples/runtime-artifact-consumer/Cargo.toml
cargo run --locked --manifest-path examples/runtime-artifact/Cargo.toml -- \
  --artifact examples/runtime-artifact/generated.plan \
  --report /tmp/calculator-runtime-report.json
cargo test --manifest-path examples/runtime-artifact-consumer/Cargo.toml
cargo run --manifest-path examples/runtime-artifact-consumer/Cargo.toml -- \
  --artifact examples/runtime-artifact/generated.plan \
  --tokens '(,(,NUMBER:2,+,NUMBER:3,),*,NUMBER:4,)'
```

Observed dependency tree (`-e normal` is the execution target's graph; no generator
feature is enabled and no external crate appears):

```text
runtime-artifact-consumer v0.1.0 (<repo>/examples/runtime-artifact-consumer)
└── pyglot v0.1.0 (<repo>/core)
```

`cargo tree -p runtime-artifact-consumer -e normal -f "{p} {f}"` prints no feature set
for `pyglot`, and the linked release binary carries no symbol from a generator module:

```sh
nm -C --defined-only target/release/runtime-artifact-consumer \
  | grep -oE 'pyglot::[a-z_0-9]+' | sort | uniq -c
```

```text
    249 pyglot::runtime
```

The count is profile- and revision-specific; the claim is that `pyglot::runtime` is the
only `pyglot` module present. The dependency graph, the feature annotation and the
symbol listing are three independent readings of the same gate, and the generator side
of that gate is pinned by the compile-fail negative control recorded in
[`../runtime-artifact/README.md`](../runtime-artifact/README.md).

The test suite also round-trips and executes a hand-authored nullable `RuntimePlan`
using only the runtime module, preserving the original minimal-plan lesson. Other tests
exercise the generated calculator artifact, span-mapped evaluation, unexpected input,
true EOF, and a distinct lexical failure marker — five tests in total across the binary
and library targets.

The token-list span domain is the UTF-8 byte range of each comma-delimited field
in `--tokens`; it is not a span into original calculator source. `NUMBER:<digits>`
provides a value-bearing terminal. A final `LEXERR` field simulates a token source
that fails to produce its next token and is not passed to the parser as a
terminal. The calculator grammar is intentionally fully parenthesized; it does
not implement ordinary precedence or a source lexer.

## Copy-out proof

The package keeps its relative path dependency on `core`. The following copies this
consumer and the `pyglot` package source into a temporary tree, then builds, tests and
runs that copied tree against the external artifact path. No producer package and no
`examples/runtime-artifact` source is copied:

```sh
standalone="$(mktemp -d /tmp/pyglot-consumer.XXXXXX)"
mkdir -p "$standalone/examples/runtime-artifact-consumer" "$standalone/examples/runtime-artifact"
cp examples/runtime-artifact-consumer/Cargo.toml "$standalone/examples/runtime-artifact-consumer/"
cp -R examples/runtime-artifact-consumer/src "$standalone/examples/runtime-artifact-consumer/"
cp -R core "$standalone/core"
cp examples/runtime-artifact/generated.plan "$standalone/examples/runtime-artifact/generated.plan"
cargo tree -e normal -p runtime-artifact-consumer \
  --manifest-path "$standalone/examples/runtime-artifact-consumer/Cargo.toml"
cargo run --manifest-path "$standalone/examples/runtime-artifact-consumer/Cargo.toml" -- \
  --artifact "$PWD/examples/runtime-artifact/generated.plan" \
  --tokens '(,(,NUMBER:2,+,NUMBER:3,),*,NUMBER:4,)'
cargo test --manifest-path "$standalone/examples/runtime-artifact-consumer/Cargo.toml"
```

Recorded copy-out output (temporary root normalized):

```text
runtime-artifact-consumer v0.1.0 (<tmp>/examples/runtime-artifact-consumer)
└── pyglot v0.1.0 (<tmp>/core)
accepted calculator value: 20
test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

`cargo run` in the copied tree is both the build and execution check. The copied
consumer's lockfile is generated locally. It resolves to two local path packages,
`runtime-artifact-consumer` and `pyglot`, pins no third-party package, and stays
untracked under the repository-wide ignore policy.

What this does and does not establish: the copied tree contains the whole `pyglot`
source, generator modules included, so the copy-out is not a claim that generator
*source* is absent from a deployment bundle. It is the build-and-link claim: with
`default-features = false` the copied package compiles only the runtime module, needs
no registry crate, and produces a working artifact executable. The generator-free
property is enforced by the feature gate — verified positively by the dependency graph
and symbol listing above and negatively by the compile-fail control — not by deleting
files from a copy.

The decoded artifact is validated by `pyglot::runtime`; the consumer checks the
expected root/component names and terminal vocabulary. Those checks do not prove
a cryptographic or cross-version grammar identity: deploy the artifact produced
from the matching calculator grammar and runtime contract. The artifact is a
versioned backend-specific runtime format, not a stable cross-version interchange
promise.
