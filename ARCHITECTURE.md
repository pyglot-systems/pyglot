# Architecture and implementation contracts

This guide describes the current Pyglot implementation. The crate’s Rust documentation remains the source of detail for individual APIs; this document connects the principal layers and records the semantic distinctions that are important when changing them.

## End-to-end structure

Pyglot has two authored inputs and a shared token boundary:

```text
Grammar source
  -> source-faithful parse and name resolution
  -> direct EBNF lowering to a recursive machine net
  -> deterministic ELR(1) pilot construction and conflict validation
  -> immutable compiled ParserPlan

Lexer source or LexicalSpec
  -> source/semantic validation
  -> combined regular-language recognizer
  -> globally validated scanner plan
  -> scanner over one UTF-8 input buffer

GlobalScanner or another TokenSource -> ParserPlan -> derivation events -> application values
```

Parser construction does not own tokenization policy. The scanner emits parser-terminal identities and source spans; the parser consumes a `TokenSource`. This lets callers combine a generated scanner with a generated parser while keeping each plan reusable and independently validated. The public facade and its ownership contract are in [`core/src/parser.rs`](core/src/parser.rs); the lexical source language begins in [`core/src/lexer_source/mod.rs`](core/src/lexer_source/mod.rs).

## Grammar representation and parser construction

### Source and lowering

The grammar frontend accepts declarations for one axiom, optional named terminals, and rules whose expressions use references, quoted terminal literals, grouping, alternation, concatenation, optional (`?`), zero-or-more (`*`), and one-or-more (`+`). It resolves references before lowering and retains source occurrence identity and half-open UTF-8 byte spans through source-facing diagnostics.

Lowering builds recursive per-rule finite machines directly from the authored EBNF structure; it does not expand repetitions and alternatives into user-visible helper productions. The source grammar and resulting machine-net graph are distinct layers: source rule names and occurrences support author-facing errors, while graph nodes and transitions are the parser’s canonical control input. The source language’s precise grammar and exclusions are documented in [`core/src/grammar_source/mod.rs`](core/src/grammar_source/mod.rs).

The current deterministic lowering is deliberately bounded. It reports a capability error when source-faithful lowering would require unsupported provenance-preserving determinization, and it rejects a structurally nullable operand of `*` or `+` because zero-consumption iteration multiplicity is not represented by this lowering. These are explicit unsupported-input outcomes, not proofs that the authored grammar is invalid or ambiguous.

### ELR(1) pilot and runtime

`ParserPlan::build` performs source parsing/resolution, lowering, ELR(1) construction, and compilation. A successful plan owns a matched grammar and executable artifact, so callers cannot pair a pilot generated for a different grammar through this facade. The current generated-parser facade selects the compiled direct ELR(1) path. ELR(0) components and lower-level parser/reference implementations also exist in the crate, but are not alternate modes selected by `ParserPlan::build`.

Canonical ELR(1) control states are identified by the complete normalized assignment of grammar-node candidates to nonempty lookahead sets. Kernel-like node sets with different lookahead remain distinct. Construction reports the three conflict classes separately:

- **Shift/reduce:** a final candidate and a terminal transition compete for the current lookahead.
- **Reduce/reduce:** distinct final candidates are simultaneously eligible.
- **Convergence:** distinct source candidates shift the same symbol to the same target and have overlapping source lookahead.

The parser builder classifies conflicts; a conflict is not itself a proof of source ambiguity. The high-level parse and conflict APIs remain source-facing. The separate opt-in [`ParserPlan::inspect`](core/src/parser.rs) diagnostic projection exposes a deliberately bounded view of the generated canonical pilot for visual tooling; it is ELR-specific, not a generic parser model. See [`core/src/pilot/elr1/pilot.rs`](core/src/pilot/elr1/pilot.rs) and the [ELR(1) module contract](core/src/pilot/elr1/mod.rs).

A pilot candidate groups control context; it does not erase runtime path identity. The runtime retains each active candidate’s origin and origin-specific lookahead `rho`. For a grouped pilot candidate with lookahead `pi`, each runtime `rho` is a subset of `pi`; candidates from different physical origins must not be merged solely because they reach the same graph node. Origin and stack position are needed to restore callers and reduce variable-length handles through recursive or convergent paths. This distinction is implemented in [`core/src/pilot/elr1/driver.rs`](core/src/pilot/elr1/driver.rs) and exercised by convergence, restoration, and recursive-handle tests.

