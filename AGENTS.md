# Pyglot

## Repository layout

```text
Cargo.toml
core/
  src/recognizer/    # generator-free recognition execution: artifact identity, encode/decode,
                     # scanner-table walk, driver, observation evidence — the entire public
                     # surface surviving `default-features = false`
  src/syntax/        # authored-source frontends: combined text language, grammar DSL, lexer DSL
  src/lexer/         # lexical authoring, DFA construction, scanner policy and global plan;
                     # handwritten lexers as differential references (`lexer/reference/`)
  src/parser.rs      # `ParserPlan` construction and the authored-evidence fold
  src/graph/ src/machine_net/ src/pilot/   # graph modelling, NET construction, canonical ELR(1) pilot
  src/roles/ src/structural.rs             # authored role projection; structural documents and queries
  src/               # shared source coordinates (component/logical_lines/source_expr),
                     # json, source_map, misc, error taxonomies, oracle evidence
  tools/measure/     # measurement CLIs over stored plans and dispatch shapes (example targets)
  tests/ benches/    # crate-level regressions and maintained benchmarks
docs/
examples/
  runtime-artifact/           # producer: authors an artifact (generator capability)
  runtime-artifact-consumer/  # execution-only consumer, `default-features = false`
  runtime-artifact-build/     # build-script witness: host generator, execution target
```

Architectural boundary (evaluated against actual consumers, not convenience):
`core/src/recognizer/` is the recognition-execution domain: it decodes, validates and
executes already-authored artifacts and links no generator code — the only `generator`-gated items in
that module tree are the `ScannerRow` carrier, its constructor and the single
`encode_scanner_table` producer route, and anything else generator-gated there is a
defect; at
`default-features = false` the `recognizer` module is the crate's whole public surface.
That is a statement about one domain, not a definition of the rest: *generator-free* is a
capability a module happens to have, never a domain a module belongs to, so do not file a
module under `recognizer/` because it compiles without the generator. The generator-side
domains are named for their own semantic authorities — `syntax` (authored-source frontends),
`lexer` (lexical authoring and scanner-policy construction), `parser` (`ParserPlan`
construction), `graph`/`machine_net`/`pilot` (graph modelling, NET construction and the
canonical ELR(1) pilot), `roles`/`structural` (authored projection and structural
documents). Within that set, `core/src/structural.rs`, `core/src/roles/mod.rs` and
`core/src/roles/grammar.rs` are downstream library machinery (structural documents/schemas,
query preparation and matching, authored role projection) and are not part of ELR
recognition. The producer/decoder seam inside the execution domain is explicit: the lexical
extractor in `core/src/lexer/plan.rs` reports observed automaton facts to the recognizer's
single route `encode_scanner_table`, which alone packs the wire columns and proves its output
by decoding it, so the generator never builds artifact fields and the recognizer compiles no
derivation code; both deployed formats share one private wire layer
(`core/src/recognizer/wire.rs` — the checked cursor, the checked writer, the allocation
bounds) while framing and canonicalization stay with each format's owner. Dependency
direction is one-way: generator-side modules import execution-domain items, never the
reverse. All of it ships inside the same `pyglot` package as the generator, whose capability
is the additive `generator` Cargo feature (enabled by `default`); `pyglot` at
`default-features = false` is the generator-free execution build, and that minimal
dependency graph — not a package split — is what enforces the boundary. A host-side generation step (build script or
producer tool) depends on the package with the `generator` feature; the target that
runs already-authored artifacts depends on it without default features. Production
recognition runs through one canonical ELR(1) executor shared by both feature modes;
feature-gated engines are differential evidence against it, never a second production
parser or a mode switch.
Higher-level applications (recipes, query editors, visualizers, editor
adapters) belong in consuming repositories; do not move them into core merely
because they are useful. Reusable extraction requires demonstrated
independent consumers and a sensible API boundary.

## Technical figure ownership

Editable Typst figures are owned per repository according to what a figure
illustrates:

- `pyglot` (this repository): public fundamental architecture, algorithms,
  implementation contracts, representation boundaries, mathematical
  explanations and API illustrations. Registered under `docs/figures/`.
- `pyglot-examples`: application-specific illustrations, tutorials,
  editor/visualizer architecture and external-consumer workflows.
- `pyglot-languages`: language-specific illustrations belonging to reusable
  language descriptions.
