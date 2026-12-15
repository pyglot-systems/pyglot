# Editable technical illustrations

The editable Typst sources behind Pyglot's technical illustrations: public fundamental
architecture, algorithms, implementation contracts, representation boundaries,
mathematical explanations and API illustrations. Every figure is a tracked Typst source;
no rendered image is committed. Figure ownership is classified by content, not by
convenience, per the repository `AGENTS.md` figure-ownership convention: application-specific
illustrations, tutorials and editor/visualizer architecture live in `pyglot-examples`,
language-specific illustrations in `pyglot-languages`, and potentially original or reserved
research material stays private.

## Build the figures

Requires Typst **0.15.1**. The source imports pin Fletcher **0.6.0**. A
cold package cache needs network access to fetch that exact Typst Universe package; after
it is cached, the same build can run without network access. The build is self-contained:
package inputs stay in this checkout's ignored `target/` tree and no step reads another
repository, so rendering these figures never requires checking out or building any consumer.

From the repository root:

```sh
docs/figures/scripts/check-typst-figures.sh
```

The build compiles each registered source to exactly the formats its registry row lists
(SVG and PDF here) and writes only into the ignored `target/typst` directory, recording a
manifest of the produced artifact set. The check verifies three agreement properties: every
`.typ` under `docs/figures/` is registered, every registered source exists with valid
formats, and every registered source is named by this document's inventory; it then renders
everything and requires the manifest to equal the registered artifact set with every
artifact non-empty. An unregistered source fails the check in milliseconds instead of being
silently skipped by the build.

An optional review helper, `docs/figures/scripts/combine-figure-pdfs.sh`, concatenates every
registered figure PDF into `target/figure-review/all-figures.pdf` in registry order. It
derives that list from the renderer's generated manifest, so `figures.tsv` remains the
single registry; it fails if a registered PDF is missing or empty, and it needs Poppler's
`pdfunite` only for this optional step — the regular checks never depend on Poppler. Pass
`--render` to rebuild the figures first.

The scripts require the exact Typst version and the sources pin package versions in their
imports. They set a stable creation timestamp for generated metadata; font discovery still
depends on the host, so outputs are not promised to be byte-identical across different font
installations.

The pinned toolchain is a build-time requirement, not a documentation requirement. The site
builder (`scripts/docs/build-docs-site.sh`) renders through `build-typst-figures.sh` where the
toolchain is present, and passes its `--skip-figures` mode where it is not — the CI case,
because Typst 0.15.1 and the Fletcher package cache are not provisioned there — which links the
editable `.typ` sources instead and leaves figure verification to
`docs/figures/scripts/check-typst-figures.sh`. Both routes derive their figure links from
`figures.tsv`, so a reference resolves to the rendered asset or to the source by registry lookup
rather than by per-document knowledge, and in either case renders stay inside the ignored
`target/` tree. Both scripts share one manifest under that tree, so run them sequentially, never
concurrently: a simultaneous run reads a half-written manifest and reports a registry mismatch
that is an artifact of the race, not of the repository.

## Registry and ownership

Every source below is registered in [`figures.tsv`](figures.tsv), the single list that the
build script renders, that the check script verifies, and that this inventory is checked
against. `techdoc-components.typ` is registered as a library and is never compiled on its
own.

The registry is the ownership instrument: a row exists only for a figure whose subject
belongs in this repository. When classifying a new illustration, ask which repository owns
the subject, not which repository is convenient:

- **pyglot** (here): public fundamental architecture, algorithms, implementation contracts,
  representation boundaries, mathematical explanations, API illustrations.
- **pyglot-examples**: application-specific illustrations, tutorials, editor/visualizer
  architecture, external-consumer workflows.
- **pyglot-languages**: language-specific illustrations belonging to reusable language
  descriptions.
- **nonpublic research repository**: potentially original or reserved research, unpublished candidate
  mechanisms, private experiments, scientific figures.

Unresolved disclosure eligibility stays private; private-repo references never appear in
public documentation here. A consuming repository that needs the shared component toolkit
imports a pinned vendored copy marked copy-only with a provenance header naming this
canonical source and its revision; the library's canonical home is this repository alone,
and no independently maintained duplicate figure source exists in any consumer.