End-of-input is parser control, not an authored terminal or transition label. A successful parse completes the axiom at genuine EOF; a token source’s lexical failure is distinct from EOF and must never be converted into acceptance. Parser failures retain a category and, when the token source provides locations, a half-open target-input span. `parse_observed` reports derivation-level terminal reads and reductions, not backend control steps; semantic consumers can fold these events into values or syntax structures.

### Optional authored roles

The grammar source accepts `@name` immediately before one atomic reference or quoted literal; a following postfix (`?`, `*`, `+`) applies to that atom. Role names are unique within one owner rule. The label span and target-occurrence span are separate grammar-source UTF-8 byte ranges, and role names neither resolve as grammar references nor change parser positions. The grammar frontend has no editor-classification API; editors must classify this syntax independently.

`ParserPlan::build_with_roles` is a distinct opt-in construction path. It returns a `ParserPlanWithRoles` that owns both the executable parser and descriptors/program compiled from the exact validated source snapshot and its lowering. Canonical grammar bytes do not serialize role labels; callers cannot attach metadata from an unrelated plan through the structural or role-aware-fold constructors. Ordinary `ParserPlan::build` retains no role descriptors and performs no role projection work.

Projection is a child-kind interpretation, not a recognition action. Each owner’s lowered source-position net is paired with the ordered immediate child kinds of a completed reduction. The bounded product of source state and child offset computes forward reachability and backward reachability to accepting endpoints; an edge contributes only when it lies on a complete accepting path. A child binding is published only if every accepting path agrees on its role membership. The net consumes immediate child kinds exactly; nullable callee invocations remain one child even when that child has no descendants or text span. Syntactic cardinalities describe the authored RHS locally (`?` gives a zero lower bound, repetition may be unbounded); they do not recurse into a callee’s terminal language.

Supported versus defensive projection is stated separately, because a defensive branch is a fail-closed guard and not a capability claim. The supported path is a plan built by `ParserPlan::build_with_roles` from a lowering the frontend already accepts: every accepted reduction replays through its owner’s net, and conflicting role membership would be source-position ambiguity that lowering rejects before parser generation. The remaining `Unavailable` exits of the replay — no accepting path for the observed handle, a state or transition mapping outside the compiled program, and the one-million-product-cell proof bound — are defensive: they keep replay total over a program that only this repository’s compiler builds today, they are exercised by unit evidence rather than by any authored grammar, and none of them is a supported way to obtain unavailable evidence. Adding one of them as a supported capability requires a lowering that produces the corresponding program, not just a reachable branch.

The existing source lowering rejects grammars that require unsupported provenance-preserving determinization, before either ordinary or role-aware parser construction. In particular, `S = A? @target A` and the unannotated `S = A? A` currently share the same `RequiresDeterminization` capability boundary; role support does not widen recognition. Accepted deterministic/static cases, including optional `STEP` branches that shift the child index of later same-kind expressions, are projected through the full handle rather than fixed indices.

The structural layer remains independently opt-in: `StructuralPlan::new` is role-agnostic, while `StructuralPlan::with_authored_roles` attaches the wrapper’s exact schema. A role field is `Present` for one child, `Many` for repeated values, `Absent` only when an accepting projection proves an optional field has no binding, and `Unavailable` when no evidence can be published: the owner declares no such field, or the plan carries no authored projection at all. Those two are the reachable outcomes; an owner whose replay failed publishes `Unavailable` too, which is the defensive case above and not a state any accepted parse of a supported lowering produces. Role-qualified query children such as `(Range end: (Expression) @last)` resolve against that authored owner schema and never bind a same-kind sibling the role does not bind. Field qualification filters which ordered-subsequence positions a child pattern may occupy; it does not select outside the subsequence, so the embeddings of a pattern are the same distinct, increasing positions an unqualified pattern of the same shape would enumerate, restricted to role-bound positions. This is Pyglot-specific syntax, not a Tree-sitter compatibility claim. Query result and search-work limits still apply. The separate `RoleAwareSemanticFold` consumes source events and child-index bindings without a universal tree or a `Clone` bound on semantic values; the existing direct `SemanticFold` remains independent.

### Reusable artifacts

A `ParserPlan` keeps the canonical grammar together with its generated execution state. Canonical-grammar export is portable grammar content; import regenerates and validates parser state locally. The versioned parser-plan envelope records grammar and build identity evidence, then also regenerates backend state when imported. The envelope is not a serialization promise for private dispatch-table layout. `ParserPlan::inspect` returns a detached, on-demand diagnostic snapshot of canonical pilot states, transitions, and candidate-indexed static lookahead; its numeric coordinates are local to that snapshot and are neither persistent nor stable across builds. It excludes runtime `rho`, origin/restoration state, proof/source-occurrence provenance, and per-input action traces. The view is not serialized by the parser-plan envelope. This separation lets backend representations evolve without making diagnostic coordinates part of the authored grammar contract.

