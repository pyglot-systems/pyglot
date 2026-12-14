# Pyglot

Pyglot is a Rust toolkit for generating lexical scanners and deterministic parsers directly from authored language specifications. Its native EBNF architecture retains grammar structure in recursive machine networks, providing a source-aware foundation for parsing, diagnostics, semantic processing and language tooling.

## At a glance

- **Native EBNF** — generate directly from recursive per-rule machine nets without expanding authored repetition and alternatives into synthetic BNF productions.
- **Source-aware grammar frontend** — retain authored rule/occurrence identities and source correspondence across supported lowering for source-attributed diagnostics.
- **Deterministic parsing** — construct canonical ELR(1) control over transition networks and classify shift/reduce, reduce/reduce and convergence conflicts.
- **Declarative lexical analysis** — combine regular-language rules with maximal-munch selection, explicit dominance and static determinism validation.
- **Inspectable parsing and source observations** — inspect generated pilot states, transitions, candidates and lookahead, and opt into coarse component/terminal structural views with named queries.
- **Composable plans** — reuse generated scanners and parser plans independently, accept interchangeable token sources, and define semantic processing in the application.
- **Deploy without the generator** — a validated plan and a validated scanner table encode as two independently versioned documents, `PYGRUN` and `PYGSAN`; `pyglot` at `default-features = false` decodes both, validates each, pairs them once by emitted-terminal name and recognizes text through the same executor. Grammar construction, contextual plans and host-supplied scan predicates stay generator-side, and a table claiming any other arbitration policy is refused by name rather than reinterpreted.
- **Combined-language generation** — compile one source with linked lexer and parser sections into a reusable product: `TextLanguage::build(source)` is the one-call entry, and `TextLanguage::build_with(source, BuildOptions)` the same call retaining optional authored roles and diagnostic records; the two-step route `compile`/`compile_with(source, BuildOptions)` + `into_text_language()` stays for consumers who need the intermediate `LinkedLanguage` handle, its `LexicalSpec`, or parser-only linkage; the product validates the scanner once and its `recognize(text)` runs without rebuilding; `recognize()` on the handle is the one-shot convenience; external token source parsing is always available; scanner generation refusal catches nullable or empty rules before they silently produce an unusable token category; `parser().authored_roles()` and `source_diagnostics()` expose authored metadata composed from the same compilation.

## Get started in five minutes

Pyglot is not published to crates.io, so link it by path or pin an exact git
commit; never guess a registry release:

```toml
# author, generate and execute (the default feature mode):
pyglot = { path = "path/to/pyglot/core" }

# execution only — the generator-free build of the same package:
pyglot = { path = "path/to/pyglot/core", default-features = false }

# build-script split: the host authors, the deployed target only executes
# (the v2 feature resolver keeps the two edges apart — see
# examples/runtime-artifact-build):
[build-dependencies]
pyglot = { path = "path/to/pyglot/core", features = ["generator"] }
[dependencies]
pyglot = { path = "path/to/pyglot/core", default-features = false }
```

**Author or load a language.** The ordinary route compiles one combined source —
the `lexer` and `parser` sections of one language — into a reusable text product
in a single call. `TextLanguage::build` validates the scanner once, so
`recognize(text)` rebuilds nothing per input:

```rust
use pyglot::syntax::environment::TextLanguage;

let source = "lexer\nNUMBER = [0-9]+\nWS = [\" \"]+ -> skip\nparser\naxiom Pair\nPair = NUMBER NUMBER\n";
let language = TextLanguage::build(source)
    .expect("the source compiles and the scanner validates");
```