## Provenance stamps

Every figure opens with a provenance stamp. `GENERATED EVIDENCE` means the content is
captured or replayed machine output; `PUBLIC SOURCE BACKED` means every box names a real
public artifact or API; `CONCEPTUAL FIGURE` means the construction is hand-authored to
explain semantics and the implementation may build something else; `COUNTEREXAMPLE` means
the figure exists to show that a plausible inference is invalid. The stamp is part of the
claim, so a conceptual figure cannot be quoted as if it were a rendering of machine data.

## Sources and claims

Claims below were reconciled against the core tree at migration (core `c4c600bc`,
2026-12-13); each entry states what the figure claims and what it deliberately does not.

Five further entries (`authoring/shared-component-stages.typ`,
`runtime/dispatch-shape-chain512.typ`, `runtime/text-language-deployment.typ`,
`representation/one-language-many-uses.typ`, `documentation/documentation-pipeline.typ`) were adapted
from the supplied package `pyglot-readiness-incremental-20261214-365b945c83ce69eb` (archive digest
`365b945c83ce69eb…345e`). Their arrangement, claims and epistemic stamps are adopted; their styling is
not — they were authored against a different toolkit, so each was rewritten on
`techdoc-components.typ` and re-checked against this checkout, which changed content where the package
was stale or imprecise: the deployment figure states the shipped `PYGRUN`/`PYGSAN` pairing rather than
the package's "scanner deployment is missing" framing, the dispatch-shape figure separated the carried
terminal-goto column from the dense byte mass instead of implying the whole dense share was unread
(that column was later dropped from the wire format, so the figure now shows two arrays and the
current 92.53% share), and the
package's embedded `diagram-data` payloads, hand-`place` geometry and light palette were dropped
because the registry, the shared toolkit and the dark palette are this repository's owners. The
package's transport PNGs were never tracked, per the source-only policy.

- `runtime/elr-runtime-stack.typ`: the shipped nullable-cycle guard of the standalone
  recognition runtime — a configuration is the lookahead atom plus the complete frame stack,
  the chained digest buckets comparisons in O(1) but exact frame equality decides, production
  records snapshots only before non-consuming steps while a successful real shift clears the
  table, and a repeat of a recorded configuration is `NullableReductionCycle`, not progress.
  Source-backed by the public runtime driver; evaluated snapshot-representation variants are
  deferred and are not shown. Verified against the current driver after the deferred
  failure-evidence capture change: the snapshot policy is unchanged.
- `runtime/diagnostic-observations.typ`: a ladder of five distinct queries — the static
  action row, immediate applicability, consumability after reductions, a complete
  continuation, and scanner realizability — which are separate questions, not a strict
  implication chain in every coordinate. The shipped replay `probe_consumability` answers
  exactly the consumability query (early-stop shipped at change `vpvkuoqk`, commit
  `72858b22`, with independent-review corrections at `vnqvmywr` / `613d6707`): it replays
  the consumed prefix plus the candidate (a terminal spelling or the typed `EndOfInput`)
  through the deployed executor and halts at the candidate's commit under a deterministic
  work budget — one unit per recognition step
  plus one per closure activation, charged against one shared pool (`DEFAULT_REPLAY_BUDGET`
  65,536). Outcomes are `Consumable`, `NotConsumable` or `Unknown` (`PrefixRejected`,
  `ProgressRefused`, `BudgetExhausted`, `NonOrdinaryFailure`); budget exhaustion is a typed
  resource refusal that outranks the prefix and failure-class checks and is never a
  consumability answer. A reusable post-shift checkpoint is a separate design:
  `FailureContext` is not a resumable stack, and the shipped replay is the reference such a
  checkpoint is checked against.
- `runtime/continuation-probe-boundary.typ`: replacement-token probes compared at one common
  acquisition boundary. Over `Start = Item "B"` and `Item = "A"` with prefix `A` consumed,
  candidate `B` is consumable (acquire, reduce `Item`, shift) while candidate `C` is not
  consumable under an ordinary rejection. The SHIPPED / NOT ESTABLISHED / UNKNOWN panels
  separate what the replay probe answers — the consumed prefix plus the candidate, halted at
  the candidate's commit, with no semantic observers — from fixed-suffix acceptance,
  arbitrary-continuation existence and raw scanner realizability; invalid prefixes,
  nonordinary failures and budget exhaustion are typed unknowns rather than ordinary
  rejection. Conceptual worked example; `FailureContext` is not a resumable stack.