- `nonpublic research repository`: potentially original or reserved research, unpublished
  candidate mechanisms, private experiments and scientific figures.

Disclosure eligibility stays unresolved until classified: a figure whose
publication status is unknown defaults to private and remains in
`nonpublic research repository`. Never introduce private-repository references into public
documentation. Corrections to an existing figure belong to the change that
already owns that figure; there is no second owner for a figure.

The source-only policy, registry, provenance stamps and per-figure claim
inventory are defined in [`docs/figures/README.md`](docs/figures/README.md),
the canonical owner of this convention in the core repository.

## Semantic commentary

Maintain sufficient semantic and algorithmic commentary throughout complex implementations. Explain conceptual operations, semantic phases, motivation, invariants, identity domains, and correctness constraints rather than narrating mechanical code operations. The conceptual meaning should be understandable without reverse-engineering individual assignments, loops, and data structures. Apply this to new implementations and existing algorithms when substantially modifying them; comment density follows semantic complexity, not line count.

Preserve substantive implementation understanding while it is available: before completing a subfeature, handing work to another agent, retiring a workspace, or losing the working context, capture algorithmic intent, representation choices, subtle invariants, correctness constraints, counterexamples, and important negative knowledge where a future maintainer could not cheaply reconstruct them. The scope covers all substantial work of the session's lifetime, not only the current campaign, including knowledge recovered from worker reports and design evidence. Verify recovered understanding against the current implementation before writing it down; comments state current semantics only, established guarantees stay distinguishable from hypotheses, and public/private knowledge boundaries apply. This is preservation at subfeature checkpoints, not a mechanical repository-wide pass, and it must not interrupt productive implementation.

A worker's completion report names where that preserved knowledge now lives: the
implementation comments and contracts, and the canonical documentation, design,
research or test owner updated, with paths and the change ids carrying the update,
or an explicit statement that nothing needed recording and why. Knowledge that is
merely understood, or merely narrated in the report, is unpreserved: a report is a
pointer to preservation, never the preservation itself.

Proxy metrics are not evidence of any of this. Comment counts, comment-to-code
ratios, documentation line counts, coverage percentages and files-touched totals
must not be used as review or completion substitutes, targets or incentives; they
reward padding and penalise the concise statement of a hard invariant. Review reads
content: whether a capable maintainer learns the invariant, the semantic phase, the
identity domain, the rejected simplification and the limitation, and where the
executable evidence lives.

## Checks

```bash
cargo test --workspace
cargo test --workspace --features pyglot/legacy-elr1-reference
cargo test -p pyglot --no-default-features --lib --tests
```

The default suite exercises the production prepared runtime. The explicit
`legacy-elr1-reference` suite additionally runs direct-engine ELR differential
and implementation-reference integration tests; that feature is never enabled by
default and does not provide a production parser facade. The third command builds
and runs the generator-free configuration — the same executor, artifact decoding
and execution evidence, with the `generator` capability and its dependencies
compiled out — so the minimal feature mode stays an exercised build contract rather
than an untested claim. Generator-gated test targets declare
`required-features = ["generator"]`; the execution-only target declares none and
therefore runs in both modes.

## Development and integration workflow

- Use `draft` as the development and integration branch.
- Develop independently where appropriate.
- Integrate useful, coherent, reviewed and sufficiently verified development
  increments regularly, even when the overall feature is not yet complete.
  Continue subsequent development after integration. Maintain an advancing
  common development branch containing the best coherent current
  implementation. Verify the combined state after each integration. The
  coordinator is responsible for integration, not the user. Distinguish
  integration readiness, feature completeness and release readiness.
- Prefer linear history and fast-forward integration where practical.
  Use merges when required to preserve meaningful history.
- Validate the integrated development revision, including relevant
  tests and cross-repository compatibility checks.
- Keep `main` as the accepted, validated project baseline.
- Promotion from `draft` to `main` is a separate, deliberate
  operation, not an automatic consequence of development integration.
- Do not rewrite published history or bypass branch protection.

## Publication boundary

The publication rules apply to every local development bookmark. Agents
never publish, by any mechanism, on any bookmark: work ends at a local commit on
the development bookmark, followed by a receipt naming the bookmark, the current
remote revision and the proposed local revision. The user performs every push and
every promotion. These rules apply independently of any external workflow configuration.

### Publication-quality history

