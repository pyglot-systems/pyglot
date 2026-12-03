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

## Downstream extensibility and composable capabilities

A fundamental design goal of Pyglot is to enable downstream innovation without requiring changes to the core library. This section states what that goal implies for the architecture, which representations are independently consumable today, and what remains deliberately internal. It is a goal, not a claim that every interface a downstream tool needs already exists; where that is not yet true the gap is recorded below and in [current boundaries](#current-boundaries).

The goal has several architectural consequences:

- Expose reusable language representations through well-defined public interfaces, rather than only exposing complete processing pipelines.
- Separate language definition, analysis, parser construction, execution, structural observation, and application semantics wherever their responsibilities permit independent use.
- Allow consumers to introduce their own representations, token sources, analyses, transformations, and semantic processing.
- Prefer small, composable capabilities over mandatory frameworks.
- Keep optional processing costs out of execution paths that do not require them.
- Extend the core when a genuinely missing reusable primitive is identified, rather than incorporating every downstream application into the library.

### Independently consumable today

The public crate surface is module-oriented and every layer below can be used without the layers above it: an externally supplied token source, the [`graph`](core/src/graph/mod.rs) machine-net representation with its own [`BasicGrammar`](core/src/graph/grammar.rs) read and codec API (`node_keys`, `node_of_ids`, `start_node_key_of_rule`, `symbol_of_rule`, per-node outgoing edges, `to_bytes`/`from_bytes`, `content_fingerprint`), a [scanner plan](core/src/lex/plan.rs) usable on its own, an immutable [`ParserPlan`](core/src/parser.rs) with `parse`, `parse_observed`, `inspect`, and canonical-grammar export and import, a prepared [`StructuralPlan` and `StructuralDocument`](core/src/structural.rs) with compiled bounded queries, and a [`source_map`](core/src/source_map.rs) conversion for editor and protocol boundaries that leaves core spans as half-open UTF-8 byte offsets. Downstream code composes any subset: an editor or generator can consume grammar structure and token identities without ever constructing values, while an evaluator can consume reduction observations without queries or structural trees. For an authored grammar that structure is reachable today only by building a `ParserPlan` and decoding `canonical_grammar_bytes`, as described under [Downstream extensibility and composable capabilities](#downstream-extensibility-and-composable-capabilities).

The existing scanner/parser boundary is the established example of this approach. A parser consumes compatible terminal identities from a `TokenSource`, rather than requiring a particular scanner implementation. Source-facing reduction observations allow an application to construct its own values without requiring a universal syntax tree, and application semantics — dimensions, units, kinds, domain models — stay in the application. The [standalone examples workspace](https://github.com/pyglot-systems/pyglot-examples) exercises these interfaces from outside the core library, which is what makes it architectural evidence rather than internal test code.

### Selective cost and boundary choices

Independently usable does not mean always paid for. Ordinary recognition builds no optional projection or observation tables; inspection is requested explicitly; prepared plans are reused across inputs; and structural and query work runs under declared budgets. An independently useful representation likewise need not imply an independently materialized data structure: a read-only view, iterator, or checked projection can be sufficient, and a public contract should express meaningful identities, semantics, and validity guarantees rather than freeze internal execution layouts. Public therefore does not mean that every internal type, field, or transition layout is exposed: the compiled artifact type behind a plan is crate-internal and only its opaque envelope bytes cross the boundary, the oracle comparison implementations are not public, and no plugin or extension-registry mechanism exists because none has been shown necessary.

Capabilities that only consume public interfaces belong downstream. Sample synthesis, coverage-directed generation, grammar-aware shrinking, typed interface generation, formatters, editor and language-server services, and all domain semantics are downstream responsibilities until a demonstrated gap identifies a missing core primitive. Three separate decisions are involved and are made separately: the *architectural* dependency boundary (lower layers must not depend on downstream applications, and a capability should be invocable without unrelated preparation), the *crate* boundary (a module boundary is often sufficient until independent compilation, testing, consumption, or cost isolation justifies a crate), and the *repository* boundary (separate repositories require different ownership, maturity, releases, or dependency needs). Architectural separation alone does not justify repository proliferation.

### Downstream friction as evidence

Downstream tools are valuable architectural evidence: when a useful application cannot be implemented conveniently through public interfaces, the investigation is whether a representation, operation, or composition boundary is missing. One such case is known and deliberately left open rather than worked around. A consumer that needs only the *language definition* — to synthesize sample inputs, walk rule structure, or analyze coverage — can currently obtain the machine-net graph only by building a complete `ParserPlan`, which also constructs the pilot, and then decoding `canonical_grammar_bytes`; grammar resolution and lowering are crate-private, so there is no way to analyze an authored grammar whose pilot construction is rejected. A consumer should not have to build an executable parser merely to perform an analysis that only needs the language definition, and decoding a serialized artifact to reach a stable representation is a workaround, not the intended boundary. The candidate remedy is a small immutable resolved-grammar view that keeps source errors, unsupported lowering, and construction conflicts distinct; no public name, shape, or commitment exists yet, and none should be inferred from this section.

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
- Downstream extensibility is a design goal rather than a completed property. Grammar resolution and lowering are not yet public, so an analysis that needs only the language definition currently has to build a full parser plan and decode its canonical grammar bytes; that gap is described in [downstream extensibility and composable capabilities](#downstream-extensibility-and-composable-capabilities) and is not a supported public boundary.
- The project is not presented as a production-ready, stable parser-generator ecosystem or as a general performance improvement over other parser architectures.