- `runtime/diagnostic-authorities.typ`: the three runtime questions and who owns each — the
  failing action row (`static_row`, reported as `Diagnostic.expected`) states what the state
  admits, the diagnostic projection's `Diagnostic.evidence` records where each expectation
  was authored and how completely it is covered (`EvidenceSupport`: `Grounded`,
  `PartiallyCovered`, `Contested`, `Unavailable`; a stale sidecar is a typed mismatch, not a
  fallback), and the replay probe (`probe_consumability`) states what the deployed executor
  would actually consume from a reached configuration — and why the runtime deliberately
  derives no necessity: there is no obligation type, and a consumer that promotes admission,
  evidence or consumability into "this must be inserted" is phrasing its own inference.
  Source-backed by the public runtime API, not a trace of one parse.
- `runtime/diagnostic-deployment.typ`: diagnostic deployment as independent optional
  evidence — recognition executes from the runtime plan while authored source evidence is
  prepared, loaded and acquired separately, augmenting an already captured failure through
  the same plan identity. The three policies are kept distinct: preparation (authored
  evidence is prepared independently of the recognition plan and bound to it; a stale
  sidecar is a typed mismatch, not a fallback); loading (today the embedded sidecar decodes
  at artifact load; a candidate lazy attachment would load an independent payload only on
  rejection — not implemented); and runtime acquisition (shipped: the failure capture
  defers owned context materialization to rejection, materializing the owned
  `FailureContext` exactly once at the rejection and never on a successful parse —
  runtime-internal, not lazy external sidecar loading). Conceptual; `FailureContext` is not
  a resumable parser checkpoint.
- `runtime/evidence-coverage.typ`: counterexample separating agreement from completeness.
  Three supporting edges with two agreeing authored pointers still yield incomplete coverage,
  while one supporting edge carries no authored pointer at all, so a present name never means
  every supporting position was examined. Synthetic support relation; independent of exact
  API field names.
- `runtime/obligation-boundary.typ`: a historical counterexample to the obligation-intersection
  rule the runtime no longer derives. Two candidate groups `{X}` and `{X, Y}` both satisfy
  the removed tests — the atom appears in every group and one group admits nothing else — so
  that rule would have named `X`, yet group 1 can still act on `Y`, which remains possible at
  the set level, so nothing proves `X` necessary. The groups are synthetic: they show the
  intersection-plus-singleton inference was invalid, not that such a frame is reachable in a
  generated ELR, and they are not captured parses.
- `runtime/dispatch-shape-chain512.typ`: shape and byte mass, not speed — the right-chain extreme's
  two dense dispatch arrays hold 92.53% of the artifact's bytes while 0.3891% of the cells they
  address are occupied (1,024 of 263,169), split per table so the two readings cannot be merged: the
  action table is consulted at every decision (513 occupied of 1,026), the nonterminal goto table
  carries 92.17% of the artifact's bytes and is consulted after each reduction from an essentially
  empty row (511 of 262,143), and no terminal goto table is carried at all, because a shift target is
  the action code minus one; the column an earlier recording showed as 1 occupied of 513 was removed
  with the plan format-version bump. Generated evidence from `dispatch_shape_metrics`, re-executed on
  the tree that drops that column (2026-12-15) with counts identical to the `BENCHMARKS.md` record,
  which stays the prose owner of these numbers. Does not propose an adaptive or merged layout and
  does not measure recognition time; the authored grammars' 19.34%–32.30% dense shares are quoted to
  show why the synthetic row is the discriminating one.
