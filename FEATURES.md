# Pyglot features

Pyglot turns authored lexical and grammar descriptions into reusable language-processing plans. This guide gives an implementation-oriented tour; [the architecture guide](ARCHITECTURE.md) is the authoritative place for representation and lifecycle contracts, and the Rust API docs describe individual types.

## Native EBNF and source correspondence

A grammar can express alternatives, sequences, groups, optional terms and repetition directly:

```text
axiom List
terminal ITEM
terminal COMMA
List = ITEM (COMMA ITEM)*
```

The authored right-hand side is resolved and lowered into a recursive per-rule machine network. The repeated suffix becomes a loop in that network; Pyglot does not turn it into user-visible helper productions such as `Tail = COMMA ITEM Tail | epsilon`. The parser operates over network candidates and recursive call/return structure. The network is derived control, not a lossless replacement for the authored grammar.

The grammar frontend assigns snapshot-local identities and UTF-8 byte spans to expression occurrences. Equal spellings at two positions remain distinct. Supported lowering carries occurrence-correlated positions, transitions and explanation causes into its source-aware machine-net construction. These identities are meaningful only in their grammar snapshot; they are not persistent parser-state IDs. Source-facing diagnostics can refer back to grammar locations. The runtime's public `SourceParseEvent` projection is coarser: it reports terminal reads and authored component reductions with child arity, not every EBNF alternative, group, repetition, or occurrence followed by the runtime. In particular, component names and child positions are not a substitute for complete occurrence-level runtime provenance.

