# First scanner: author, scan, parse, read diagnostics

Objective: author the smallest useful combined language (a scanner plus a
grammar) in one text source, recognize good and bad inputs, read the typed
diagnostic of a rejection, and inspect the token stream the parser consumed.
Every output below is recorded from this revision.

Prerequisite: a Rust toolchain (the repository pins nightly through
[`rust-toolchain.toml`](../../rust-toolchain.toml)); create a binary crate
with `pyglot` as a path dependency (see the README's
[Get started](../../README.md#get-started-in-five-minutes) for the dependency
forms).

## 1. Author the language

One combined source carries both sections: a `lexer` section of regular rules
and a `parser` section of EBNF rules. This language admits exactly two decimal
number tokens separated by spaces — nothing else, and deliberately no numeric
value semantics:

```rust
let source = "lexer\nNUMBER = [0-9]+\nWS = [\" \"]+ -> skip\nparser\naxiom Pair\nPair = NUMBER NUMBER\n";
```

Unwrapped for reading:

```text
lexer
NUMBER = [0-9]+
WS = [" "]+ -> skip
parser
axiom Pair
Pair = NUMBER NUMBER
```

`NUMBER = [0-9]+` emits the terminal `NUMBER`; `WS = [" "]+ -> skip` consumes
runs of the plain space and emits nothing — the class deliberately names one
scalar rather than a general whitespace class, so characters a given language
does not allow cannot slip through as trivia (see the README's
[lexical syntax](../../README.md#lexical-syntax)). `axiom Pair` names the
start component; `Pair = NUMBER NUMBER` is the sentence shape.

## 2. Build once, recognize many inputs

`TextLanguage::build` runs both frontends over one validated snapshot and
validates the scanner plan *once*, returning an owned product whose
`recognize(text)` constructs only a scanner per input — no plan rebuild, no
generator call per input. This is the reuse pattern the language is designed
around: preparation is the expensive phase, and plans depend on nothing about
the input. `build_with(source, BuildOptions { .. })` is the same compilation when
optional authored roles or diagnostic records are wanted, and the two-step
`compile(source)?.into_text_language()` stays for a consumer who needs the
intermediate `LinkedLanguage` handle itself.

```rust
use pyglot::lexer::GlobalScanner;
use pyglot::pilot::types::TokenSource;
use pyglot::syntax::environment::TextLanguage;

let language = TextLanguage::build(source)
    .expect("the source compiles and the scanner validates");

assert!(language.recognize("12 34").is_ok());
assert!(language.recognize("7 89").is_ok());
```

Scanner generation refuses *before any input is attempted* when the lexer rules
violate the scanner boundary — a nullable rule, an empty language, or
competition that declaration order cannot decide (dominance `A > B` declares
that decision; see the lexer example in the
[README](../../README.md#lexical-syntax)). `TextLanguage::build` reports this as
`TextLanguageBuildError::ScannerGeneration`, never as a silently degraded
token category.

## 3. Read the typed diagnostic

A rejection is a `ParseFailure` with a typed `kind`, a byte span into the
input, and the row's expectation — not prose to pattern-match:

```rust
let failure = language.recognize("12").expect_err("a lone number is not a pair");
println!("rejected \"12\": kind={:?} span={:?} expected={:?}",
	failure.kind, failure.span, failure.expected);

let lexical = language.recognize("12 x").expect_err("no rule covers `x`");
println!("rejected \"12 x\": kind={:?} span={:?}", lexical.kind, lexical.span);
```

Recorded output:

```text
rejected "12": kind=EarlyEof span=Some(TargetSpan { start: 2, end: 2 }) expected=["NUMBER"]
rejected "12 x": kind=LexicalFailure span=Some(TargetSpan { start: 3, end: 4 })
```

The two kinds name different layers: `EarlyEof` is a *parser* statement (the
sentence ended where `Pair` still required a second `NUMBER`; `expected` lists
the admitted terminal spellings at that row), while `LexicalFailure` is a
*scanner* statement (no rule covers the byte at `3..4`, so no token exists to
report an expectation about — hence no `expected` list applies). `expected` is
a row admission, not a consumption guarantee, and genuine end-of-input never
appears in it; `expected_atoms` carries the complete typed set including the
end-of-input control atom — see
[Diagnostics and conflict witnesses](../../README.md#diagnostics-and-conflict-witnesses).
`ParseFailure` has no `Display`: presenting it is the application's decision.

## 4. Read the token stream the parser consumed

`recognize` hides the middle of the pipeline. The same validated scanner plan
can be driven by hand — the scanner is one implementation of the `TokenSource`
interface the parser consumes, and `peek`/`bump`/`token_span` come from
`pyglot::pilot::types::TokenSource`, which must be in scope:

```rust
let mut scanner = GlobalScanner::new("12 34", language.scanner_plan());
while let Some(token) = scanner.peek() {
	println!("token {:?} span {:?}", token.name(), scanner.token_span());
	scanner.bump();
}
```

Recorded output for `12 34`:

```text
token "NUMBER" span Some(TargetSpan { start: 0, end: 2 })
token "NUMBER" span Some(TargetSpan { start: 3, end: 5 })
```

Two NUMBER tokens, spans into the original text, and no entry for the
separating space: `-> skip` produced no token, no span and no event.

## Where the executable evidence lives

The construction path shown here is executed as doctests on
`TextLanguage::build` and `TextLanguage::build_with`, on
`LinkedLanguage::recognize` and `LinkedLanguage::into_text_language`
(`cargo test -p pyglot --doc`), and the combined-source frontends are exercised
by `core/tests/syntax_environment.rs` and `core/tests/syntax_lexer_frontend.rs`.
This tutorial's own source, its recognized inputs and both recorded rejections
are asserted by `core/tests/mini_language_showcase.rs`, together with a concise
language using groups, dominance, a fragment and authored roles. The lexer
semantics shown above — fragments, dominance, one-terminal-two-rules — are
pinned by the scanner test suite; capabilities and their verification status are
inventoried in [FEATURES.md](../../FEATURES.md).

## Boundaries

Recognition is membership plus optional events; this tutorial deliberately
builds no tree and no value. Structural projection and role queries are
opt-in layers over the same plans (`docs/tutorials/` does not cover them yet —
see the README's
[Query the structure](../../README.md#query-the-structure) and
`core/tests/structural_queries.rs`). To compose a language from a graph a
program built instead of authored text, continue with
[programmatic composition](programmatic-composition.md); to deploy the scanner
and the parser without the generator, continue with
[artifact deployment](artifact-deployment.md). The scanner you authored here is
deployable on its own: `GlobalScannerPlan::runtime_artifact_bytes` encodes the
validated tables as a `PYGSAN` document, and a `default-features = false` build
decodes it with `pyglot::recognizer::scanner::ScannerArtifact::from_bytes` and walks
it over `&str` — same token names, same spans, same committed-cursor semantics as
the `GlobalScanner` used above, with no lexical specification and no regular
expression present in that build. Load that document beside the language's parser
document and the whole text language deploys in one call:
`TextLanguage::runtime_artifact_pair` here, `pyglot::recognizer::RuntimeLanguage::load`
and `recognize(text)` there.