- `runtime/text-language-deployment.typ`: the shipped generator-free text route as two independently
  versioned documents — `TextLanguage::runtime_artifact_pair` emits the `PYGRUN` recognition envelope
  and the `PYGSAN` scanner table from one compilation on the host, `ScannerArtifact::from_bytes`
  decodes, derives arbitration and refuses by name (`UnresolvedCompetition`, `ArbitrationCycle`,
  `EmptyAcceptanceGroup`, `EmptyLexemeAcceptance`, `UnsupportedPolicy`), and
  `RuntimeLanguage::load` pairs them once by emitted-terminal name (`UnmatchedTerminals`) before
  `recognize` drives `DeployedScanner` through the same executor. Source-backed by the public runtime
  API; executed by `core/tests/scanner_artifact_deployment.rs` and, in the generator-free build,
  `core/tests/scanner_artifact_execution.rs`. Does not claim a bundled artifact, contextual deployment
  (a contextual plan has no table-only form) or host-supplied scan predicates on the target — all
  three stay generator-side.
- `lexical/lexical-pattern-routes.typ`: the three authored lexical-pattern routes — a literal
  spelling, a native regular expression, and a raw-regex compatibility input — and why they
  are distinct source representations converging on one combined recognizer (per-rule HIR, a
  combined Thompson NFA, an anchored dense DFA) rather than three spellings of one model;
  literal rules participate in the same construction. The endpoint, context, arbitration and
  disposition stages keep rule identity separate from emitted-terminal identity, with
  arbitration by longest extent then direct dominance. Source-backed against the published
  core; it claims no consolidated expression model, since source and execution
  representations need not be identical.
- `lexical/position-construction.typ`: hand-traced position machine for
  `INTEGER = [0-9]+` and `DECIMAL = [0-9]+ "." [0-9]+`: the candidate set `{p1, p2}` accepts
  INTEGER while DECIMAL stays open, dot moves to `{p3}`, a digit to `{p4}`; the digit loops on
  `{p1, p2}` and `{p4}` are drawn and every transition not shown goes dead; accepting outputs
  carry the end-of-input (EOI) distinction — a rule output names the accepting subset only
  when the input ends there — and many generated positions of one repetition resolve back to
  one authored span. Marked conceptual, because the shipped pipeline emits a bounded anchored
  dense DFA and its test-only probe states that its positions are not first, last or follow
  positions. Similar graph topology alone does not establish interchangeable execution
  semantics.
- `lexical/scanner-construction-comparison.typ`: the two conventional automaton styles for
  `(a | b)c` — a Thompson-style ε-NFA with non-consuming transitions (entry 0, final 6) and
  a position NFA connecting consuming occurrences directly (entry 0, final 3). Hand-built
  automata, not measured backend output. The figure also records the status of the three
  construction routes: (a) shipped production — authored patterns → resolved HIR → combined
  Thompson NFA → bounded anchored dense DFA; (b) experimental test-only bridge, integrated
  at core `c4c600bc` — resolved HIR → normalized scalar ε-NFA → UTF-8 byte routing → the
  same Thompson backend and DFA; (c) candidate — shared source-position constructor →
  destination-factored UTF-8 routing → the same backend, not implemented and never to be
  presented as available. Neither (b) nor (c) is production, and the routes stay distinct:
  route (b) is a scalar epsilon-NFA routed into a Thompson builder — not a position or
  Glushkov automaton — and is recognition-only: it preserves exact accepting rule sets
  rather than match preference, carries no state-count API contract, and is never
  constructed on an ordinary build. Route (b) supplies the differential comparison on the
  `R_n = (a|b)* a (a|b)^(n-1)` discriminator family, n = 1..12: byte-identical NFA sizes at
  every depth, bridge DFAs +32 B over production at every depth, and exact accepting
  rule-set parity at every endpoint (independently reproduced). Build-time measurements
  are debug-profile and noise-dominated: the bridge compiled faster at every depth n ≥ 2,
  while n = 1 and the absolute magnitudes sit within run-to-run noise and are not a stable
  performance claim. Unicode encoding equivalence over the full scalar domain remains
  outside this comparison.