`TextLanguage::build_with(source, BuildOptions { authored_roles: true, ..Default::default() })`
is the same compilation when the optional authored evidence is wanted, and the
two-step `compile(source)` + `into_text_language()` route stays for consumers who
need the intermediate `LinkedLanguage` handle with its lexical specification and
terminal-linkage evidence — see
[Author the language in files](#author-the-language-in-files). A concise combined
source of exactly this shape, with lexical groups, dominance, a fragment, counted
repetition, a skip disposition and authored roles, is executed by
`core/tests/mini_language_showcase.rs`, so the documented authoring forms are
tested rather than remembered.

The same library takes graphs a *program* builds — no source text and no
serialization round trip — and a raw graph carries no authored roles or
spans; the plan reports them as absent, never fabricated:

```rust
use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey, NodeId,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::parser::ParserPlan;

let mut grammar = BasicGrammar::new();
let axiom = SimpleSymbol::non_terminal("S");
let rule = grammar.add_rule(BasicGrammarRule::new(
	axiom.clone(),
	BasicGrammarNode::new(BasicGrammarNodePayload::new(0, false)),
).expect("entry node id is in range"))?;
grammar.add_node(rule, BasicGrammarNode::new(BasicGrammarNodePayload::new(1, true)))?;
grammar.add_edge(
	GrammarNodeKey::new(rule, NodeId(0)),
	SimpleSymbol::terminal("NUMBER"),
	GrammarNodeKey::new(rule, NodeId(1)),
)?;
grammar.set_axiom(&axiom)?; // rule registration never selects the axiom
let plan = ParserPlan::from_grammar(grammar).expect("validated ELR(1) graph builds a plan");
```

(`from_grammar` runs the full canonical validation — explicit axiom,
normalized deterministic component net, ELR(1) determinism — and refuses
invalid graphs with a typed `ParserBuildError`.)

**Check and parse.** Recognition is membership; a rejection names its kind:

```rust
assert!(language.recognize("12 34").is_ok());
let failure = language.recognize("12").expect_err("a lone number is not a pair");
assert!(matches!(
	failure.kind,
	pyglot::parser::ParseFailureKind::EarlyEof
)); // end of input reached where NUMBER was required
```

(`ParserFailure` has no `Display`; the application presents it — see
[Diagnostics and conflict witnesses](#diagnostics-and-conflict-witnesses).)

**Deploy optional evidence.** A `ParserPlan` — from either route above —
exports the versioned standalone artifact; a consumer needs only
`pyglot` with `default-features = false`, the token names and the bytes:

```rust
use pyglot::recognizer::{RuntimeTokenSource, ValidatedPlan, parse_runtime_plan};

let bytes = plan.runtime_artifact_bytes().expect("plan exports its artifact");
let deployed = ValidatedPlan::from_bytes(&bytes).expect("bytes decode and validate");

struct Names<'a> { names: &'a [&'a str], at: usize }
impl RuntimeTokenSource for Names<'_> {
	fn peek(&mut self) -> Option<&str> { self.names.get(self.at).copied() }
	fn bump(&mut self) { self.at += 1; }
}
parse_runtime_plan(&deployed, &mut Names { names: &["NUMBER"], at: 0 }, None)
	.expect("the artifact recognizes what the plan did");
```

The producer/consumer pairs that turn this sketch into deployed processes —
independently distributed bytes, an embedded build-script witness, and the
dependency-graph evidence that the consumer links no generator — are
[`examples/runtime-artifact`](examples/runtime-artifact/README.md),
[`examples/runtime-artifact-consumer`](examples/runtime-artifact-consumer/README.md)
and [`examples/runtime-artifact-build`](examples/runtime-artifact-build/README.md).

**Examples and API documentation.** The three standing routes in this
repository, each runnable against this revision:

- `docs/tutorials/first-scanner.md` — author a small text language, scan,
  parse, and read the diagnostics ([index](docs/tutorials/)).
- `core/examples/programmatic_graph_parser.rs` —
  `cargo run -p pyglot --example programmatic_graph_parser`: graph-built
  plan, artifact export, generator-free re-execution, typed graph refusals.
- `examples/runtime-artifact` + `-consumer` + `-build` — the three
  generator-free deployment witnesses.

Cost instrumentation for the deployed dispatch tables is runnable here too:
`cargo run -p pyglot --example dispatch_shape_metrics -- <artifact-file>` reports a
stored artifact's section bytes, dense-table occupancy with per-row histograms, and
its load cost (this binary builds and runs at `default-features = false` as well),
while `cargo run -p pyglot --example plan_metrics -- --prepare-cost
--with-diagnostics --dense-shape <grammar-file>...` reports the generator-side
phases, the recognition-versus-sidecar byte split, and the same shape report for
grammars with no stored artifact. [`BENCHMARKS.md`](BENCHMARKS.md) carries the
recorded numbers, the reproduction commands with toolchain and host provenance, and
what those numbers do not claim.

`cargo doc -p pyglot --no-deps --open` is the API reference; the minimal
mode's docs build the same way with `--no-default-features`. One command assembles
both rustdoc modes, the Markdown guides, the rendered figures and a link check
into a navigable site under the ignored `target/docs-site/`:
[`scripts/docs/build-docs-site.sh`](scripts/docs/build-docs-site.sh), described in
[`docs/README.md`](docs/README.md). No generated site file is tracked, and no
documentation job publishes anything: deployment stays a maintainer operation.

## Generate a scanner and a parser

The five-minute route above composes the same operations behind two convenience calls; this walkthrough shows the pieces it composes — the standalone grammar and lexer frontends meeting at execution. That is the entire first program:

```rust
use pyglot::lexer::{GlobalScanner, GlobalScannerPlan};
use pyglot::syntax::lexer;
use pyglot::parser::ParserPlan;

fn main() {
    let grammar = r#"
    axiom Document
    terminal STRING
    terminal NUMBER
    terminal LBRACE
    terminal RBRACE
    terminal COLON
    terminal COMMA

    Document = LBRACE Members? RBRACE
    Members = Member (COMMA Member)*
    Member = STRING COLON Value
    Value = NUMBER
    "#;

    let lexer = r#"
    STRING = /"([^"\\]|\\.)*"/
    NUMBER = [0-9]+
    LBRACE = "{"
    RBRACE = "}"
    COLON = ":"
    COMMA = ","
    WS = [" " \t \r \n]+ -> skip
    "#;

    let parser = ParserPlan::build(grammar).expect("grammar compiles");

    let spec = syntax::lexer::parse(lexer).expect("lexer source compiles");
    let scanner = GlobalScannerPlan::build_default(&spec).expect("scanner compiles");

    let input = r#"{"x": 1}"#;
    let mut tokens = GlobalScanner::new(input, &scanner);

    parser.parse(&mut tokens).expect("input is accepted");
    println!("accepted {input}");
}
```

```text
accepted {"x": 1}
```

The two frontends are independent and meet only at execution. `ParserPlan::build` compiles grammar text into an ELR(1) plan; `syntax::lexer::parse` lowers lexer text to a `LexicalSpec`, and `GlobalScannerPlan::build_default` validates that specification into a scanner plan. `GlobalScanner` is then one implementation of the `TokenSource` interface the parser consumes — a scanner can be replaced, or a parser fed from another source entirely, without touching either plan. `peek`/`bump` and the rest of that interface come from `pyglot::pilot::types::TokenSource`, which must be in scope to drive a token source by hand.

This language is **JSON-like, not conforming JSON**: numbers are non-negative integers and `Value` admits numbers only. The canonical JSON description in the [languages collection](https://github.com/pyglot-systems/pyglot-languages) is a different, conforming language: one combined concise source — a `lexer` section and a `parser` section in a single `.pyglot` file — beside its manifest, corpus and positive/negative fixtures, so the reusable description is compiled through `TextLanguage::build` rather than through two separate files.

Every program on this page is a binary in the examples workspace or an example in this repository, and every output below comes from a run of it: the [quickstart](https://github.com/pyglot-systems/pyglot-examples/tree/main/crates/quickstart) steps, whose printed output is asserted line-for-line by `cargo test --locked -p quickstart`; the `calculator` and `convergence` commands further down, reproduced with the commands shown there; and the role-count table, whose three counts are what `cargo run --example authored-roles` prints for those queries on input `a a a a a`. The grammar and lexer excerpts are the authored text those binaries compile, quoted from the files they include:

```sh
git clone https://github.com/pyglot-systems/pyglot-examples.git
cd pyglot-examples
cargo run --locked -p quickstart --bin scan_and_parse
```

## Author the language in files

The ordinary file layout is one combined source, compiled in one call:

```rust
use pyglot::syntax::environment::TextLanguage;

const LANGUAGE: &str = include_str!("../language/language.pyglot");

let language = TextLanguage::build(LANGUAGE).expect("combined source compiles");
```

The separate-unit layout stays available for a project that keeps the two
domains as two files — the same two frontends, meeting at execution:

```rust
const GRAMMAR: &str = include_str!("../language/json-like.pyglot");
const LEXER: &str = include_str!("../language/json-like.lex");

let parser = ParserPlan::build(GRAMMAR).expect("grammar compiles");
let spec = syntax::lexer::parse(LEXER).expect("lexer source compiles");
let scanner = GlobalScannerPlan::build_default(&spec).expect("scanner compiles");
```

`include_str!` embeds source *text* at compile time; it is not a precompiled artifact, and this program still generates its plans at startup. Plans depend on nothing about the input, so build them once and scan many inputs — plan construction is the expensive phase. The [calculator](https://github.com/pyglot-systems/pyglot-examples/tree/main/crates/calculator) and the [quickstart's third binary](https://github.com/pyglot-systems/pyglot-examples/blob/main/crates/quickstart/src/bin/authored_files.rs) use the separate-unit layout; the JSON description in the languages collection is a combined file of the first shape. The two-step combined route, `compile`/`compile_with` followed by `LinkedLanguage::into_text_language()`, composes the identical product and stays the entry when the intermediate handle is wanted on its own — its `LexicalSpec`, standalone `scanner_plan()` access, or the parser-only fallback before product construction.

### Grammar syntax

`axiom NAME` and `terminal NAME` declare the start component and the parser-facing terminals; `NAME = expression` declares a rule; rules are separated by newlines or semicolons, `#` starts a comment. Expressions combine literals `"…"`, terminal and nonterminal references, grouping `(…)`, alternation `|`, juxtaposition for sequence, and the postfix `?`, `*`, `+` operators. `@name` labels a child position with an authored role, at most one per reference or literal. There is no epsilon production, no module system and no semantic actions: meaning stays in the application.

### Lexical syntax

Native atoms are quoted literals, character classes (`[" " \t \r \n]`, `[^\n]`), fragment references, groups, `|` alternation, juxtaposition, and postfix `?`, `*`, `+`. `fragment NAME = …` declares a reusable name that is never a token. A rule's disposition is declared, not inferred: an omitted `-> TERMINAL` means the rule emits the terminal of its own name, `-> skip` consumes the match and emits nothing, and `A > B` states directed, non-transitive dominance over *rule identities*. This text is executed over the input `value x1 42 0x1f # trailing note`:

```text
# Fragments are reusable names in their own namespace; they are not tokens.
fragment ALPHA = [A-Za-z_]
fragment ALNUM = [A-Za-z0-9_]

IDENT = ALPHA ALNUM*
KEYWORD = "value"
# Same matched length on `value`: maximal munch cannot decide, so say so.
KEYWORD > IDENT

# Two rules, one emitted parser terminal. `0x1f` is HEX, `42` is DECIMAL, and the
# parser downstream sees NUMBER for both.
DECIMAL = [0-9]+ -> NUMBER
HEX = "0x" [0-9a-fA-F]+ -> NUMBER

# Skip consumes the match and continues scanning: no token, no span, no event.
COMMENT = "#" [^\n]* -> skip
WS = [" " \t \r \n]+ -> skip
```

```text
"value"  rule KEYWORD  -> terminal KEYWORD
"x1"     rule IDENT    -> terminal IDENT
"42"     rule DECIMAL  -> terminal NUMBER
"0x1f"   rule HEX      -> terminal NUMBER
```

Rule identity and emitted terminal are therefore separate facts: `DECIMAL` and `HEX` recognize different languages and emit one terminal, the authored rule name survives as rule provenance for diagnostics, and the comment and whitespace produced no tokens at all. Dominance is required here because `KEYWORD` and `IDENT` both match five bytes of `value` and maximal munch cannot decide; without the declaration, `GlobalScannerPlan::build` fails with `LexError::Conflict` and a shortest witness instead of preferring whichever rule was declared first. Declaration order is never a priority.

Rules are authored with native expressions, and two spelling details in `STRING = "\"" ([^\" "\\"] | "\\" [^\n])* "\""` are worth knowing before writing one. The escape operand is `[^\n]`, the complement of a single scalar: `^` complements a class over the full scalar space and an empty class `[]` lowers to the empty language, so the any-scalar atom is `[^]`, which includes U+000A — writing `[^]` where `[^\n]` is meant widens the rule by exactly one scalar, in silence. And a literal double quote inside a class is spelled `\"`, because a bare `"` opens a quoted literal element: `[^\" "\\"]` parses and matches the same set as the minimal `[^\" \\]`, carrying one redundant element. Naming scalars is also how whitespace is authored — `[" " \t \r \n]+` is the language admitting exactly those four characters — where a general Unicode whitespace class additionally admits separators a given language may not allow, so naming them is the correct language rather than a stylistic preference.

## Evaluate with application-owned values

`parse` answers membership and nothing else. Applications that need values use `parse_observed`, which emits source-facing reduction events for an application-owned fold — no universal syntax tree is imposed:

```sh
cargo run --locked -p calculator -- "2 + 3 * 4"
```

prints `14`. The [calculator](https://github.com/pyglot-systems/pyglot-examples/tree/main/crates/calculator) keeps its own expression representation, evaluation rules and error types; the [Kaleidoscope compiler](https://github.com/pyglot-systems/pyglot-examples/tree/main/crates/kaleidoscope) drives an interpreter, LLVM IR and an optional JIT from the same kind of fold. Events are coarse on purpose: `TerminalRead { terminal, span }` carries the span the *token source* supplied — `None` when a source provides no locations, never fabricated into a coordinate — and `ComponentReduced { component, arity }` carries the completed authored component and its child count. The observer is a side channel that cannot alter or abort the parse, and borrowed names are valid only for the duration of the callback, so a fold that keeps evidence copies what it needs.

## Query the structure

An accepted parse can be projected into an opt-in tree of terminal reads and component reductions, then queried with a small, bounded pattern language. Ordinary `ParserPlan::parse` is unchanged: `StructuralPlan::new` prepares the grammar-derived component/terminal schema once, and each `StructuralDocument` binds the observed tree to one exact input snapshot.

Continuing the program above, with the plans it already built:

```rust
use pyglot::structural::{query, StructuralDocument, StructuralPlan};

let structural = StructuralPlan::new(&parser);
let document =
    StructuralDocument::parse(&structural, &scanner, r#"{"x": 1}"#).expect("input parses");
let member_query = structural
    .compile_query(
        "(component:Member (terminal:STRING) @key (component:Value (terminal:NUMBER)) @value)",
    )
    .expect("query compiles against this grammar");
let matches =
    query(document.tree(), &member_query).expect("query completes within its budgets");
for matched in &matches {
    for (name, node) in &matched.captures {
        println!("{name}: {}", document.text(*node).unwrap_or("<span unavailable>"));
    }
}
```

```text
key: "x"
value: 1
```

Nested forms constrain an ordered subsequence of *immediate* children — not arbitrary descendants — and `terminal:`/`component:` keep the two categories distinct even when a rule and a terminal share a spelling. Kind names resolve against the compiled grammar, a prepared query is tied to the exact structural schema that produced the tree, and capture node ids are tree-local: `StructuralDocument::text` resolves a span only against that document's retained input, and a missing span stays missing.

This is a coarse source-facing projection, not a lossless concrete syntax tree: it keeps terminal/component kinds, observed child order and supplied token spans, but not trivia or the authored EBNF occurrence path. See the [capability reference](<FEATURES.md#structural-views-and-queries>), the [structural-query tests](core/tests/structural_queries.rs) and the [pyglot-lab search tutorial](https://github.com/pyglot-systems/pyglot-examples/blob/main/docs/tutorial/structural-search.md).

### Authored roles

`ParserPlan::build_with_roles` returns a `ParserPlan` that carries the `@name` labels a grammar author wrote inside the plan itself — `plan.authored_roles()` exposes them — and `StructuralPlan::new(&plan)` picks that authored field schema up from the plan, letting a query constrain a child position by that role instead of by its place in an unlabelled child list. Roles and diagnostic records are selected by one value on both authored frontends: `ParserPlan::build_with(source, BuildOptions { authored_roles, diagnostics })` is the standalone entry that composes either or both in one call (`build`, `build_with_diagnostics` and `build_with_roles` are its named shortcuts), and `syntax::environment::BuildOptions` is the same type for `compile_with` / `TextLanguage::build_with`. Over the five children of `Roles = Item Item @middle Item Item @tail Item` with input `a a a a a`:

```text
(component:Roles (component:Item) @first (component:Item) @second)                    10
(component:Roles middle:(component:Item) @first tail:(component:Item) @second)         1
(component:Roles tail:(component:Item) @first middle:(component:Item) @second)         0
```

The qualified set is a strict subset of the unqualified one, one embedding is enumerated per observed child occurrence, and reversing the written order yields nothing because the subsequence contract is ordered. Those three numbers together rule out two plausible implementations: a matcher that unioned role-bound positions with kind-matching siblings would admit the unbound positions, and an enumerator that formed a product of the bound sets and then sorted would report the same pair for both written orderings.

Reading a role directly is `node.field(name)`, which answers `FieldOutcome::Present`, `Many` for a role enclosed by repetition, `Absent`, or `Unavailable`. Absent and unavailable must not collapse: with `Range = @start Item ("?" @step Item)? "@" @end Item`, the input `a @ a` reports `step: absent` — the author declared it and this document did not take it — while `never_authored: unavailable` reports a name this owner never declared. `cargo run --example authored-roles` runs all three patterns over that owner and prints these counts.

## Construct a specification in code

`syntax::lexer::parse` is the authoring route. `LexicalSpec::builder()` builds the same model for a specification a *program* produces — a language generator, a migration from another scanner description, a transform that rewrites rules before any text exists:

```rust
use pyglot::lexer::{GlobalScannerPlan, LexicalSpec, RegularExpression};

let mut builder = LexicalSpec::builder();
builder.emit(
	RegularExpression::sequence([
		RegularExpression::literal("\""),
		RegularExpression::zero_or_more(RegularExpression::alternation([
			RegularExpression::negated_character_class(['"', '\\']),
			RegularExpression::sequence([
				RegularExpression::literal("\\"),
				RegularExpression::negated_character_class(['\n']),
			]),
		])),
		RegularExpression::literal("\""),
	]),
	"STRING",
);
builder.emit(RegularExpression::one_or_more(RegularExpression::range('0', '9')), "NUMBER");
builder.emit_literal("{", "LBRACE");
builder.emit_literal("}", "RBRACE");
builder.emit_literal(":", "COLON");
builder.emit_literal(",", "COMMA");
builder.skip(RegularExpression::one_or_more(RegularExpression::character_class([
	' ', '\t', '\r', '\n',
])));
let programmatic = builder.build();
let scanner = GlobalScannerPlan::build_default(&programmatic).expect("scanner compiles");
```

Each `emit_*`/`skip_*` call returns its `LexicalRuleId`, so `dominates` is declared between identities rather than derived from declaration syntax, and `define` introduces a named sub-expression the way `fragment` does in authored text. This is a secondary interface, not a second scanner: the builder and `syntax::lexer::parse` lower into the same `LexicalSpec` model, `GlobalScannerPlan::build_default` — the default-limits form of `GlobalScannerPlan::build`, which takes explicit resource limits — is the single validation point both routes pass through, and a quickstart binary recognizes its inputs through both routes, asserting one `(terminal, lexeme)` stream per input, the raw-regex and native `STRING` equivalence above, an identical `no_token_cause()` classification for a lexical failure that follows a skipped run, and a `dominates` declaration between two rule ids resolving competition that declaration order cannot decide.

The parser side has the same programmatic route: `BasicGrammar` builds a grammar graph directly (rules, nodes, labeled edges, explicit `set_axiom`), and `ParserPlan::from_grammar` turns that graph into a reusable plan with no authored text and no serialization round trip. The graph type attests to storage, not to validity, so the full canonical validation still runs: a graph missing its axiom or an unresolved call is refused as `ParserBuildError::GraphValidation` carrying the exact `Elr1ValidationError`, a non-ELR(1) net as the ordinary `ParserBuildError::Conflict` diagnostics, and a raw graph gains no authored roles or spans — those capabilities stay honestly absent. `from_canonical_grammar_bytes` decodes and calls the same construction, so a graph and its own canonical bytes yield byte-identical plans. [`core/examples/programmatic_graph_parser.rs`](core/examples/programmatic_graph_parser.rs) runs the whole route, export to `recognizer::ValidatedPlan` re-execution included.

```rust
use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey, NodeId,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::parser::ParserPlan;

let axiom = SimpleSymbol::non_terminal("S");
let mut grammar = BasicGrammar::new();
let rule = grammar
	.add_rule(
		BasicGrammarRule::new(
			axiom.clone(),
			BasicGrammarNode::new(BasicGrammarNodePayload::new(0, false)),
		)
		.expect("entry node id is valid"),
	)
	.expect("S registers");
grammar.add_node(rule, BasicGrammarNode::new(BasicGrammarNodePayload::new(1, true))).expect("S1 registers");
grammar
	.add_edge(
		GrammarNodeKey::new(rule, NodeId(0)),
		SimpleSymbol::terminal("NUMBER"),
		GrammarNodeKey::new(rule, NodeId(1)),
	)
	.expect("edge endpoints exist");
grammar.set_axiom(&axiom).expect("S is registered");
let parser = ParserPlan::from_grammar(grammar).expect("normalized ELR(1) graph builds a plan");
// `parser` accepts exactly one NUMBER token; reuse it for every input.
```

## Diagnostics and conflict witnesses

A rejected input reports what kind of failure occurred, where, and what was acceptable there:

```text
rejected {"a": }: UnexpectedToken at bytes 6..7; expected ["NUMBER"]
rejected {"a": 1} @ trailing: LexicalFailure at bytes 9..10; expected []
```

`ParseFailure { kind, span, expected, expected_atoms }` has no `Display` implementation, so the application chooses how to present it; spans are UTF-8 byte offsets, not character counts, which the quickstart's third step pins by locating the same offending `}` at bytes 7..8 under a two-byte key and at 6..7 under an ASCII one. A lexical failure carries an empty `expected` set because no token could be produced at that position at all.

Grammar-side failures are classified before any parser exists. `ParserPlan::build` returns `ParserBuildError::Conflict { diagnostics }`, where each `ParserConflict` carries the shift/reduce, reduce/reduce or convergence category, the lookahead spelling, an optional symbol and a participant count. That projection deliberately excludes the pilot graph, and a diagnosed conflict is not a claim that the source language is ambiguous. A rule that outgrows a bounded resource is the distinct `ParserBuildError::ResourceLimit { rule, dimension, limit, observed, span }` class: expected engineering behavior at a documented gate, classified by the variant and its fields, never by matching failure text. `dimension` says which resource refused — `RelationCauseMembership` for a structural FOLLOW relation past the shared relation-cause budget (an authored run of optional positions behind a mandatory one, refused before any position pair materialises), `MachineNodeId` for a rule-local machine node coordinate past the published `u32` node-id domain, which no authored textual grammar reaches. `limit` is the budget or ceiling that was exceeded, `observed` a *lower bound* on what the rule needed, saturated at `limit + 1` because a gate decides the moment the budget is crossed and never measures the true figure past it, and `span` is the authored rule-name span of the refused rule — the same anchor the unsupported-grammar refusals carry, present for every refusal kind produced today. Graph-shaped input — `ParserPlan::from_grammar` and the byte routes that decode into it — adds the distinct `ParserBuildError::GraphValidation` class, carrying the canonical `Elr1ValidationError` (missing explicit axiom, unresolved nonterminal call, non-normalized topology) with the exact failing node coordinate; a valid-but-non-ELR(1) net still arrives as the ordinary `Conflict` diagnostics. Run against the examples workspace's deliberately ambiguous fixture:

```sh
cargo run --locked -p convergence -- crates/pyglot-lab/grammars/ambiguous-expression.pyglot
```

```text
ELR(1) parser generation: rejected with 1 conflict diagnostic(s)
  shift/reduce: lookahead "PLUS", symbol "PLUS", 1 participant(s)
```

Generated pilot state, transitions, candidates and static lookahead are available through `ParserPlan::inspect` as an ELR-specific snapshot; indices and machine positions are valid only within one inspection and are not persistent identities. Richer source-pilot evidence stays below the public projection.

A rejection's `expected` set is a row admission, not a consumption guarantee. For tooling that must know whether an atom is actually consumable at a boundary — editor completion, repair, or diagnostic cross-checks — the `recognizer` module exposes a consumability probe, `pyglot::recognizer::probe_consumability`, which replays the deployed executor over a consumed prefix plus a candidate, and `pyglot::recognizer::probe_batch_consumability`, which answers every atom of the plan's vocabulary at that prefix from one closed-prefix replay and a per-atom fork; see the [feature guide](FEATURES.md#consumability-probes).

`expected` is the name-only view: the admitted authored terminal spellings at the failing coordinate, in vocabulary order. Genuine end-of-input has no spelling and never appears there. `expected_atoms` is the complete typed set — the same atoms the runtime reports, `Terminal(name)` or an `EndOfInput` control atom, in vocabulary order with end-of-input last when its column is actionable. A grammar that authors a terminal *spelled* `EOF` (or `<eof>`) gets a `Terminal` entry: the two coordinates never share a representation, so a real end-of-input expectation cannot be mistaken for "shift the token named EOF". A coordinate where only genuine end-of-input is actionable reports `[EndOfInput]` where `expected` is empty. Both views are admission, not consumption.

## Deploy without the generator

`ParserPlan::runtime_artifact_bytes` serializes a plan that the `recognizer` module loads and executes. Generator-free deployment is a *feature mode of the same package*: `pyglot` with `default-features = false` compiles that module alone, so neither the authoring frontends nor the generator-only dependencies (`thiserror`, `regex-syntax`, `regex-automata`) appear in a consumer's dependency graph. The exclusion is observable rather than asserted — the [runtime-artifact example](examples/runtime-artifact/README.md) pairs a producer that holds the grammar with the independently built execution-only consumer in [`examples/runtime-artifact-consumer`](examples/runtime-artifact-consumer/README.md), prints the artifact size and per-phase timings, and records the dependency tree together with the tradeoffs of each deployment form; the consumer tokenizes its input either from a pretokenized command-line payload or from a source document, the second route deploying a scanner table as its own versioned artifact: `GlobalScannerPlan::runtime_artifact_bytes` writes it, `pyglot::recognizer::scanner` decodes and walks it, and the two documents are paired by terminal name before a token is read — `pyglot::recognizer::RuntimeLanguage` owns that pairing for a host that wants the one-call text route. Where the build machine may hold the generator but the deployed target may not, put the generation step in a build script: [`examples/runtime-artifact-build`](examples/runtime-artifact-build/README.md) depends on the package twice — `[build-dependencies]` with `features = ["generator"]` for the host, `[dependencies]` with `default-features = false` for the target — and the v2 feature resolver keeps those two edges apart, so `cargo tree -e build` lists the generator crates while `cargo tree -e normal` lists none. That separation is per dependency edge, not per package: a helper crate that enables `generator` in an ordinary dependency unifies it into the target graph, so host-side generation belongs on the build edge and not in a shared helper. Coordinates a deployed runtime reports — error states, candidate nodes, projection edge indices — are plan-local table positions, never source or input positions; mapping one to a human-visible location is the consumer's own, documented step. Deployment forms differ in what they prove: independently distributed bytes give the strongest boundary, `build.rs`/`OUT_DIR` generation separates build dependencies from runtime dependencies, and `include_str!` generation at startup is not a generator-free deployment at all.

## Pipeline

```text
EBNF grammar source ──> parse and resolve ──> recursive machine net
                                                │
                                                v
lexical source ──> LexicalSpec ──> scanner plan   ELR(1) construction
                                       │                │
                                       v                v
                                GlobalScanner ──> TokenSource ──> ParserPlan
                                                                  │
                                                    parse events / semantic fold
```

Scanner and parser generation are separate: a scanner emits parser-terminal identities, and a parser consumes any compatible `TokenSource`. The [architecture guide](ARCHITECTURE.md) describes the current representations, contracts, limitations, and evidence in more detail.

Editable technical illustrations of these boundaries live in [`docs/figures/`](docs/figures/README.md) as tracked Typst sources, with a build/check registry and a per-figure claim inventory; documentation embeds reference the sources, never rendered assets. For the pipeline above, see [`docs/figures/representation/representation-boundaries.typ`](docs/figures/representation/representation-boundaries.typ), which also separates the parse observer from the `ParserPlan::inspect` diagnostic projection.

## Explore the capabilities

Pyglot combines authored grammar structure, generated scanner and parser plans, source-facing observations, reusable artifacts, and executable correctness evidence. The [feature guide](FEATURES.md) walks through these capabilities with concrete grammars, API examples, and links to the implementation and tests; the [architecture guide](ARCHITECTURE.md) records representation boundaries and behavioral contracts; [benchmarks](BENCHMARKS.md) document measured workloads and their limits.

- [pyglot-examples](https://github.com/pyglot-systems/pyglot-examples) — external consumer workspace: [quickstart](https://github.com/pyglot-systems/pyglot-examples/tree/main/crates/quickstart), [grammar lab](https://github.com/pyglot-systems/pyglot-examples/tree/main/crates/pyglot-lab) (`check`, `scan`, `parse`, `search`, `corpus`, recipes and preview-only checked edits), handwritten token source, conflict checker, editor adapters, state-machine DSL, visualizer.
- [pyglot-languages](https://github.com/pyglot-systems/pyglot-languages) — canonical generated language descriptions: JSON with its fixtures, and an expanded Lua 5.4 syntax subset with explicit unsupported cases.
- `core/examples/json-parse.rs` (`printf '{"a":1}' | cargo run --example json-parse`) — the internal handwritten JSON lexer kept as an independent recognition oracle against the generated grammar; it reads the document from stdin, is not a caller-facing scanner API, and prints Rust `Debug` output rather than serialized JSON.

Pyglot aims to provide reusable language infrastructure rather than a closed framework: applications select the representations, processing stages and execution mechanisms they need through public composable interfaces. That is a stated goal, not a claim that every interface a downstream tool needs already exists — when a useful application is awkward to build through the public surface, the response is a small documented interface for the capability actually needed, not exposure of internal execution layouts and not a general extension framework added in advance. See [downstream extensibility and composable capabilities](<ARCHITECTURE.md#downstream-extensibility-and-composable-capabilities>).

## Scientific foundations and implementation

Pyglot implements algorithms in an established transition-network parsing tradition. The papers below explain the scientific foundations and provide useful algorithmic comparisons; Pyglot is an independent Rust implementation, not a formal verification of the cited constructions.

- Luca Breveglieri, Stefano Crespi Reghizzi, and Angelo Morzenti, [“Parsing Methods Streamlined”](https://arxiv.org/abs/1309.7584), arXiv:1309.7584v1 (2013). The paper develops ELR(1), ELL(1), and Earley-style parsing methods over recursive finite-machine representations of EBNF. It is the principal theoretical reference for Pyglot’s graph-native EBNF/ELR design.
- Angelo Borsotti, Luca Breveglieri, Stefano Crespi Reghizzi, and Angelo Morzenti, [“Fast Deterministic Parsers for Transition Networks”](https://doi.org/10.1007/s00236-017-0308-3), *Acta Informatica* 55 (2018), 547–574. This work develops deterministic ELR(1) parsing directly over transition networks and treats convergence conflicts and variable-length reduction handles. Pyglot addresses these concerns in its own pilot construction, runtime origin tracking, and regression tests; that correspondence is not a claim to reproduce the paper’s implementation or performance results.

Published parsing methods and Pyglot-specific engineering are distinct: the references establish algorithmic context, while this repository supplies Rust grammar and lexer frontends, source-aware transformations, validated reusable plans, runtime semantics, diagnostics, examples, and executable comparisons.

## Build this repository

Install Rust with [rustup](https://rustup.rs/). The checked-in [`rust-toolchain.toml`](rust-toolchain.toml) pins the nightly toolchain, with `rustfmt` and `clippy`, that repository formatting policy depends on. From the repository root, `cargo test --workspace` runs the grammar, lexer, scanner, pilot, structural and runtime suites; `cargo fmt --all -- --check` is part of the same gate. Consumer-side commands and the cross-repository compatibility validator live in [pyglot-examples](https://github.com/pyglot-systems/pyglot-examples).

## Maturity

Pyglot is an active experimental system, not a stable production parser-generator package. The grammar and lexer source languages and parts of their APIs remain provisional. The current grammar lowering rejects cases requiring provenance-preserving determinization and structurally nullable repeated operands. Additional implementation boundaries are documented in the [architecture guide](<ARCHITECTURE.md#current-boundaries>).

## License and development

Pyglot is available under either the [MIT License](LICENSE-MIT) or [Apache License, Version 2.0](LICENSE-APACHE), declared in Cargo as `MIT OR Apache-2.0`. See [`CONTRIBUTING.md`](CONTRIBUTING.md) for contribution terms. Third-party dependencies retain their own licenses and notices. Pyglot was founded by Christoph Schmidpeter.

Copyright (c) 2026 Christoph Schmidpeter
