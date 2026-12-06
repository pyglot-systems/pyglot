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

Supported versus defensive projection is stated separately, because a defensive branch is a fail-closed guard and not a capability claim. The supported path is a plan built by `ParserPlan::build_with_roles` from a lowering the frontend already accepts: every accepted reduction replays through its owner’s net, and conflicting role membership would be source-position ambiguity that lowering rejects before parser generation. The remaining `Unavailable` exits of the replay — no accepting path for the observed handle, a state or transition mapping outside the compiled program — are defensive: they keep replay total over a program that only this repository’s compiler builds today, they are exercised by unit evidence rather than by any authored grammar, and none of them is a supported way to obtain unavailable evidence. Adding one of them as a supported capability requires a lowering that produces the corresponding program, not just a reachable branch. The one-million-product-cell bound is not one of them. Its reachable cost is `(immediate children of the handle + 1) × owner program states`: both factors come from the authored production and neither is bounded by the compiler, because one authored role lowers to roughly one program state and binds at least one child. A supported deterministic grammar therefore reaches the bound with no malformed input and no parser change — measured by a test that is not ignored: ninety six authored roles with one hundred ninety two repetitions, a grammar of 2,190 bytes, parses in 6.03 seconds and the role-qualified query reports the withheld projection in 41.5 milliseconds (core/tests/role_evidence_unavailable.rs, `exceeding_the_cell_bound_fails_a_role_query_instead_of_reporting_no_match`). An earlier sweep reported 768 authored roles at 591,361 cells and 1,024 at 1,050,625 cells, but that sweep was a measurement probe and has been deleted, so those two figures are no longer reproducible from this tree. Exceeding the bound does not affect parsing: the handle is still accepted and its child order is intact, only the role projection is withheld.

The projection is stored per node rather than in a side table, so its cost is paid by every structural tree a plan builds, including trees for grammars whose authored roles a caller never queries. `StructuralNode` is 72 bytes, and a test in `core/tests/authored_roles.rs` pins that size, so the figure moves together with the layout instead of drifting from it. Measured once, from a temporary target that is no longer in this tree, an 8,200 byte repetition input produced 8,193 nodes, 590 kilobytes of node storage and 68.6 milliseconds of parse time; those three figures are observations rather than reproducible claims, and the reproduction was not kept. The three projection fields carry roughly 17 bytes of payload per node, which bounds any saving a side table could offer at about a quarter of node storage; the exact saving is not measured because it depends on how the remaining fields pad once the projection fields leave the node, and that is only knowable by building the alternative layout. Tree-owned optional role storage is therefore left unbuilt: the measured upper bound does not currently justify a second representation of the same facts, and ordinary recognition stays independent of whether any authored role is ever queried. A caller must therefore treat unavailable evidence as an answer it did not get: the field API reports `FieldOutcome::Unavailable` for that handle, never `Absent`, and a role-qualified query fails with `QueryFailureCause::RoleEvidenceUnavailable` rather than returning zero matches, because a non-match here is a false negative a consumer would read as proof the pattern is absent.

A deterministic replay was considered as a replacement for the bounded product and rejected with evidence. The projection program is not deterministic by construction: a program row is a list per child kind with no conflict guard (`core/src/grammar_source/roles.rs:175-189`, whose comment states that same-kind outgoing edges are kept distinct), and the projector documents the shape where an optional same-kind prefix is followed by a required occurrence. Lowering rejects components carrying more than one edge per state and position symbol (`core/src/grammar_source/lowering.rs:133-163`), but program rows are keyed by child kind, so the mapping between the two keyings is what would have to be proved, and it is not proved anywhere in this tree. The product also does more than choose a next state: it restricts to co-reachable accepting paths, reports unavailable rather than absent when no complete path exists, requires every accepting path to agree on role membership, and carries the authored occurrence that resolves a binding to a role. A replay following one edge per observed child reproduces none of those decisions, and where the edge it chose is not co-reachable it can also report a child position that is wrong. The product and the cell bound therefore remain authoritative, and a future fast path must first establish at construction that each program row holds at most one transition per child kind, including where two position symbols collapse into one child kind.

The existing source lowering rejects grammars that require unsupported provenance-preserving determinization, before either ordinary or role-aware parser construction. In particular, `S = A? @target A` and the unannotated `S = A? A` currently share the same `RequiresDeterminization` capability boundary; role support does not widen recognition. Accepted deterministic/static cases, including optional `STEP` branches that shift the child index of later same-kind expressions, are projected through the full handle rather than fixed indices.