Grammar-source spans and target-input spans belong to different coordinate domains. Grammar parse/resolution/lowering diagnostics use grammar-source UTF-8 byte ranges. Scanner tokens and parse failures use optional half-open target-input byte spans supplied by the token source. Missing locations remain missing. The detailed transformation and identity contracts are in [grammar representation and parser construction](ARCHITECTURE.md#grammar-representation-and-parser-construction), [grammar source frontend](core/src/grammar_source/mod.rs), and its [lowering and provenance tests](core/src/grammar_source/tests/publish.rs).

## Generated lexical scanners

A scanner can be authored with the programmatic `LexicalSpec` builder or the separate lexer-source language. A short lexer-source example:

```text
IF = "if"
IDENT = /[A-Za-z_][A-Za-z0-9_]*/
IF > IDENT
WS = /[ \t\r\n]+/ -> skip
```

`IF` and `IDENT` are scanner-rule names; their emitted parser-terminal names may be separately assigned. The scanner combines consuming regular-language patterns, chooses the longest accepted input prefix, then applies explicit directed dominance only to rules tying at that endpoint. Thus `if` selects `IF` under the declaration above, while `if_else` selects the longer `IDENT` match. Rule declaration order is not priority. A global plan validates that each observable endpoint has one winner before scanning; unresolved competition is diagnosed and may include a shortest witness.

`GlobalScanner::peek` is transactional across skipped trivia and does not commit the cursor; `bump` commits the selected token. UTF-8 source spans are byte-accurate. Scanner errors are distinct from end-of-input. See [scanner policy and runtime](ARCHITECTURE.md#lexical-specification-and-scanner), the [lexer-source contract](core/src/lexer_source/mod.rs), and [lexical-plan API](core/src/lex/plan.rs).

## Deterministic parser generation and inspection

`ParserPlan::build` resolves authored grammar, performs supported native-EBNF lowering and constructs the canonical ELR(1) parser. Candidate-specific lookahead is part of control-state identity: the same underlying grammar positions with different lookahead are not conflated. The runtime tracks active origin and lookahead information needed to restore recursive callers and variable-length reduction handles.

Generation distinguishes shift/reduce, reduce/reduce and convergence conflicts. A reported construction conflict is evidence of competing control actions in this construction, not by itself a proof that the source language is ambiguous. `ParserPlan::inspect()` produces an on-demand, detached diagnostic snapshot of states, transitions, candidates and lookahead for visual tooling. Its machine coordinates are snapshot-local; this static inspection is not a trace of a particular parse or a complete authored-occurrence tree. See the [ELR(1) construction contract](ARCHITECTURE.md#elr1-pilot-and-runtime).

## Reusable plans, artifacts and composition

Build a parser once and reuse it across independent inputs:

```rust
use pyglot::parser::ParserPlan;
use pyglot::lex::{GlobalScanner, GlobalScannerPlan, LexicalSpec};

let grammar = "axiom Word\nterminal WORD\nWord = WORD";
let parser = ParserPlan::build(grammar)?;
let mut spec = LexicalSpec::builder();
spec.emit_regex(r"[A-Za-z]+", "WORD");
let lexical = GlobalScannerPlan::build_default(&spec.build())?;
for input in ["hello", "world"] {
    let mut scanner = GlobalScanner::new(input, &lexical);
    parser.parse(&mut scanner)?;
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

Scanner and parser plans are generated and validated independently. A generated scanner can feed a generated parser; a handwritten scanner can implement the public `TokenSource` boundary and feed a generated parser; or a generated scanner can feed an application-owned token consumer. Parser plans bind their executable artifact to the matching grammar. Canonical grammar export preserves portable grammar content. The versioned parser-plan envelope is not a serialized executable dispatch-table promise: import regenerates and validates parser state locally.

## Semantic observations and values

`ParserPlan::parse_observed` exposes an observational side channel over the actual derivation. A small input such as `hello` produces the terminal read `WORD` and a reduction for component `Word` over one child, followed by acceptance. Applications decide what those events mean: a fold may build a number, JSON value, AST, source index, or other domain value. Recognition and semantic policy remain separate.

The built-in JSON example demonstrates the whole-text path: authored JSON grammar, parsing, and a semantic fold that preserves exact number lexemes, string spellings and decoded UTF-16 code units, object order, and duplicate keys. Run it with:

```sh
printf '{"project":"Pyglot","valid":true}' | cargo run -p pyglot --example json-parse
```

The [example source](core/examples/json-parse.rs), [JSON API](core/src/json.rs), and [source-observation tests](core/tests/parser_source_observation.rs) show the executable path.

## Structural views and queries

The `pyglot::structural` module can fold accepted parser observations into a source-bound component view and match a small S-expression query with named captures. Structural work is opt-in: ordinary recognition through the same `ParserPlan` allocates no tree or schema, and an explicit `StructuralPlan` prepares the component/terminal schema once for reuse across documents. For example, an object-member query can retain each key/value capture pair independently, including duplicate keys. Captured node spans resolve against the exact `StructuralDocument` source snapshot; missing or invalid ranges are not turned into text.

Query execution separates its limits: a completed-match cap (intermediate embeddings pruned by an enclosing pattern do not consume it), a memoized feasibility preflight that rejects impossible child subsequences before enumeration, and an explicit search-work budget so pathological patterns fail fast instead of running unboundedly. A compiled query is bound to the exact schema that prepared it and rejects trees from a different plan.

Optional named roles are caller-declared contracts over checked immediate-child positions (`StructuralPlan::with_roles`), resolved through `StructuralNodeView::field` with distinct `Present`, `Absent`, and `Unavailable` outcomes: a declared position whose observed child contradicts the target kind fails closed as `Unavailable` rather than reporting absence.

The current view intentionally reflects what `SourceParseEvent` exposes: terminal/component kinds, immediate ordered children and spans established by supplied terminal locations. It does not invent an AST, retain trivia as nodes, infer grammar fields, or claim exact authored occurrence identity in the runtime — role positions are declared and validated, never reconstructed from collapsed reductions. The initial query syntax matches nested node kinds against ordered immediate-child subsequences (`terminal:NAME` and `component:NAME` can disambiguate equal spellings), supports grouped captures and distinct embeddings. Descendant operators, wildcard semantics and semantic predicates are not implied. Named node kinds are checked against the compiled grammar's component/terminal catalog (`validate_query` can do this before reading inputs). See [`core/src/structural.rs`](core/src/structural.rs) and [structural query executable tests](core/tests/structural_queries.rs); the `structural_paths` and `structural_allocations` benches separate generation, runtime, allocation and retained-storage costs per capability path.

The [Pyglot examples repository](https://github.com/pyglot-systems/pyglot-examples) contains downstream language tools and runnable demonstrations, including the generic `pyglot-lab search` consumer that reuses one prepared plan and query across inputs. Source transformations should be described here as their implementation and consumer evidence become available; grammar matches alone do not establish name binding or transformation safety.

## Correctness evidence

The test suite includes generated-versus-independent scanner checks, ELR(1)-versus-independent-LR(1) comparisons, bounded language checks, property-oriented regressions, JSON comparisons against `serde_json`, and real source/lexer fixtures. These tests are scoped executable evidence, not proofs of universal correctness or language equivalence. Run `cargo test --workspace`; benchmark commands and measurement boundaries are documented in [BENCHMARKS.md](BENCHMARKS.md).