## Lexical specification and scanner

A `LexicalSpec` distinguishes scanner-rule identity from parser-terminal identity: several lexical rules may emit the same terminal, and parser control depends on the terminal rather than which rule matched. Named reusable lexical definitions are not scanner competitors. See [`core/src/lex/spec.rs`](core/src/lex/spec.rs).

The recognizer compiles the consuming rule languages into a combined, anchored multi-pattern automaton. At every input offset, recognition first finds the furthest endpoint among participating rules and preserves the complete set of rules accepting at that endpoint. Only then does scanner policy arbitrate:

1. **Maximal munch** selects the longest accepted byte prefix.
2. **Explicit dominance** removes rules directly dominated within that equal-endpoint candidate set.
3. A valid global scanner plan guarantees exactly one remaining rule for every reachable observable candidate set.

Dominance is directed, non-transitive, and independent of declaration order. Static validation rejects unresolved competition and can return a shortest source-attributed witness. Filtering rules after a global longest match would be incorrect when a non-participating rule accepts farther than participating rules; participation therefore belongs in recognition. See [`core/src/lex/recognizer.rs`](core/src/lex/recognizer.rs) and [`core/src/lex/plan.rs`](core/src/lex/plan.rs).

The runtime scanner operates over UTF-8 `&str` and reports byte-accurate half-open spans. Its `peek` is transactional: lookahead does not commit the cursor, including when it crosses skip rules; `bump` commits the emitted token. Genuine EOF and a no-match lexical failure remain distinct. The generic scanner carries token identity, spans, and source evidence, not language-specific decoded values; downstream semantic layers derive values from the source and spans. See [`core/src/lex/scanner.rs`](core/src/lex/scanner.rs).

## Examples and semantic composition

The runnable [`json-parse` example](core/examples/json-parse.rs) calls the public `pyglot::json::parse` whole-text/value API. That API uses the checked-in [JSON grammar](core/tests/fixtures/json/json.pyglot), an internal handwritten JSON lexer, the generated ELR(1) parser, and reduction events. The JSON value model intentionally retains exact number lexemes, quoted string spellings, decoded UTF-16 code units (including escaped lone surrogates), object-member order, and duplicate names; see [`core/src/json.rs`](core/src/json.rs). The handwritten `JsonLexer` remains an independent internal reference for generated-scanner differential evidence; it is not exposed as a caller-facing scanner API. For authored JSON lexer and grammar descriptions driving the generated scanner and parser together, see the [Pyglot examples repository](https://github.com/pyglot-systems/pyglot-examples) (the walkthrough is under `editors/neovim/README.md`).

The grammar and lexer source frontends also have focused tests and fixtures; their checked-in source-language contracts, rather than the JSON example alone, define the supported input surface.

## Correctness and testing

Run the repository’s full suite with:

```sh
cargo test --workspace
```

The suite combines unit and integration regressions, property-oriented checks, generated-versus-handwritten scanner comparisons, ELR(1)-versus-independent-LR(1) recognition comparisons, bounded-language checks, and shared JSON acceptance cases compared with `serde_json`. The separate public examples workspace also runs authored JSON lexer/grammar files through the generated scanner and parser and differentially checks acceptance against the public handwritten-backed `pyglot::json::parse` value API. These references are independent implementations, not an external parser generator. Their scopes differ: bounded recognition explores only configured grammar/input limits; the JSON acceptance differentials do not establish equal error categories, token spans, or lossless value semantics.

Tests provide replayable evidence for their fixtures and domains, not a proof of general parser correctness or conformance to every theorem in the cited literature. When changing identity, lookahead, or runtime restoration behavior, retain the full origin/`rho` differential and lifecycle coverage rather than checking only accepted-language equality.

Reproducible benchmark commands and what each measurement includes are in [`BENCHMARKS.md`](BENCHMARKS.md). Benchmark results are workload-, toolchain-, and host-specific; the parser-backend target is built with the diagnostic `backend-bench` feature.

## Current boundaries

- Grammar and lexer source syntax, and parts of their public APIs, are experimental and may change.
- Source grammar lowering rejects unsupported provenance-sensitive determinization and structurally nullable repeated operands.
- Regex support is the bounded consuming subset accepted by the current recognizer and native-expression frontend; it is not a promise of compatibility with every regex dialect or convenience feature.
- The project is not presented as a production-ready, stable parser-generator ecosystem or as a general performance improvement over other parser architectures.