Recovery and checkpoint commits are legitimate locally: they preserve unique
unfinished work whose only other copy is a working tree, such as unsnapshotted
content in a workspace left behind by an interrupted worker or a stale recorded
working copy. Their messages may name the recovery route and the temporary
workspace, because that is exactly what a maintainer reconciling the recovery needs.

They are not publication-quality commits. The intended publication ancestry
describes engineering content only — functionality, algorithms, architectural
decisions, correctness fixes and verification — and says nothing about agent
interruptions, previous agent sessions, temporary campaign workspaces, private
recovery paths or administrative coordination. Keep recovery evidence separate from
the commits meant for publication ancestry so that cleanup selects commits rather
than reconstructs lost history, and let the maintainer perform that cleanup: agents
prepare coherent, technically meaningful changes and do not rewrite, squash, rebase
or abandon existing history.

Durable technical knowledge, including negative results, belongs in the canonical
documentation, tests and implementation commentary, never only in a recovery commit
body: a recovery commit may be dropped during cleanup, and knowledge stored only
there is lost with it.

## Engineering practices

### Implementation quality

- Add semantic comments near non-obvious implementation details
  to explain reasoning, invariants, assumptions, algorithmic
  choices, correctness conditions and subtle interactions.
- Match comment density to conceptual complexity. Explain complex
  algorithms within their implementation, not just in introductory
  documentation. Avoid narrating obvious operations or repeating
  what the code already expresses. Keep comments accurate.
- Prefer simple, maintainable designs. Introduce abstractions,
  dependencies and infrastructure only for justified needs.
- Keep repositories curated. Remove obsolete implementations,
  redundant files and superseded documentation. Preserve valuable
  knowledge and evidence, not unnecessary artifacts or exact
  historical implementations.
- Extract, improve and consolidate useful portions of existing work.
  Extend canonical implementations and documentation rather than
  creating competing versions.

### Feature completion, documentation and discoverability

Implementation, verification, documentation, examples and discoverability are
integral parts of feature completion, not a later phase.

- For meaningful features and independently usable subfeatures, update the
  applicable user-facing, API, CLI, configuration and architectural
  documentation: what the feature does, how to use it, when it is
  appropriate, and its limitations.
- Provide representative runnable examples or practical usage workflows
  where appropriate, preferably executable and covered by regression tests
  so documented behavior cannot go stale. Add diagrams or figures only where
  they materially improve understanding; prefer editable Typst sources for
  authored figures. Never commit generated figure renderings (SVG, PNG,
  PDF) or generated-output branches; commit figure sources, rendering
  scripts and dependency specifications, and generate outputs into ignored
  build directories. Persistent hosted-figure infrastructure is a deferred
  post-promotion task.
- Document important assumptions, invariants, trade-offs, design rationale
  and unresolved issues in the owning design documentation.
- Keep capabilities discoverable from the README and documentation index.
  Maintain a capability overview distinguishing implemented, integrated,
  verified, experimental and planned functionality.
- Keep documentation proportional to the change; extend existing canonical
  documentation instead of creating redundant new documents. Close
  significant documentation gaps in existing functionality retrospectively
  at integration milestones.
- For research and performance work, preserve reproducible experiments,
  commands, environment information, results and primary literature
  references.

Parsing and language-infrastructure specifics:

- For language features, document syntax, semantics, supported cases,
  limitations and representative grammar/input examples.
- For parsing and scanning algorithms, document invariants and give precise
  scientific credit in the implementing module documentation and canonical
  algorithm documentation: the actual primary literature (correct authors,
  title, year, venue, stable DOI or source link, relevant section/theorem or
  algorithm number), the verified correspondence class — faithful
  implementation, adaptation, inspiration, or comparative/reference use —
  with meaningful differences, assumptions, unsupported cases and outstanding
  proof obligations, principal foundations discoverable from the README.
  Similar terminology or similar results do not establish implementing a
  published algorithm, and established mechanisms get no originality claim.
  Attribution is distinct from licensing/NOTICE obligations. Canonical rule:
  the shared implementation-quality doctrine, "Scientific attribution and
  literature correspondence". Detailed literature analysis and novelty
  assessment stay in the nonpublic research owner. An infrastructure slice
  does not constitute a completed parser integration or a complete
  published-algorithm implementation; do not claim otherwise.
- For grammar engineering and structural transformations, distinguish
  recognition, lexical arbitration, structural shape, semantic events,
  source provenance and diagnostic preservation.