The structural layer remains independently opt-in: `StructuralPlan::new` is role-agnostic, while `StructuralPlan::with_authored_roles` attaches the wrapper’s exact schema. A role field is `Present` for one child, `Many` for repeated values, `Absent` only when an accepting projection proves an optional field has no binding, and `Unavailable` when no evidence can be published: the owner declares no such field, or the plan carries no authored projection at all. An owner whose replay failed publishes `Unavailable` too, and since the product-cell bound above is reachable on large valid input for supported productions, that is a supported outcome and not a defensive curiosity. `Absent` remains reserved for a projection that proves an optional field has no binding, so a consumer can tell a proven empty field from missing evidence. Role-qualified query children such as `(Range end: (Expression) @last)` resolve against that authored owner schema and never bind a same-kind sibling the role does not bind. Field qualification filters which ordered-subsequence positions a child pattern may occupy; it does not select outside the subsequence, so the embeddings of a pattern are the same distinct, increasing positions an unqualified pattern of the same shape would enumerate, restricted to role-bound positions. This is Pyglot-specific syntax, not a Tree-sitter compatibility claim. Query result and search-work limits still apply. The separate `RoleAwareSemanticFold` consumes source events and child-index bindings without a universal tree or a `Clone` bound on semantic values; the existing direct `SemanticFold` remains independent.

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

### Contextual scanning and acquisition boundaries

The contextual-scanning work has six separate layers. The first is literature motivation; the next two describe the public implementation; parser-integrated acquisition and scanner adequacy remain future research work. These boundaries are intentional.

#### 1. Literature principle adopted