- `lexical/scalar-equivalence.typ`: scalar equivalence acceptance for the component-bridge
  migration: interval partitioning of a shared alphabet under which one representative per
  elementary interval preserves both successor configurations. The comparison checks
  complete accepting rule sets at every reached subset pair — never intersection emptiness:
  `A = {a, b}` and `B = {b, c}` share the word `b` but differ on `a` and `c`, so a nonempty
  intersection establishes nothing. For Boolean languages use XOR acceptance; for multi-rule
  recognizers use output-set inequality. BFS predecessor recovery produces a shortest
  witness in the chosen alphabet (bytes versus scalars); budget exhaustion is unknown.
  Conceptual proof obligation on an illustrative alphabet a–j, not deployed scanner output.
  For real Unicode: include all scalar-domain intervals, exclude surrogates, and split at
  each active edge's endpoints.
- `lexical/fragment-crosstalk.typ`: counterexample for reusing one accepting endpoint across
  two uses of a named fragment. With `F = "a"`, the isolated uses `R1 = x F b` and
  `R2 = y F c` each retain their own exit, but a shared exit lets both prefixes reach both
  suffixes and wrongly admits `xac` and `yab`, which no whole rule matches; the
  same-continuation control `R = x F b | y F b` is safe because continuation and output
  agree within one rule — never infer safety from equal fragment text, since the two
  isolated uses share the fragment spelling `a` yet cannot share executable exits. The three
  machines are editable native-Typst graphs drawn from `data/fragment-sharing.json`; a
  widened language may remain deterministic, so ordinary conflict validation cannot repair
  or check every invalid sharing. Endpoint ownership and per-use continuation keep
  length/dominance arbitration and continuation identity the two separate mechanisms they
  are — maximal munch and dominance cannot fix an invented match. Conceptual language
  constructions, not generated scanner output.
- `lexical/data/fragment-sharing.json`: graph data for the three conceptual automata of
  `fragment-crosstalk.typ` — states, edges with complete-word rule outputs, and start state —
  referenced by the figure's relative path.
- `lexical/shared-validation.typ`: the contextual validator's shared physical DFA traversal
  and its exact logical budget — one mask-independent traversal stores each physical DFA
  state and predecessor once while validation counts logical `(DFA state, context)` pairs
  charged context-major, so a partial budget admits `floor(remaining_budget / new states)`
  complete contexts before the next insertion fails with a typed `TooManyStateContextPairs`
  refusal. Verified against the context-major charge in `core/src/lexer/contextual.rs`
  (`remaining_budget / next_level.len()`); the Rust implementation was differential checked
  against the prior product BFS, and the 59,938 Python comparisons the figure cites are
  finite-graph evidence, not a proof for every DFA or UTF-8 case. The worked example
  (three contexts, four discovered states, two new states, a budget of fifteen logical
  pairs) refuses in context 1. Conceptual algorithm illustration.
- `authoring/authoring-domains.typ`: selected unified authored-description target with
  optional `lexer`/`parser` sections/modifiers and separate units, explicit domain hints
  constraining conservative dependency-based inference, common source AST/environment,
  emitted-terminal linkage separate from lexical-rule identity, generic lexical
  groups/defaults, and preserved occurrences, roles and source spans. Regularity does not
  choose the domain: lexical declarations recognize Unicode-scalar sequences while grammar
  expressions operate over terminal positions and calls. Inline lexical declarations, capture
  groups and elaborate escaping remain deferred. Conceptual target architecture.
- `authoring/common-component-pipeline.typ`: target common-source-AST/environment pipeline,
  distinguishing terminal positions from Unicode scalar positions and acyclic lexical
  fragments from recursive grammar calls; the full component position-compiler bridge is not
  shipped. Conceptual target proposal.
- `authoring/sequence-frontier.typ`: rolling FOLLOW frontier for sequence components — emit
  frontier × FIRST, clear the frontier at a nonnullable child, add LAST — against the old
  child-pair walk. The 4,096-empty-operand control (one boundary edge; 8,394,753 child pairs
  versus 4,098 children) is analytical control-work evidence, confirmed against the shipped
  linear-growth test, not Rust timing; true dense FOLLOW output still costs work.