- For runtime optimizations, provide reproducible measurements with
  equivalent execution boundaries and distinguish measured improvements
  from theoretical expectations.

### Supplied knowledge and designs

Treat supplied research, brainstorming results, technical supplements,
implementation proposals, algorithms, documentation drafts, examples and
experimental evidence as substantive engineering inputs. Read and reuse them
instead of repeating the research or reconstructing developed proposals. When
delegating, transfer the concrete knowledge, design details, code, examples,
constraints and acceptance criteria to the implementing worker instead of
reducing a rich proposal to an abstract assignment. Preserve useful supplied
knowledge, including research candidates and negative results that are not
immediately implemented, in their canonical owner. Supplied designs may be
corrected or improved based on source evidence, implementation experience or
better alternatives; distinguish established requirements from exploratory
proposals.

### Continuity across compaction and replacement

Context compaction, worker retirement, session replacement and archiving of supplied
material do not cancel outstanding accepted work, and an archived package is
transport, never evidence that its requested functionality shipped. Before moving
past a substantial checkpoint or archiving material, keep genuinely outstanding
accepted work discoverable through the durable task/roadmap mechanism, with its
design path, dependencies, evidence and completion criterion. After any context
loss, recover from the durable roadmap/inbox state, live worker/workspace state and
the actual integrated revisions, and reread the relevant original design sections and
executable evidence before new dispatch or completion decisions — focused on the
active milestone, not a historical-corpus rescan. Green tests, a documentation
commit, a worker report or an archive alone do not close a broader milestone.
Canonical rule: the assistant-context delegation and live-steering operations doc,
"Continuity across compaction and replacement".

### Research integrity and disclosure

Canonical rule: the shared evidence-and-experiment doctrine, "Auditability of
substantive technical claims" and "Disclosure is separate from correctness".
Locally enforceable:

- Label definitions, established results, own derivations (with open proof
  obligations), conjectures, design hypotheses, source observations and
  executed evidence as such in code comments, docs, commit bodies and
  figures; carry notation, assumptions, scope and open obligations across
  handoffs and compaction; before treating a model result as a production
  correctness invariant, demonstrate native correspondence; correct
  overstrong inherited claims at the canonical owner — inherited
  contributions are not exempt.
- New research mechanisms and their revealing assets (proofs, conjectures,
  alternative algorithms, revealing figures, experiments) belong to the
  authorized nonpublic research owner until explicit maintainer publication
  authorization; proven does not mean approved, and pushing a public draft
  is not publication authorization. Ordinary public contracts and examples
  may cover already-authorized behavior only.
- Prefer durable queued contributions consumed at integration checkpoints;
  interrupt running work only for consequential current divergence, risk or
  a concrete blocker.

### Commits

- Organize commits into semantically coherent, reasonably substantial units: a
  complete capability, an independently meaningful subfeature, a correctness fix,
  an architectural improvement or a substantive research result. Keep the
  implementation, its tests, its documentation and any contract changes together
  when they form one semantic unit. A boundary follows meaning, not an individual
  tool action, a small edit, elapsed time or an arbitrary implementation step.
- Corrections found while implementing and verifying a not-yet-finalized
  capability belong to that capability's commit, rather than to a succession of
  feature/fix/test/docs commits; independently useful correctness fixes and
  reusable subfeatures stay separate commits even when small. Avoid both
  excessive fragmentation and monolithic unrelated commits.
- Integrate early at coherent semantic dependency boundaries. A foundational
  correctness fix or a reusable subfeature is not held back until an unfinished
  milestone completes, and integration never implies publication.
- Use Conventional Commits with an informative summary line,
  a blank line and a substantive bullet-point body.
  Trivial changes may use a summary line alone.
- Explain important changes, motivation, design decisions,
  correctness properties, verification and limitations where
  relevant. Avoid boilerplate.

### Integration and workspace lifecycle

- Parallel implementation uses a workspace of this repository's canonical colocated
  checkout rather than a second clone: `jj workspace add <destination> --name
  <worker> -r <base>`, with the base the work starts from named in the assignment.
  Workspaces share one store, so every change, change id and bookmark is visible to
  the coordinator without a fetch and integration stays a local bookmark move plus
  verification of the combined tree.
- Verify shared-store identity before accepting an implementation location:
  `jj workspace list` in this repository, and `git -C <destination>
  rev-parse --git-common-dir` resolving to this repository's own git directory. A
  directory failing the check is an independent repository needing explicit
  reconciliation, not a workspace.
