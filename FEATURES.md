# Pyglot features

Pyglot turns authored lexical and grammar descriptions into reusable language-processing plans. This guide gives an implementation-oriented tour; [the architecture guide](ARCHITECTURE.md) is the authoritative place for representation and lifecycle contracts, and the Rust API docs describe individual types.

## Source provenance and source correspondence

Authored EBNF remains the source of truth while supported forms are lowered into parser control. For example:

```text
axiom List
terminal ITEM
terminal COMMA
List = ITEM (COMMA ITEM)*
```

The right-hand side is resolved and lowered directly into a recursive per-rule machine network. Repetition becomes a loop; it is not rewritten into user-visible helper rules such as `Tail = COMMA ITEM Tail | epsilon`. The derived network is executable control, not a lossless replacement for the authored grammar.

The grammar-source frontend (currently crate-internal) retains declaration order, grouping, reference targets, duplicate occurrences, and half-open UTF-8 byte spans. `SourceRuleId` and `OccurrenceId` are dense identities local to one grammar parse; equal spellings at separate source positions remain separate occurrences. During supported lowering, occurrence-correlated machine positions, transitions, final causes, and explanation relations are kept in a source-aware companion to the generated graph. This internal evidence supports concrete work: attribute grammar errors to the authored spelling; explain which sequence/alternative/enclosure/repetition relation created a generated transition; distinguish same-named authored occurrences; and connect generated positions or pilot facts back to the grammar that produced them. These numeric identities are diagnostic evidence for one snapshot, not persistent IDs, public serialized fields, or parser-state coordinates.

A negative publication case makes the distinction visible. The test `publication_does_not_escape_unsupported_source` exercises `axiom A; A = "x" | "x";`: this source requires unsupported same-symbol branching determinization, so lowering rejects it rather than merging the two authored origins. The following **reflowed excerpt of the actual `Debug` value captured from that focused test run** shows the rule location and both distinct literal occurrences (other fields omitted):

```text
RequiresDeterminization {
    rule: "A",
    rule_span: Span { start: 9, end: 10 },
    symbol: Terminal("x"),
    destinations: [OccurrenceId(0), OccurrenceId(1)],
    spans: [Span { start: 13, end: 16 }, Span { start: 19, end: 22 }],
    causes: [RootFirst { occurrence: OccurrenceId(0), span: Span { start: 13, end: 22 } },
             AlternativeBranch { operator: OccurrenceId(2), span: Span { start: 13, end: 22 }, occurrence: OccurrenceId(0) },
             RootFirst { occurrence: OccurrenceId(1), span: Span { start: 13, end: 22 } },
             AlternativeBranch { operator: OccurrenceId(2), span: Span { start: 13, end: 22 }, occurrence: OccurrenceId(1) }]
}
```

This is internal Rust `Debug` evidence, not a stable CLI format or public diagnostic schema. The same [publication tests](<core/src/grammar_source/tests/publish.rs>) verify positive correspondences: `publication_witnesses_non_first_axiom_and_nullable_finals_exactly` checks source-rule, occurrence, symbol, and span mappings; `publication_lowers_one_or_more_directly_without_helper_rules_or_synthetic_structure` checks that `+` adds a direct loop and does not invent helper rules or duplicate authored occurrences.

Keep these coordinate and identity domains separate:

| Domain | Examples | What the numbers mean |
| --- | --- | --- |
| Grammar source | `Span { start, end }` | Half-open UTF-8 byte offsets in the grammar text. |
| Source-semantic identity (internal) | `SourceRuleId`, `OccurrenceId`, `OriginSetId`, `JustificationId` | Which authored declaration/occurrence or explanation belongs to this grammar snapshot; not a generated state number or public stable ID. |
| Generated control | Graph `RuleId`, `GrammarNodeKey`, ELR pilot state/candidate coordinates | Positions in one generated grammar/pilot snapshot; not persistent or interchangeable with source IDs. |
| Target input | Optional `TargetSpan`, structural tree-local node/capture ID | UTF-8 byte offsets and tree identities belonging to one parsed input snapshot. Token sources that supply no location remain location-free. |

Authored occurrence identities correspond to generated control positions, while target-input capture spans belong to a separate input snapshot.

Grammar-source and target-input spans may both count UTF-8 bytes, but refer to different text snapshots; `[13, 16)` in a grammar is not `[13, 16)` in a program input. Structural capture IDs are likewise tree-local and resolve through their owning `StructuralDocument`, never through grammar-source IDs. The source-aware grammar companion helps explain and diagnose generated representations; it is **not** a complete per-input occurrence trace.

For a concrete target-input observation, the `parse_observed_projects_source_facing_events_and_accepts` case in the [source-observation tests](<core/tests/parser_source_observation.rs>) runs `List` over `alpha, beta, gamma`. A focused recorder run printed:

```text
target-observations: ["T(ID,0-5)", "T(,,5-6)", "T(ID,7-11)", "T(,,11-12)", "T(ID,13-18)"]; components: [("List", 5)]
```

Those are byte spans in the target string and a component reduction with child arity—not grammar locations or exact EBNF occurrence IDs. The event contract preserves optional spans faithfully; it does not fabricate a position when a compatible token source omits one. The public structural tree and named-capture queries build on this coarse terminal/component view, retaining ordered children and checked target-input text while intentionally omitting trivia and the authored EBNF path. See [structural views and queries](#structural-views-and-queries).

The transformation and representation contracts are detailed in [grammar representation and parser construction](<ARCHITECTURE.md#grammar-representation-and-parser-construction>), the [grammar-source frontend](<core/src/grammar_source/mod.rs>), and the [lowering/provenance implementation](<core/src/grammar_source/publish.rs>).

## Generated lexical scanners

A scanner can be authored with the programmatic `LexicalSpec` builder or the separate lexer-source language. A short lexer-source example:

```text
IF = "if"
IDENT = /[A-Za-z_][A-Za-z0-9_]*/
IF > IDENT
WS = /[ \t\r\n]+/ -> skip
```

`IF` and `IDENT` are scanner-rule names; their emitted parser-terminal names may be separately assigned. The scanner combines consuming regular-language patterns, chooses the longest accepted input prefix, then applies explicit directed dominance only to rules tying at that endpoint. Thus `if` selects `IF` under the declaration above, while `if_else` selects the longer `IDENT` match. Rule declaration order is not priority. A global plan validates that each observable endpoint has one winner before scanning; unresolved competition is diagnosed and may include a shortest witness. The three authored lexical-pattern routes — a literal spelling, a native regular expression, and a raw-regex compatibility input — are distinct source representations converging on that one combined recognizer rather than three spellings of one internal model; the routes are illustrated in [`docs/figures/lexical/lexical-pattern-routes.typ`](docs/figures/lexical/lexical-pattern-routes.typ).

`GlobalScanner::peek` is transactional across skipped trivia and does not commit the cursor; `bump` commits the selected token. UTF-8 source spans are byte-accurate. Scanner errors are distinct from end-of-input. A rule whose structural FOLLOW relation would grow quadratically is refused on the three routes that derive position relations — the two lexical ones and the grammar publication path, which enters through the shared default budget since the grammar domain accepts no limits argument yet — with a typed `RelationCauseLimitExceeded` cause carrying the rule, the rule's authored name span and the saturated count, surfaced on the public grammar route as the machine-classifiable `ParserBuildError::ResourceLimit { rule, dimension, limit, observed, span }` refusal — `dimension` `RelationCauseMembership` with the crossed budget as `limit` and the gate's saturated count `min(exact, limit + 1)` as the `observed` *lower bound* — before any position pair is materialised ([`core/src/component.rs`](core/src/component.rs)); the grammar route's repeat validation itself decides nullable repeated operands with an allocation-free structural fold and derives no relation at all; the production recognizer route builds its automata from the resolved HIR without deriving position relations. The quadratic case that gate exists for is a run of *authored* optional positions behind a mandatory one, whose subsets really do have to be related pairwise; a counted repetition is not that shape and is not charged like one — the algebra instantiates its copies itself and charges one structural boundary per copy beyond the first, so `x{1,n}` costs `n-1` memberships and a wide count such as `a{1,500}` is admitted where an earlier form of this route desugared the count into optional copies and refused it. See [scanner policy and runtime](ARCHITECTURE.md#lexical-specification-and-scanner), the [lexer-source contract](core/src/lexer_source/mod.rs), and [lexical-plan API](core/src/lex/plan.rs).

## Contextual scanners (experimental, explicit-context only)

The global [`GlobalScannerPlan`](core/src/lex/plan.rs) remains the default. The opt-in [`ContextualScannerPlan`](core/src/lex/contextual.rs) validates a finite list of caller-supplied lexical-rule sets, and [`ContextualScanner`](core/src/lex/contextual_scanner.rs) requests and commits tokens under a handle from that plan. It does **not** derive a context from parser state, implement `TokenSource`, or make parser-integrated acquisition available. A caller-owned [`ContextualSuffixMemo`](core/src/lex/suffix_memo.rs) is an optional accelerator: `suffix_memo()` mints one bound to a scanner instance, and `request_with`/`peek_with` reuse negative suffix facts across restarts. It changes how many DFA endpoints a request inspects, never the proposal returned; the plain `request`/`peek` path is unchanged. See the [architecture/status contract](ARCHITECTURE.md#contextual-scanning-and-acquisition-boundaries). The shared physical DFA traversal used for validation counts logical `(DFA state, context)` pairs under an exact context-major budget — one mask-independent traversal that preserves context-major logical budget refusal — and is illustrated in [`docs/figures/lexical/shared-validation.typ`](docs/figures/lexical/shared-validation.typ).

| Example | Public behavior | Executable evidence |
| --- | --- | --- |
| Context-dependent keyword | `KW = "if"` and `ID = /[a-z]+/` conflict globally on `if`; `{KW}` and `{ID}` are independently deterministic and each emits `if` at span `0..2`. | [`lexical_context_plan`](core/tests/lexical_context_plan.rs), [`lexical_context_scan`](core/tests/lexical_context_scan.rs), and [`lexical_context_reference`](core/tests/lexical_context_reference.rs) |
| Conflict witness display | Admitting both keyword and identifier in one context returns a typed conflict; its display includes the shortest witness `"if"`. | [`lexical_context_plan`](core/tests/lexical_context_plan.rs) and [`lexical_context_reference`](core/tests/lexical_context_reference.rs) |
| Shorter active match vs longer inactive rule | On `ab`, context `{A}` with `A = /a/` selects span `0..1` even though inactive `AB = /ab/` accepts through `0..2`; changing context to `{AB}` selects the longer rule. | [`lexical_context_scan`](core/tests/lexical_context_scan.rs) |
| Overlapping `A`/`AB`/`B` rules | The global scanner chooses `AB`; contextual scanning can choose `A` at `0..1`, then `B` at `1..2` after the context changes. | [`lexical_context_scan`](core/tests/lexical_context_scan.rs) and [`lexical_context_reference`](core/tests/lexical_context_reference.rs) |
| Nested template closers vs right shift | On `>>`, `{GT}` selects `>` at `0..1` and then `1..2`; `{RSHIFT}` selects `>>` at `0..2`. This scanner-only case follows Denny’s [2010 dissertation, Chapter 2, Figure 2.3(a–c)](https://open.clemson.edu/all_dissertations/519/); the executable test is the public correspondence evidence, not a Pyglot parser implementation. | [`lexical_context_reference`](core/tests/lexical_context_reference.rs) |
| Memoized request path | `request_with`/`peek_with` with a shared `ContextualSuffixMemo` emit the identical token stream as the plain path on inactive-prefix and skip/competition workloads; a memo from another scanner is rejected, and stale-proposal behavior is preserved. | [`lexical_context_scan`](core/tests/lexical_context_scan.rs) and the `suffix_memo` lib tests |

Run the executable examples and the bounded whole-prefix reference-selector differential with:

```sh
cargo test -p pyglot --test lexical_context_plan
cargo test -p pyglot --test lexical_context_scan
cargo test -p pyglot --test lexical_context_reference
```

**Status inventory:** public explicit-context plans, validation and scanner-side request/commit are implemented and remain opt-in. Caller-owned suffix memoization of negative suffix facts (`ContextualSuffixMemo`) is implemented, remains opt-in per scanner instance, and leaves the plain request path unchanged. Parser-integrated direct-ELR context acquisition is a planned separate milestone and is **not implemented**. Scanner adequacy and parser-state-compaction work is exploratory research; no adequacy or compaction result is claimed or presented. The [architecture/status contract](ARCHITECTURE.md#contextual-scanning-and-acquisition-boundaries) records the acquisition distinctions, freeze rule and proof boundaries.

## Deterministic parser generation and inspection

`ParserPlan::build` resolves authored grammar, performs supported native-EBNF lowering and compiles one prevalidated runtime artifact for the canonical ELR(1) executor. Candidate-specific lookahead is part of control-state identity: the same underlying grammar positions with different lookahead are not conflated. The runtime tracks active origin and lookahead information needed to restore recursive callers and variable-length reduction handles. The former direct `recognize_elr1` public-default entry point is now a test/reference implementation named `recognize_elr1_reference`, available only under tests or the opt-in `legacy-elr1-reference`/`backend-bench` features; it is not a second production parser. The required reference suite is `cargo test --workspace --features pyglot/legacy-elr1-reference`.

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

Recognition can also deploy without any generator dependency: the `PYGRUN` artifact consumed by the `runtime` module is a self-contained compiled dispatch-table format decoded without a single external crate — the module is everything `pyglot` compiles when built with `default-features = false`, and its optional authored-evidence section is a separate capability — plain recognition never requires it, a corrupt or foreign section is reported as such rather than as absence, and a defective capability never denies a valid plan. For a loaded artifact, `LoadedArtifact::explain` derives its expected set from the executor's own boundary dispatch — the same atoms the plain error value reports — and layers authored-evidence rows on top: per candidate group and atom, the relation kind, evidence grade and grammar-source span of the compiled edge that justifies the expectation, rendered with coverage and agreement kept distinct and only quoted from the exact source snapshot the sidecar was built against. Failure values carry plan-local compiled-plan coordinates, never source or input positions. The runtime keeps these answers distinct as separate authorities — the failing action row, the authored evidence projection, and the replay probe — and evidence deployment stays independent of recognition; see [`docs/figures/runtime/diagnostic-authorities.typ`](docs/figures/runtime/diagnostic-authorities.typ) and [`docs/figures/runtime/diagnostic-deployment.typ`](docs/figures/runtime/diagnostic-deployment.typ). See [`examples/runtime-artifact`](examples/runtime-artifact) and [`examples/runtime-artifact-consumer`](examples/runtime-artifact-consumer); the load contract is in [reusable artifacts](ARCHITECTURE.md#reusable-artifacts).

## Combined-language generation (one source, linked scanner and parser)

`source_environment::compile_with` accepts one combined `.pyglot` source containing an optional `lexer` section and a required `parser` section plus a `BuildOptions` value, producing a `LinkedLanguage` handle: the emitted terminal identities from the lexer link the parser's literal references, the selected optional evidence is composed from the same validated snapshot, and both plans are available through one handle. `compile(source)` is a convenience delegate equivalent to `compile_with(source, BuildOptions::default())`. The combined environment does not synthesize declarations — it is a projection over the existing `lexer_source` and grammar-source frontends with linkage resolved once against the actual emitted terminal environment.

**`BuildOptions`** (default: recognition-only, matching `ParserPlan::build`):

| Field | Effect when `true` |
| --- | --- |
| `authored_roles` | Calls `grammar_source::prepare_roles` and embeds `Arc<RoleProjectionPlan>` inside the `ParserPlan`. `StructuralPlan::new(parser)` then carries authored field metadata without a separate paired type. Access: `parser().authored_roles()` |
| `diagnostics` | Passes `with_diagnostics: true` to the lowering companion; retains per-edge `ProjectionEntry` records inside the `ParserPlan`. Access: `source_diagnostics()` on `LinkedLanguage` or `diagnostic_entries()` on `TextLanguage`. Cost: one walk of the already-lowered companion plus the ~16 B/entry record vector — the lowering itself is not repeated |

Recognition bytes are identical for all four option combinations; the executed parity is pinned by `all_four_build_options_combos_produce_identical_recognition_bytes`.

The one-call product entry is `TextLanguage::build(source)`, or `TextLanguage::build_with(source, options)` to retain the optional `BuildOptions` evidence; both compose exactly `compile`/`compile_with` followed by `into_text_language()` below, which stay available wherever the intermediate handle is needed on its own. A `LinkedLanguage` offers:

| Method | Purpose |
| --- | --- |
| `into_text_language(self)` | consumes the intermediate owner and returns an owned `TextLanguage`: validates the scanner plan **once**, returns a product that owns both the `ParserPlan` (with any roles or diagnostics from `BuildOptions`) and the `GlobalScannerPlan`. `TextLanguage::recognize(text)` constructs only a `GlobalScanner` per input — no scanner-plan build per input, no `LexicalSpec` reachable from the product. Returns `TextLanguageBuildError` for parser-only sources or scanner-generation refusal |
| `recognize(text)` | one-shot raw-text convenience; scanner plan rebuilt each call; returns typed `RecognitionError` |
| `scanner_plan()` | builds a validated `GlobalScannerPlan` on demand; returns `None` for parser-only sources, `Err(LexError)` on scanner-boundary violation. Prefer the one-call `TextLanguage::build` for the reuse pattern; keep this for host-token consumers who need the plan alone |
| `parser()` | the generated `ParserPlan` for external token source feeding; carries `authored_roles()` and `diagnostic_entries()` when those were requested |
| `lexical_spec()` | the lowered `LexicalSpec` from the lexer section |
| `emitted_terminals()` / `declared_terminals()` | terminal identity lists |
| `external_terminals()` | declared identities with no lexical producer (declaration fact, not an input-rejection predicate; see the three-facts note below) |
| `source_diagnostics()` | per-edge diagnostic records derived during parser-plan deployment; returns an empty slice unless `BuildOptions::diagnostics` was set; spans address the original combined source |

The scanner generation refusal is the authority for lexical rule validity: `compile_with` succeeds when the source is syntactically valid and linkage resolves, while product construction — `TextLanguage::build`/`build_with` or `into_text_language()` — or `scanner_plan()` pins the rule-level semantic gate (`LexError::Unsupported` for nullable, `LexError::EmptyLanguage` for empty, `LexError::Conflict` for competition). A nullable rule like `A = "a"?` passes source syntax and linkage but is refused at product construction, before any input is attempted.

**Three facts about external terminals** (kept separate; do not conflate):

1. **Declaration** (`external_terminals()`): the declared-minus-emitted set — identities with no lexical producer.
2. **Scanner output** (determined by which emitting rules cover the current byte): when another rule covers the byte, the scanner produces that rule's token and the parser reports `UnexpectedToken`; when no rule covers it, the scanner reports no token and the parser reports `LexicalFailure`.
3. **Parser requirement** (which terminal identity the parser expects): `GlobalScanner` has no knowledge of this. The failure kind at an external-terminal position is therefore a consequence of facts 2 and 3 together, not of `external_terminals()` alone.

A non-empty `external_terminals()` does not prove that any specific input will fail — an alternative branch in the grammar can accept without requiring the external terminal. Supply external terminals via a custom `TokenSource` when recognition must cover all positions.

Executable evidence: the [`TextLanguage::build`](core/src/source_environment.rs) and `build_with` doctests exercise the one-call product — recognition through the single scanner build, retained-evidence accessors, and the parser-only source refused by name; the `into_text_language` doctest preserves the two-step reuse shape (one build, many recognizes); [combined source integration tests](core/tests/source_environment.rs) exercise the owned product, typed build-time refusal before target parse, role and diagnostic accessors via `BuildOptions`, external-terminal three-facts honesty, nullable-rule refusal, raw-text recognition (accept and reject), parser-only fallback, and scanner-only independence. The acceptance test `compile_with_all_evidence_produces_one_owned_product` pins all four capabilities together through one `compile_with(source, { true, true })` call.

## Semantic observations and values

`ParserPlan::parse_observed` exposes an observational side channel over the actual derivation. A small input such as `hello` produces the terminal read `WORD` and a reduction for component `Word` over one child, followed by acceptance. Applications decide what those events mean: a fold may build a number, JSON value, AST, source index, or other domain value. Recognition and semantic policy remain separate.

The built-in JSON example demonstrates the whole-text path: authored JSON grammar, parsing, and a semantic fold that preserves exact number lexemes, string spellings and decoded UTF-16 code units, object order, and duplicate keys. Run it with:

```sh
printf '{"project":"Pyglot","valid":true}' | cargo run -p pyglot --example json-parse
```

The [example source](core/examples/json-parse.rs), [JSON API](core/src/json.rs), and [source-observation tests](<core/tests/parser_source_observation.rs>) show the executable path.

## Consumability probes

A rejection's `expected` set is a *row admission*: the failing state's compiled action row holds an actionable code for that atom. It is not a claim that the executor will consume the atom. `pyglot::runtime::probe_consumability` is the reference oracle for the strictly stronger consumability fact: given the control configuration the deployed executor actually reached after a consumed prefix, it replays that same executor over `prefix + candidate` through a borrowed replay source and reports whether the candidate is consumed — possibly after finitely many lookahead-conditional reductions — or rejected without consumption.

The result separates the distinct facts "expected token" can stand for. `ProbeOutcome::Consumable` establishes that the executor consumes the candidate at this boundary; it is deliberately not a claim that a complete accepted continuation exists, because the replay stops at consumption and the remainder can still be rejected. `ProbeOutcome::NotConsumable` means the executor reached an ordinary action failure at the boundary without consuming the candidate, which refutes any accepted continuation starting with it. `ProbeOutcome::Unknown` carries the specific non-ordinary reason — `PrefixRejected` (the supplied prefix is not a consumed prefix of this plan), `ProgressRefused` (the no-progress guard refused a nullable-reduction cycle), `BudgetExhausted` (the replay's deterministic work budget ran out — a resource refusal, never a consumability answer), or `NonOrdinaryFailure` (a conflict, lexical or internal class) — so "not established" is never merged into either answer. Every recognition step and closure activation of a replay is charged to one shared work budget, and exhaustion is reported as `BudgetExhausted` rather than silently truncating the replay into an answer. An invalid plan is a typed `ProbeError::InvalidPlan` refusal before any replay work. The no-progress guard behind `ProgressRefused` — configuration snapshots, chained digest buckets decided by exact frame equality, and the production snapshot policy — is illustrated in [`docs/figures/runtime/elr-runtime-stack.typ`](docs/figures/runtime/elr-runtime-stack.typ).

The probe runs without an observer, so no semantic action fires on a probe path and it carries no spans; it is a diagnostic and editor-completion/repair oracle, not an event source. It is a name replay, so it answers what the executor does with a supplied spelling and never whether the scanner can produce that spelling. End-of-input is encoded as source exhaustion rather than an appended token, so a terminal named `EOF` stays distinct from physical end-of-input.

Tooling that needs the answer for *every* atom at a boundary — completion lists, repair candidates, diagnostic cross-checks — does not need `n` independent replays of the same prefix. `pyglot::runtime::probe_batch_consumability` answers the whole candidate domain of a plan (its authored terminals in dispatch order, plus the end-of-input control atom last) at one consumed prefix, and reports the identical `ProbeOutcome` values, plus the deterministic work each answer charged. It takes a `ValidatedPlan` rather than any execution-plan input: the closed-prefix replay is the work this entry exists to run once, and validation is part of that same preparation, so a caller that would otherwise revalidate per atom does not.

Mechanically it is the same executor and the same replay source shape, with one added stop. The consumed prefix is replayed on its own; when every prefix token has committed and the last one's shift completed — after its closure, canonicalization and stack-digest push succeeded — the recognition loop returns the *closed prefix boundary*: the frame stack, the per-frame candidate digests, and the prefix's charge and commit counts. Each candidate atom is then answered in a fork of that exact state, and only candidate-specific work runs in the branch, because that work consumes the atom and the atom differs per branch. Frames are cloned by reference-counted candidate sharing rather than copied, and the boundary is exposed only after the prefix replay succeeded, so no branch ever sees a half-built configuration and no candidate-specific work is copied into the shared prefix. The original single-atom route stays exactly as it was — a replay of `prefix + candidate` through one loop with no boundary involved — and remains the independent reference the batch is checked against.

Two consequences a caller must know. The batch's work budget bounds the work of *one call*: it is one total, charged to the shared prefix replay once and then accumulated across candidate continuations, so branch `k` starts from the prefix charge plus everything branches before it spent. That total is `(atoms − 1) × prefix_charged` smaller than the sum of the single probes it replaces, yet a budget large enough for each atom separately can still run out part-way — and then which atoms are answered depends on their position in the vocabulary order, which is not how the single probe behaves at that same budget (one single probe covers the prefix plus its own continuation and answers). A caller needing per-atom budget isolation probes atoms individually. Each fork's fit is checked against the running total *before* that fork's snapshot is built, from the boundary's charge and stack depth alone, so validating a fork never pays for the snapshot, an unaffordable fork reports `BudgetExhausted` with nothing charged, every later atom inherits the refusal, and no partially forked state is ever published. And the batch, like the single probe, is a per-atom consumability oracle and never a run-to-completion oracle: a branch stops at its candidate's commit exactly where the reference does. Executable evidence: the batch cases in [core/src/runtime/probe.rs](core/src/runtime/probe.rs), the corpus equivalence, fork-isolation and work-accounting assertions in [core/tests/probe_consumability.rs](core/tests/probe_consumability.rs) (agreement over all 258 pinned failing boundaries, atom-for-atom and typed, including the `Unknown` variants, and per-atom branch charge equal to the reference's charge above its own prefix replay), and the equivalent-boundary measurement recorded in [`BENCHMARKS.md`](BENCHMARKS.md#consumability-probe-batching).

The discriminating question "can a generated plan admit an atom in the static row that the executor then rejects before consumption?" is pinned as a negative result rather than assumed: over five generated pilot grammars with prefixes up to length three (265 inputs, 258 failing boundaries) no row-admit-but-reject witness exists and no consumable atom is row-denied. Executable evidence: [core/src/runtime/probe.rs](core/src/runtime/probe.rs) (contract and unit cases) and [core/tests/probe_consumability.rs](core/tests/probe_consumability.rs) (baseline witness plus the negative-result regression guard). The ladder of distinct runtime observations the probe answers one of, and the boundary between what the shipped replay establishes and what remains a typed unknown, are illustrated in [`docs/figures/runtime/diagnostic-observations.typ`](docs/figures/runtime/diagnostic-observations.typ) and [`docs/figures/runtime/continuation-probe-boundary.typ`](docs/figures/runtime/continuation-probe-boundary.typ).

## Structural views and queries

The `pyglot::structural` module can fold accepted parser observations into a source-bound component view and match a small S-expression query with named captures. Structural work is opt-in: ordinary recognition through the same `ParserPlan` allocates no tree or schema, and an explicit `StructuralPlan` prepares the component/terminal schema once for reuse across documents. For example, an object-member query can retain each key/value capture pair independently, including duplicate keys. Captured node spans resolve against the exact `StructuralDocument` source snapshot; missing or invalid ranges are not turned into text.

Query execution separates its limits: a completed-match cap (intermediate embeddings pruned by an enclosing pattern do not consume it), a memoized feasibility preflight that rejects impossible child subsequences before enumeration, and an explicit search-work budget so pathological patterns fail fast instead of running unboundedly. The cap is enforced while collecting, not after one root's embedding set has been built, so an owner whose shape admits a huge intermediate match set is stopped by the caller's cap instead of first paying the search work of the embeddings the cap excludes. Precedence follows from that: a root whose embeddings already exceed the cap is reported as `CompletedMatchLimitExceeded` even where a full enumeration would have run out of work budget first, while a search the cap cannot settle — a root the search reached and had to give up on while searching it — is still `SearchWorkBudgetExhausted`. The cap bounds materialisation and the budget bounds searching; neither substitutes for the other. A compiled query is bound to the exact schema that prepared it and rejects trees from a different plan.

Optional named roles are caller-declared contracts over checked immediate-child positions (`StructuralPlan::with_roles`), resolved through `StructuralNodeView::field` with distinct `Present`, `Absent`, and `Unavailable` outcomes: a declared position whose observed child contradicts the target kind fails closed as `Unavailable` rather than reporting absence.

There are two independent role paths. `StructuralPlan::with_roles` keeps the legacy caller-declared checked-position contract; the authored path is `ParserPlan::build_with_roles`, whose returned `ParserPlan` embeds the projection (`authored_roles()` returns `Some`), and the single `StructuralPlan::new(&plan)` constructor reads that schema from the plan — the former `ParserPlanWithRoles` wrapper and `StructuralPlan::with_authored_roles` are retired because the plan owns the projection and no paired type travels with it. Authored construction attaches labels written as `@name` before atomic references or quoted literals, with separate declaration/target UTF-8 byte spans and owner-local duplicate-name rejection. Cardinality is a syntactic RHS summary; a nullable callee invocation is still one caller child.
Authored role projection replays the lowered per-rule source-position net over the completed reduction’s exact ordered immediate child kinds. Only bindings agreed on by every accepting path are published; no accepting path, conflicting role membership, or bounded-proof exhaustion remains `Unavailable`, while a proven omitted optional role is `Absent`. Repeated atomic roles return ordered borrowed child views. The parser’s ordinary `build` path remains recognition-only and retains neither role schema nor projection work; the role wrapper is bound to the exact source snapshot because canonical grammar bytes do not serialize labels.
The current view intentionally reflects what `SourceParseEvent` exposes: terminal/component kinds, immediate ordered children and spans established by supplied terminal locations. It does not invent an AST or retain trivia as nodes. The direct `SemanticFold` is unchanged; the separate opt-in `RoleAwareSemanticFold` receives child-index bindings and folds non-`Clone` values without forcing a tree. The ordinary way to fold authored roles is `ParserPlan::fold_with_roles`, which composes that fold with `parse_observed` on one plan — the plan's own authored projection driving that plan's own parse, so the pairing the constructor documents cannot break — and returns a typed `FoldError` keeping a missing projection apart from a rejected parse; `RoleAwareSemanticFold` stays public for consumers that own their observation pipeline and carry that pairing obligation themselves. Query syntax supports authored field qualification, for example `(Range end: (Expression) @last)`, which resolves against the owner’s grammar-derived role schema and does not search for a same-kind sibling. Unqualified children still match ordered immediate-child subsequences; `terminal:NAME` and `component:NAME` disambiguate equal spellings. This is Pyglot-specific, not a Tree-sitter query compatibility promise. Descendant operators, wildcard semantics and semantic predicates are not implied. Named node kinds and roles are schema-validated before target input processing, and query result/search budgets remain enforced. The grammar-source frontend has no editor-classification API; downstream editor integrations must classify `@name` according to the grammar contract. See [`core/src/structural.rs`](core/src/structural.rs), [`core/src/roles.rs`](core/src/roles.rs), [`core/src/pilot/value.rs`](core/src/pilot/value.rs), the [authored-role executable tests](core/tests/authored_roles.rs), and the [role-fold callback tests](core/tests/fold_with_roles.rs); the `structural_paths` and `structural_allocations` benches separate generation, runtime, allocation and retained-storage costs per capability path.

The downstream [pyglot-lab tutorial](https://github.com/pyglot-systems/pyglot-examples/tree/main/crates/pyglot-lab) demonstrates the current CLI grammar/scanner/parse workflow. It does not yet show the core structural-query API; until a query-specific tutorial is integrated there, this guide and the [executable structural-query tests](<core/tests/structural_queries.rs>) are the runnable API references. Structural matches alone do not establish name binding or transformation safety.

## Correctness evidence

The test suite includes generated-versus-independent scanner checks, ELR(1)-versus-independent-LR(1) comparisons, bounded language checks, property-oriented regressions, JSON comparisons against `serde_json`, and real source/lexer fixtures. These tests are scoped executable evidence, not proofs of universal correctness or language equivalence. Run `cargo test --workspace`; benchmark commands and measurement boundaries are documented in [BENCHMARKS.md](BENCHMARKS.md).

### Lexical rule-set equivalence (feature `lex-equivalence`, off by default)

`pyglot::lex::equivalence` decides whether two lexical rule sets accept the same **complete accepting rule-identity set** for every input. It traverses a synchronised product of the two automata — one shared input prefix, so every compared observation is an observation of both sides on the same word — keeping each side's dead state as a product component, carrying a UTF-8 decoder state in the component so witnesses end only at complete scalar boundaries, and reading acceptance at the end-of-input transition rather than from the backend's delayed interior match marker. A disagreement yields the *shortest* distinguishing word with both sides' accepting rule sets. Results are three-way — `Equivalent`, `Different(witness)`, `Inconclusive(reason)` — and rule-identity mismatch, non-unique rule identities (every verdict is rule-for-rule, so two rules sharing an authored name make the comparison undefined), domain mismatch, either traversal cap — the product-component bound **or** the witness-length bound — a quit state or a compilation failure is reported as inconclusive, never folded into equivalence. `Equivalent` therefore requires that the traversal's frontier drained by itself: components left unexpanded because they sit at the witness bound are recorded as a cap, because a difference deeper than the bound is not evidence of agreement. That asymmetry is the reason the verdicts are graded this way — a false equivalence is cheap to produce and expensive to notice, while a false difference at least carries a witness someone goes looking for. The interval-partitioning model behind that comparison — one representative per elementary interval preserving both successor configurations, with complete output-set comparison rather than intersection emptiness — is illustrated in [`docs/figures/lexical/scalar-equivalence.typ`](docs/figures/lexical/scalar-equivalence.typ).

Two observation domains are published per pair and never merged: the **scalar-boundary** result is authoritative, because it is the only one a `&str` scanner can observe, while the **byte-level** traversal is reported beside it as the strictly more discriminating claim. For two rule sets that share one lowering no byte-level disagreement is claimed or expected, since both sides compile the same expression tree into the same UTF-8-conditioned automaton.

`pyglot::lex::equivalence::migration` is the migration-scoped half: it converts an authored raw `/regex/` spelling into the equivalent native expression and reports each authored file, naming the gaps where the native model must enumerate a complement (dot, negated classes, Unicode properties) or where no comparison can run at all because neither route compiles the spelling (look-around, byte-mode classes). Neither side is lowered by this module — both routes go through `GlobalScannerPlan::build_default`, so the evidence is about the compiled recognisers.

Executed over hand-authored minimal `.lex` fixtures covering the authored shapes found in consumer rule sets, the whole-file batch yields **7 equivalent, 0 different, 2 inconclusive** in the scalar-boundary domain (both inconclusive files are refused before an expression tree exists, by the parser both authoring routes share); the byte-level traversal adds no disagreement for those pairs, and the byte-level count is never the headline figure. Paired-spec fixtures additionally produce `Different` verdicts with shortest witnesses — a merged shared-fragment endpoint admits `"xac"` as `R1`, which the shared-fragment rule set rejects; `AB = /a|ab|ac/` admits `"ac"`, which `AB = /a|ab/` rejects; `AB = /ab?/` accepts `"ab"`, which `AB = /a/` rejects; `AB = /a|é/` is distinguished by the two-byte word `"é"`; and `AB = /ab|éb/` is distinguished only by `"éb"`, a difference reachable only through a mid-scalar decoder component. These witnesses are the discriminating evidence of the suite: every shortcut in this design adds equivalences and removes none, so an `Equivalent` fixture is evidence of nothing on its own. Two further behaviours are pinned rather than assumed: a pair whose shortest distinguishing word lies past the witness bound is `Inconclusive` naming that bound, and raising the bound to exactly that depth yields `Different` (there is no silent cliff at the bound); and where two equally short witnesses exist, the reported one is chosen by byte order and reproduced identically across runs, so a published witness can be regenerated. Each rule is compared under its own authored identity over the stated domain; "equivalent" always means identical complete accepting rule-identity sets at every comparable observation, per rule. Whole-lexer token acquisition additionally depends on dispositions, dominance and context policy, which the translation preserves but these comparisons do not adjudicate. For a fixed grammar, identical complete token acquisition behaviour under the same policy does imply identical deterministic parser execution. The shared-fragment witness is a counterexample to unconditional fragment sharing: fragments with equal text but differing continuations must not share an accepting exit, while a same-suffix control remains sound — never infer safety from equal fragment text; the counterexample is [`docs/figures/lexical/fragment-crosstalk.typ`](docs/figures/lexical/fragment-crosstalk.typ).

```sh
cargo test -p pyglot --features lex-equivalence --test lexical_equivalence
cargo test -p pyglot --features lex-equivalence --test lexical_authoring_migration
# exhaustive traversal-cost measurement, kept out of the normal cycle:
cargo test -p pyglot --features lex-equivalence --test lexical_authoring_migration -- --ignored
```

Executable evidence: [`core/tests/lexical_equivalence.rs`](core/tests/lexical_equivalence.rs) (product traversal, dead-state and end-of-input counterexamples, witness minimality, domain and identity guards) and [`core/tests/lexical_authoring_migration.rs`](core/tests/lexical_authoring_migration.rs) (authored `.lex` fixtures through the real frontend and production lowering). The algorithm, its counterexamples and its limitations are recorded in [`core/src/lex/equivalence.rs`](core/src/lex/equivalence.rs).