- `authoring/header-ownership.typ`: the combined source's section-header contract against a
  lexeme that spans lines — inside a legacy raw regex the lexer keeps every logical line
  terminator as opaque pattern content (no declaration boundary at any terminator), while the
  line-shaped section splitter inspects no lexeme ownership, so a bare `parser` spelling on a
  regex continuation line is honored as the parser header and the actual header below it fails
  `DuplicateSection` at its own word span, the offset scaling with the terminator's encoded
  width (19 + 4·width bytes for the drawn prefix). Verified against the current tree (core
  `cb687b9a`, 2026-12-13) and pinned natively in both front-end owners: the lexer-source
  frontend tests (delimiter-owned extent, escape parity, unterminated span across terminators)
  and the `syntax::environment` tests (width-scaled duplicate spans for all eight terminators,
  the mis-slice's `UnterminatedRegex` consequence, and the accepted no-collision multiline
  form that recognizes a lexeme containing the terminator). Does not claim the splitter will
  grow lexeme awareness — multi-line raw regex is not a supported combined-source form, and
  the raw-syntax migration retires the shape. Counterexample over a documented contract.
- `authoring/resource-boundary.typ`: the grammar publication route's resource boundary —
  repeat validation that derived each repeated operand's full positional relation
  uncapped before the budgeted component gate, against the allocation-free structural
  fold that decides nullability and the first invalid repeat without deriving anything.
  The 448-rung discriminator carries the numbers (100,576 boundary memberships against a
  100,000-membership budget; 449 versus 0 eager frontier visits; 899 fold node visits),
  pinned natively by the grammar-route tests and their mutation record and cross-checked
  against an executed external Python nullability reference; deterministic operation
  counts, not timings, and the budgeted gate itself is unchanged.
- `authoring/shared-component-stages.typ`: the compilation route by stage — authored units or
  programmatic definitions, elaboration into the resolved source environment (where lexical-rule
  identity stays distinct from emitted-terminal identity), finite component construction over Unicode
  scalar positions, then the two linkings that stay separate because they answer to different position
  domains: the regular linking through the combined Thompson NFA and the bounded anchored dense DFA
  to the `GlobalScannerPlan` and `PYGSAN` document, the recursive linking through the per-rule machine
  networks to the `ParserPlan` and `PYGRUN` document. Conceptual arrangement of the shipped stages;
  the test-only scalar-predicate → UTF-8-byte bridge is a different route whose limits this registry
  records, and the figure deliberately does not draw it. It does not claim a merged linking — the full
  component position-compiler bridge is not
  shipped — and does not restate the common-source-AST/environment contract, which
  `authoring/common-component-pipeline.typ` owns.
- `representation/representation-boundaries.typ`: architecture view of the actual public API
  layers — independently authored inputs (grammar source → `ParserPlan`; `LexicalSpec` →
  `GlobalScannerPlan`), the per-input pipeline (input bytes → scanner tokens with exact spans
  → `ParserPlan::parse_observed` → terminal/component/outcome events), and the separate
  inspection/trace boundary (`ParserPlan::inspect` supplies canonical pilot states,
  transitions, base/final candidates and candidate-indexed static pi, which the generic parse
  observer does not include; runtime rho/origin/restoration, per-action backend trace and the
  full source-occurrence tree remain outside these views). Source spans and event identities
  are exact only where the actual API supplies them; a component reduction carries child
  arity, not every authored occurrence.
- `representation/source-authority.typ`: three separate newline/coordinate authorities and
  why none configures another — the description language's shared logical-line model (the
  Unicode newline set with CRLF coalesced) owns meta-language line tokens; each target
  language's own lexical description owns its newline semantics and syntactic layout; the
  editor coordinate map projects original UTF-8 byte spans onto protocol line/column
  coordinates counting CR, LF and CRLF only, independent of both languages' newline token
  policy. Verified against the current tree (core `cb687b9a`, 2026-12-13): the logical-line
  set and widths match `logical_lines` and its test battery, and the protocol CR/LF/CRLF
  line policy is `TextSourceMap`'s documented own-policy distinction. Does not claim a
  self-hosted meta-parser or that any projection is rendered by a public API. Conceptual
  target-state organization of shipped boundaries.