- A shared store shares history and bookmarks: a workspace gives a separate working
  copy, not write isolation or authority. Write scope is claimed explicitly, and one
  worker's history rewrite is visible from every workspace.
- An independent clone is exceptional and never an implicit implementation
  repository: record its purpose, the route by which its commits reach the
  development bookmark, and what removes it once preserved. Mechanisms that genuinely
  fit better (another machine, another filesystem, container checkouts) remain
  supported under the same recording duty.
- Integration accepts knowledge as well as behaviour: semantic commentary and
  canonical knowledge preservation are assessed alongside correctness, behavioural
  tests, performance, dependency compatibility and repository hygiene, and missing
  knowledge is corrected before integration or assigned explicitly rather than
  absorbed silently. Green tests are not completion.
- Retire a workspace only after its content is demonstrably preserved on the
  development bookmark, or explicitly abandoned with a recorded rationale, with
  untracked campaign evidence and unique changes accounted for first.
- Coordinators own integration ordering, dependency coordination,
  conflict resolution and combined verification.
- Resolve outstanding development work by integrating useful changes or
  discarding superseded, redundant or unsuccessful implementations.
  Preserve valuable findings, including negative research results, in
  their appropriate canonical documentation and tests. Do not retain
  obsolete branches, bookmarks, workspaces, clones or recovery artifacts
  by default. Temporary retention requires a concrete purpose and an
  explicit removal condition or deadline. Review and remove temporary
  development artifacts once their purpose has been fulfilled. The
  coordinator is responsible for completing this cleanup as part of
  integration, while preserving unique useful work and respecting
  existing safeguards.
- Reconcile retained workspaces after history rewriting before
  resuming work.
- `jj new` records the current working copy into `@` instead of carrying
  uncommitted changes into the new child. Commit the unit before running
  `jj new`, and never run it while uncommitted work sits in a change that
  has already been integrated: that silently amends integrated content,
  rewrites its commit id for every other worker, and leaves `@` pointing
  underneath the work it was meant to start. Correct order is describe,
  `jj workspace update-stale`, `jj new`, confirm `@` is one's own fresh
  change, then edit.
- Abandon only changes one authored in one's own workspace, and resolve the
  target before abandoning: show its description, its parent and which workspace
  points at it. Change ids are global across a shared store, so an abbreviated
  id typed from another workspace can name a different worker's change, and an
  unnamed working change carries no description to reveal that in the command
  echo. A rollback of a broken snapshot likewise removes one change at a time by
  resolved id: it is not a way to move a bookmark back over everything above a
  position, because the changes in between belong to other workers and are not
  part of the broken state.
- Verify ancestry before moving the draft bookmark: the destination must be a
  descendant of the commit the bookmark currently names. A move to a sibling does
  not fail, it silently drops every change reachable only from the old tip, and
  those changes stay alive in the store with their worker's workspace pointing at
  them, so nothing errors and the omission is visible only when someone re-reads
  the history and finds a described unit missing. This is the same mistake as
  rewinding past another worker's finished work, reached from the integrating side.
- Do not abandon the working copy immediately after moving the bookmark onto it. After
  `jj bookmark set draft -r @`, the working copy *is* the integrated tip, so abandoning
  `@` removes the commit the bookmark names and leaves the bookmark recorded as deleted.
  Open the next unit with `jj new`, and abandon only a change that is empty
  (`jj diff -r @ --stat` reports nothing), carries no description and is named by no
  bookmark.
- `jj restore <path>` restores from `@-`, the parent, not from `@`. Run against a working
  copy that holds the edit under inspection it silently reverts that edit. Recover a
  wrongly reverted file by restoring it `--from` the described change that holds the
  wanted content, then re-verify the file; do not retype the content from memory.
- Re-check topology after rebasing onto a bookmark that other work is advancing. Rebasing
  one change while `@` is its descendant, or targeting a bookmark expression that moves
  during the command, can strand the working copy on the abandoned line while the
  bookmark has already moved on. Confirm `@`'s parents and the bookmark position after
  each rebase, and reconcile with `jj workspace update-stale` before editing.

### Test-suite performance