Context-aware scanning (CAS) provides the general idea that lexical choice can depend on syntactic context in a composed language, rather than forcing one globally viable token at each character offset. Pyglot adopts this as a design motivation, not as a claim to reimplement a published scanner algorithm: see Eric R. Van Wyk and August C. Schwerdfeger, [“Context-aware scanning for parsing extensible languages”](https://doi.org/10.1145/1289971.1289983), *Proceedings of the 6th International Conference on Generative Programming and Component Engineering* (GPCE ’07), pp. 63–72 (2007), and August C. Schwerdfeger, [*Context-aware scanning and determinism-preserving grammar composition, in theory and practice*](https://doi.org/10.24926/2010.95605), Ph.D. dissertation, University of Minnesota (2010).

Joel E. Denny’s [*PSLR(1): Pseudo-Scannerless Minimal LR(1) for the Deterministic Parsing of Composite Languages*](https://open.clemson.edu/all_dissertations/519/), Ph.D. dissertation, Clemson University (May 2010), gives a parser-integrated treatment. Chapter 2, Figure 2.3(a–c), contrasts `>>` closing nested template argument lists with `>>` as a right-shift operator. The public evidence trail is the dissertation and the executable scanner-only regression in [`core/tests/lexical_context_reference.rs`](core/tests/lexical_context_reference.rs). That test supplies explicit lexical contexts; it does not implement Denny’s grammar or parser.

#### 2. Pyglot’s explicit-context semantics (implemented)

[`LexicalSpec`](core/src/lex/spec.rs) assigns stable-within-the-spec `LexicalRuleId`s independently from emitted terminal names. Each `Disposition::Emit` maps a selected rule to a `TerminalSymbol`; two rules may emit the same terminal while their rule identities and spans remain observable. A [`ContextualScannerPlan`](core/src/lex/contextual.rs) admits a finite list of canonical rule-ID sets. Sets are sorted and deduplicated, each handle is bound to the plan that created it, a legal empty emitting set differs from an invalid rule reference, and every skip rule participates in every context.

At each cursor and admitted context, recognition finds the greatest positive byte extent accepted by a participating rule, then arbitrates exactly the rules accepting at that extent. Direct dominance removes only candidates named by an edge; it is non-transitive, and declaration order is not priority. Length wins before dominance: an inactive longer rule cannot suppress a shorter active match, while an active longer match still wins. A context is accepted only when every reachable exact-end candidate set has one undominated rule. Otherwise plan construction returns a typed [`ContextualPlanError::Conflict`](core/src/lex/contextual.rs) with candidate provenance and dominance evidence. Conflicts are ordered by shortest byte length, then lexicographic witness bytes, then canonical context ID. EOF and lexical failure are distinct. These semantics are implemented by the shared [`RecognizerPlan`](core/src/lex/recognizer.rs), contextual validation, and direct `undominated` arbitration in [`core/src/lex/plan.rs](core/src/lex/plan.rs)`.

#### 3. Independently usable scanner infrastructure (implemented; scanner-only)

The caller supplies an admitted [`ContextHandle`](core/src/lex/contextual.rs) to [`ContextualScanner`](core/src/lex/contextual_scanner.rs); the scanner has no current parser state and does not infer a context. `request(context, cursor)` and `peek(context)` are pure lookahead. They return a token proposal, EOF, or lexical failure; speculative skips stay local, and a failure after skips does not advance the committed cursor. Requests have no offset-only cache, so changing contexts at the same offset performs fresh recognition.

An opaque [`TokenProposal`](core/src/lex/contextual_scanner.rs) retains the selected rule, terminal identity, exact UTF-8 byte span, context, scanner/plan identity, and origin/requested cursor. Commit requires that origin cursor to equal the scanner’s current committed offset, rejects foreign or stale proposals, and advances from the saved endpoint without rescanning under another context. The API does **not** implement `TokenSource`, parser-state acquisition, stack viability, or lookahead retention across parser reductions. It remains an independently usable lexical component and does not make contextual scanning the default.

Executable public-API evidence is in [`core/tests/lexical_context_plan.rs`](core/tests/lexical_context_plan.rs), [`core/tests/lexical_context_scan.rs`](core/tests/lexical_context_scan.rs), and [`core/tests/lexical_context_reference.rs`](core/tests/lexical_context_reference.rs). These include deterministic keyword/identifier contexts, an active `a` match while a longer `ab` rule is inactive, the overlapping `A`/`AB`/`B` extent change, and the scanner-only `>`/`>>` case transcribed from Denny’s Figure 2.3. The reference test compares a whole-prefix selector with scanner requests over bounded Unicode-safe inputs, every character-boundary cursor, and every subset in a small specification.

#### 4. Direct-ELR parser-integrated acquisition (planned; not implemented)

Parser-integrated context acquisition is a planned separate milestone; it is not present in the public parser or `TokenSource` path. In particular, this scanner does not convert an ELR state into a context handle. The planned acquisition contract must keep four questions distinct: (a) a static state’s ACTION domain (terminal labels with table actions); (b) viability for one runtime candidate/origin; (c) viability with the complete active parser stack and its restoration context; and (d) whether an already-read token/lexeme prefix can be extended to an accepted parse. None of these notions is implemented or proved equivalent by the explicit-context scanner.

The planned freeze rule is also parser-level: once a lookahead token is acquired at a byte cursor, non-consuming reductions must retain that same acquired token; the parser must not re-arbitrate it under a changed domain until a consuming terminal action commits it once. `ContextualScanner::commit` consumes its saved proposal, but it does not itself implement this parser acquisition lifecycle.

#### 5. Scanner adequacy and parser-state compaction (exploratory research status)

Scanner adequacy and parser-state compaction are exploratory research directions with no implemented public behavior. This architecture records status only: no adequacy or compaction property is claimed, no comparative results are presented, and no proof obligations are met. Denny’s dissertation is cited above as published prior art, not as evidence that Pyglot implements PSLR or its adequacy properties.

#### 6. Differences and proof boundaries

Pyglot’s current guarantee is deliberately limited to the caller’s finite, pre-admitted lexical rule sets. It is not parser-state selection, a pseudo-scanner, a proof of scanner adequacy for an ELR grammar, or an implementation of a published parser-state compaction algorithm. Static validation proves determinism for those admitted contexts only; it does not discharge the parser-state, candidate, stack, or prefix-extension obligations above. The bounded differential tests are executable evidence for their fixtures, not a universal equivalence proof.

The lexical recognizer rejects nullable rules because scanning must make positive progress, and the runtime also guards against a non-positive match. Contextual ambiguity is reported as a typed plan-construction error with a shortest witness and evidence; there is no conflict-recovery or general report-generation subsystem. These are Pyglot’s semantic and API choices, not claims about the guarantees of CAS or PSLR. The global scanner remains the default path, and the two policies retain separate validation and runtime contracts.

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

## Coverage gaps this document is aware of

One behaviour is relied upon without an executable test, recorded here so the absence stays visible rather than becoming folklore, together with the gap that has since been closed.

Role-qualified triple matching was pinned only at owners with two or three eligible children, and is now pinned at scale. `core/tests/authored_roles.rs` compares the whole enumeration for an owner with twenty four eligible children against every strictly increasing subsequence of length three, two thousand twenty four triples, so an implementation that ignored order, repeated a subsequence or dropped the tail fails the comparison instead of satisfying a small fixture. The owner also holds one child of the same component kind carrying a different authored role, and the test queries the same document without the qualifier to confirm that the two answers differ, so an implementation that ignored role qualification cannot pass it either. The measurement probe in the same file still asserts only that a budget boundary exists and is adjacent, which is a measurement and not a semantic claim.

The examples crate `state-machine-dsl` reports a required role that repeats as a structure diagnostic instead of selecting one child, and no test drives that path. Reaching it requires a DSL fixture whose authored role is bound inside a repetition, so the core hands back many children for one required role; a synthetic node cannot substitute, and the fixture was not written blind. The arm's reasoning is in the source comment: selecting the first child would fabricate a value the source never singled out.