- `representation/one-language-many-uses.typ`: what one compiled description is usable for, with each
  use tinted by whether core owns it — recognition in both feature modes, typed diagnostics, opt-in
  structural observation and prepared queries, deployment without the generator, and inspection —
  against the downstream column (editor and visualizer architecture, incremental edit sessions,
  refactoring, application-owned semantic values, reusable language descriptions) that consuming
  repositories own. Source-backed on the core side: every core box names a public item; the
  `DOWNSTREAM` box names consuming repositories, not core claims. Does not imply parser-integrated
  context acquisition for contextual scanning, an editor-classification or semantic-predicate API,
  descendant query operators, or semantic values in core; `FEATURES.md` stays the status owner.
- `documentation/documentation-pipeline.typ`: how the documentation site is assembled and gated —
  maintained Markdown staged at repository depth, rustdoc for both documented feature modes under
  `-D warnings`, figures rendered by `docs/figures/scripts/build-typst-figures.sh` with links rewritten
  from `figures.tsv` rather than per-document knowledge, optional mdbook presentation over the same
  staged tree, and a link check failing on an unresolved target, a dangling heading anchor or a missing
  rendered figure. Source-backed by the stages of `scripts/docs/build-docs-site.sh` as they exist in
  this checkout. States explicitly that the pipeline publishes nothing, that `--skip-figures` (what CI
  uses) links the editable `.typ` sources because the pinned `typst 0.15.1` and the Fletcher package
  cache are not provisioned there, and that the hosted-figure retention question stays open until the
  publication model is settled.
- `techdoc-components.typ`: the canonical shared figure toolkit — palette, page frame,
  panels, the provenance stamp and the outcome tints every semantic figure uses. Owned by
  this repository alone; consumers import a pinned vendored copy, never a parallel source.

The two counterexample figures constrain how a diagnostic may be *phrased*; their
configurations are hand-built over the public decision and evidence rules, not captured
parses.

## Extending the inventory

Add the source, then add one tab-separated row to `figures.tsv`: kind (`figure` or
`library`), path, hyphen-separated output formats, and the string that must appear in this
document. Nothing else needs editing: the build renders exactly what the registry lists, the
check requires the produced artifact set to equal the registered set, and it fails if this
document stops naming a registered source. Rendered SVG, PNG and PDF output stays out of the
commit — the registry exists so no list is maintained twice, not so that generated files can
be tracked.

## Tooling choice

Typst is the source-first document/layout system for these figures: reusable style
components, code/data labels, versioned imports, local render, and direct SVG/PDF output.
[Fletcher 0.6.0](https://typst.app/universe/package/fletcher) supplies compact declarative
labeled node/edge diagrams. [CeTZ 0.5.3](https://typst.app/universe/package/cetz) was
evaluated in 2026-11 with a small procedural-layout prototype — a disposable
experiment, removed rather than maintained: its finer coordinate/anchor approach can suit a
bespoke railroad or source-origin diagram, but it is more verbose for ordinary directed
graphs, so it is not part of the maintained figure set. D2 would create a second source/runtime pipeline;
Graphviz was unavailable and not installed. The full evaluation record, including the
interactive consumer's graph-widget choices, lives in the consuming repositories' design
documentation. The sources pin exact package versions; the package pages above assert the
latest versions at time of research.

## Claim boundaries

These figures explain the public architecture; they are not machine output unless stamped
`GENERATED EVIDENCE`, and no figure here is a rendering of private research. Two standing
constraints apply when quoting them:

- A conceptual figure describes a construction the implementation may build differently; it
  cannot be quoted as a statement of shipped behavior, and a counterexample constrains how a
  diagnostic may be *phrased*, not what the runtime does on a given input.
- Experimental or test-only machinery named by a figure (for example the recognition bridge
  comparison) carries its recorded limits with it; citing the figure without the limits
  overstates the machinery.

## Hosted figure publication

Persistent figure hosting is deferred until the publication model is settled. Derive the
publishable asset set from the existing figure registry, retain editable Typst sources as
the authority, and exclude unregistered generated outputs. Publication must be an explicit
maintainer operation.

Revision-qualified image URLs are not durable merely because they contain a commit
identifier: replacing the deployed site can remove earlier assets. Any permanent
documentation embeds require a hosting and retention strategy that actually preserves those
revisions. Until then, tracked source links remain the durable reference — documentation
embeds in this repository reference the tracked `.typ` sources, never rendered assets.