Test-suite performance is part of implementation quality. Keep the normal
build and test feedback cycle fast. Measure test execution and compilation
costs when introducing substantial tests or noticing slow verification.
Investigate disproportionate costs rather than allowing them to accumulate.
Prefer small discriminating fixtures, shared immutable preparation,
deterministic operation-count assertions and inexpensive boundary tests.
Separate genuinely expensive stress tests, exhaustive experiments and
benchmarks from the frequent development test suite, while retaining
documented execution and appropriate verification coverage. Never improve
test performance by silently weakening correctness assertions or removing
valuable coverage.

### Technical communication

Source code, technical documentation and commit descriptions should
communicate substantive engineering knowledge: algorithms, semantics,
architectural decisions, invariants, motivation, verification, limitations
and usage. Keep internal coordination, administrative classifications,
publication-approval procedures and temporary workspace references out of
public-facing technical material. Preserve necessary operational policies in
their appropriate instruction or workflow documentation.

### Execution and verification

- Execute substantial work packages autonomously, including
  implementation, testing, review, correction and integration.
- Prioritize engineering progress and the user's time. Minimize
  unnecessary user intervention and consolidate commands and
  repetitive procedures where practical.
- Escalate genuine blockers and consequential decisions rather
  than routine implementation choices.
- Keep disposable experiments, review exports and generated
  artifacts outside tracked repository content. Generated documentation
  and figure artifacts are never tracked, including on generated-output
  branches; legitimate original assets and required source fixtures are
  distinguishable from generated renderings and remain permitted.
- Verify correctness, repository boundaries and unintended changes
  before finalizing or integrating commits.
- Distinguish verified results from assumptions and unverified
  claims. Report remaining limitations.

### Publication authority

- Agents may implement, review, integrate and commit locally.
- Never push or otherwise publish repository changes remotely,
  directly or indirectly, regardless of repository visibility,
  branch name or whether the operation is fast-forward.
  Publication belongs exclusively to the user.
- Do not rewrite finalized history without explicit user
  authorization. Refining unfinished working changes and
  coordinated integration through new commits are permitted.

## Repository hygiene

- Retain durable implementations, tests, maintained benchmarks and
  technical knowledge, not chronological development activity.
- Distill investigations into findings, rationale, correctness arguments,
  limitations, negative results and reproducibility information.
  Update existing documentation by technical responsibility.
- Keep raw logs, transcripts, benchmark dumps and temporary experiments
  outside version control.
- Do not introduce APIs, features or duplicate implementations solely
  to support temporary experiments.
- Preserve still-valid semantic and algorithmic commentary when modifying
  code, including invariants, identity domains and correctness constraints.

## Architectural judgment

- Prefer coherent solutions at the appropriate abstraction boundary over
  workarounds around existing APIs or implementation constraints. Repair the
  implementation that actually owns the semantics — its data structure,
  invariants and interface — instead of adding surrounding wrappers, adapters
  or application-layer compensations that reimplement what the owner should
  provide; repeated consumer-side workarounds around one owner are evidence
  that the owner's interface is the defect.
- Adjust visibility, interfaces and abstractions when justified; do not
  duplicate functionality or introduce infrastructure merely to avoid
  modifying existing code.
- Do not confuse redundant production implementations with independent
  verification implementations. Handwritten oracles, generated-versus-handwritten
  differential pairs and feature-gated reference paths are evidence, not
  duplication: relocating a domain API (for example JSON value semantics)
  moves the API, not its oracle or its lossless semantic fixtures. Before
  consolidating implementations, assess which semantics and failure modes the
  independent counterpart actually verifies; never make an oracle depend on
  the implementation it verifies merely to remove apparent duplication.
- Understand the rationale and invariants of existing designs before
  changing them. Preserve valuable implementations and optimizations.
- Keep architectural changes proportionate to the problem. Validate
  affected semantic contracts, correctness and performance rather than
  assuming a redesign is an improvement.

### Architectural design principles

Optimize for coherent, powerful, independently usable and composable software with comprehensible interfaces and justified implementation complexity.

