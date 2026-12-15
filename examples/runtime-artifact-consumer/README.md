# Runtime-only calculator consumer

This standalone binary depends on the `pyglot` package with
`default-features = false`, which is the generator-independent `recognizer` module and
nothing else. It reads and validates a separately produced parser artifact and folds
terminal/reduction events into an integer result. Its tokens arrive by one of two
routes: a pretokenized calculator stream on the command line, or a calculator
*source* document tokenized by a second decoded artifact — the deployed scanner
tables (`PYGSAN`), paired with the plan by terminal name before the first token is
read. It does not import, link, or invoke the grammar frontend or generator: in that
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
cargo run --manifest-path examples/runtime-artifact-consumer/Cargo.toml -- \
  --artifact examples/runtime-artifact/generated.plan \
  --scanner-artifact examples/runtime-artifact/generated.scan \
  --source ' (12 + (3 * 4)) '
```

Exactly one of `--tokens` and `--source` is required; `--source` additionally requires
`--scanner-artifact`. The source run prints `accepted calculator value: 24`.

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
    296 pyglot::recognizer
```

That listing is one recording — revision `44fc6ef7`, this host, default release
profile, GNU nm 2.47 — and the number is illustrative, never an invariant: it moves
with revision, profile and toolchain, which is why the previous recording of this
same listing read 291. The load-bearing claim is module **singularity**, which is
about the shape of the listing and not its sum: `pyglot::recognizer` is the only
`pyglot` module present — one line, whatever count follows it — including
`pyglot::recognizer::scanner`, the deployed scanner codec and walk, which reaches no
generator code from inside the runtime module. Anything else in the listing, a
`pyglot::syntax` or `pyglot::lexer` line at any count, is the gate failing.
The dependency graph, the feature annotation and the
symbol listing are three independent readings of the same gate, and the generator side
of that gate is pinned by the compile-fail negative control recorded in
[`../runtime-artifact/README.md`](../runtime-artifact/README.md).

The test suite also round-trips and executes a hand-authored nullable `RuntimePlan`
using only the `recognizer` module, preserving the original minimal-plan lesson. Other tests
exercise the generated calculator artifact, span-mapped evaluation, unexpected input,
true EOF, and a distinct lexical failure marker, and drive the source route end to end
from the two generated artifacts — seven tests in total across the binary and library
targets. Both artifact files are generated output embedded at compile time, so the
producer run above must precede `cargo test`.

The token-list span domain is the UTF-8 byte range of each comma-delimited field
in `--tokens`; it is not a span into original calculator source. `NUMBER:<digits>`
provides a value-bearing terminal. A final `LEXERR` field simulates a token source
that fails to produce its next token and is not passed to the parser as a
terminal. The calculator grammar is intentionally fully parenthesized; it does
not implement ordinary precedence or a source lexer.

## Source route

`evaluate_calculator_source(plan_bytes, scanner_bytes, source)` decodes both artifacts,
refuses a scanner table whose vocabulary does not cover the plan
(`UnmatchedTerminals`), tokenizes `source` with `DeployedScanner`, and hands that
cursor to the same `parse_runtime_plan` the pretokenized route uses. The scanner
implements the runtime's own `RuntimeTokenSource` boundary, so the parser cannot tell a
deployed table apart from any other token source — which is the point of the pairing:
no adapter, no shared identifier space, only names.

Value decoding stays on this side of the boundary, as it must. The core hands out a
terminal name and a target span; this calculator decides that the bytes of a `NUMBER`
lexeme are a decimal `i64`, in a pre-pass over its own cursor so the span-keyed value
map is complete before the fold reads it. Two consequences are pinned by tests: a
character in no rule (``?``) is a lexical failure that the parser rejects at its byte,
not a character skipped to carry on; and a `NUMBER` lexeme too wide for `i64` is a
typed fold error, not a silently narrowed integer.

The core does own the pairing as a product: `pyglot::recognizer::RuntimeLanguage::load`
takes these same two documents and adds `recognize(text)` — this route with the
fold's place left empty, exercised in the generator-free build by
`core/tests/scanner_artifact_execution.rs` against hand-authored bytes. This example
deliberately does not call it. A calculator needs the value pre-pass its own cursor
performs, so it consumes the decoded documents itself; a host whose answer to a text
document is acceptance uses the composition instead. Both are the same two artifacts
and the same executor.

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
cp examples/runtime-artifact/generated.scan "$standalone/examples/runtime-artifact/generated.scan"
cargo tree -e normal -p runtime-artifact-consumer \
  --manifest-path "$standalone/examples/runtime-artifact-consumer/Cargo.toml"
cargo run --manifest-path "$standalone/examples/runtime-artifact-consumer/Cargo.toml" -- \
  --artifact "$PWD/examples/runtime-artifact/generated.plan" \
  --tokens '(,(,NUMBER:2,+,NUMBER:3,),*,NUMBER:4,)'
cargo run --manifest-path "$standalone/examples/runtime-artifact-consumer/Cargo.toml" -- \
  --artifact "$PWD/examples/runtime-artifact/generated.plan" \
  --scanner-artifact "$PWD/examples/runtime-artifact/generated.scan" \
  --source ' (12 + (3 * 4)) '
cargo test --manifest-path "$standalone/examples/runtime-artifact-consumer/Cargo.toml"
```

Recorded copy-out output (temporary root normalized):

```text
runtime-artifact-consumer v0.1.0 (<tmp>/examples/runtime-artifact-consumer)
└── pyglot v0.1.0 (<tmp>/core)
accepted calculator value: 20
accepted calculator value: 24
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

Both `cargo run` lines in the copied tree are build-and-execution checks: the first
deploys only the parser artifact and takes its tokens from the command line, the second
additionally deploys the scanner artifact and tokenizes a source document. The copied
tree's `Cargo.lock` is regenerated locally and lists the same two local packages, so
the scanner deployment adds no dependency to the generator-free graph. The copied
consumer's lockfile is generated locally. It resolves to two local path packages,
`runtime-artifact-consumer` and `pyglot`, pins no third-party package, and stays
untracked under the repository-wide ignore policy.

What this does and does not establish: the copied tree contains the whole `pyglot`
source, generator modules included, so the copy-out is not a claim that generator
*source* is absent from a deployment bundle. It is the build-and-link claim: with
`default-features = false` the copied package compiles only the `recognizer` module, needs
no registry crate, and produces a working artifact executable. The generator-free
property is enforced by the feature gate — verified positively by the dependency graph
and symbol listing above and negatively by the compile-fail control — not by deleting
files from a copy.

The decoded artifact is validated by `pyglot::recognizer`; the consumer checks the
expected root/component names and terminal vocabulary. Those checks do not prove
a cryptographic or cross-version grammar identity: deploy the artifact produced
from the matching calculator grammar and runtime contract. The artifact is a
versioned backend-specific runtime format, not a stable cross-version interchange
promise.