- **Semantic correctness:** Preserve meaningful semantics, invariants, identity domains and correctness guarantees. Architectural simplification must not silently weaken them.
- **Composability:** Enable independently useful capabilities to be combined and substituted under explicit compatibility contracts.
- **Separation of mechanism and policy:** Preserve consumer control over application-specific decisions, including persistence, acquisition, interpretation and deployment.
- **Information hiding:** Expose meaningful capabilities while encapsulating internal algorithms, representations and invariants.
- **Directness:** Implement functionality at its actual semantic owner rather than introducing unnecessary surrounding machinery.
- **Single semantic authority:** Consolidate redundant production implementations while preserving genuinely independent verification and justified specialization.
- **Progressive disclosure:** Make ordinary tasks straightforward while keeping advanced capabilities accessible without artificial restrictions.
- **Cost transparency:** Make significant preparation, allocation, retention and execution costs understandable and controllable where useful.
- **Evidence-driven abstraction:** Introduce abstractions, generalizations and extension points for established semantic needs or sufficiently justified anticipated requirements, not architectural symmetry or speculative flexibility.
- **Scientific and engineering integrity:** Distinguish established results, adaptations, hypotheses, assumptions and executed evidence. Give precise attribution and verify consequential claims.

These principles are complementary design objectives, not a mechanical checklist. Resolve conflicts through architectural judgment grounded in actual requirements, correctness, usability, maintainability and measured costs.

Primitive-first decomposition, deduplication, modularization, laziness and generalization are possible means of achieving these objectives, not objectives in themselves. Prefer deep semantic modules, coherent interfaces and the simplest sufficient implementation.

Challenge existing architectural decisions, including previously accepted designs, when substantive evidence or better reasoning warrants reconsideration. Preserve valuable capabilities and knowledge rather than unnecessary historical structures.

Apply these principles during ordinary design, implementation and review. Do not initiate a separate architecture or documentation campaign solely to enforce them.

### Public API: semantic primitives and composable language infrastructure

Pyglot is a reusable language-infrastructure library, not a mandatory language-description format or application framework. Expose supported semantic operations at meaningful boundaries: programmatic regular-language and grammar/network construction, validation and generation, reusable executable products, independent token acquisition and parser execution, observations, artifact encoding/decoding, and independently useful structural operations. A caller must be able to replace the authored lexer/grammar frontend, supply its own graph or token source, reuse generated data, and choose its own persistence or downstream interpretation without going through an unrelated default workflow. The native authored syntax and high-level text-language constructors are valuable conveniences that use the same semantic authority, not prerequisites for using the library.

Provide the smallest coherent public interface that retains these capabilities. Prefer validated immutable products and direct constructors over public implementation internals, duplicated semantic authorities, artificial source/byte round trips, wrapper combinations or speculative factory frameworks. Preserve genuine distinctions: authored source versus resolved topology, terminal versus component identity, actual end-of-input versus a terminal named EOF, source versus target coordinates, recognition versus optional observations, and executable artifact loading versus regeneration from grammar data. Missing authored evidence must remain missing rather than be fabricated for programmatic inputs. Application-specific file paths, cache policies, CLI protocols, semantic values and editor integration belong to consumers; optional helpers may compose the core primitives but must not be exclusive entry points.

Simplification must not silently narrow the supported language, lose meaningful error/provenance information, disable independently useful capabilities, or worsen performance. Make deliberate trade-offs explicit and verify affected consumers. Keep one maintained production driver per parser family, and do not add another engine merely to support a different frontend, deployment path or convenience API. Share machinery across families only when the semantics and costs justify it.

Composability takes precedence over mechanical primitive-first decomposition. Provide direct access to meaningful semantic products and operations without requiring callers to orchestrate private construction phases. A complete validated generator or executor is itself a legitimate primitive. Keep intermediate representations private unless independently useful and supportable. Preserve ergonomic default workflows that compose the same authoritative operations, and distinguish explicit compatibility requirements from unnecessary coupling. Internal stages need not become public modules or materialized intermediate products. Establish new extension points through actual language/consumer needs and discriminating examples; do not require multiple duplicated consumers before exposing an already established semantic boundary. Favor semantic correctness, useful expressiveness, understandable API contracts and measured costs over symmetry, wrapper count, line count or unconditional deduplication.

Document the stable intended entry points, their capability requirements, identity/lifetime contracts, limitations, and representative usage in rustdoc and the owning guides. Maintain a small runnable default-language tutorial, a programmatic-construction example independent of the authored frontend, and a generator-free deployment example in this repository. Larger application demonstrations belong in the examples collection; language-specific descriptions and conformance belong in the language collection. Link these from the core README. Keep public documentation aligned with the actual implemented and approved functionality; use private research owners for unapproved mechanisms. Update examples and documentation with the implementation, without retaining obsolete API layers solely to preserve old tutorial text.
