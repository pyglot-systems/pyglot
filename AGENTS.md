# Pyglot

## Repository layout

```text
Cargo.toml
core/
```

Architectural boundary (evaluated against actual consumers, not convenience):
`core/src/structural.rs`, `core/src/roles.rs` and `core/src/grammar_source/roles.rs`
are downstream library machinery (structural documents/schemas, query
preparation and matching, authored role projection) and are not part of ELR
recognition. `core/runtime` is the standalone recognition runtime consuming
validated serialized artifacts and does not link the generator.
Higher-level applications (recipes, query editors, visualizers, editor
adapters) belong in consuming repositories; do not move them into core merely
because they are useful. Reusable extraction requires demonstrated
independent consumers and a sensible API boundary.

## Semantic commentary

Maintain sufficient semantic and algorithmic commentary throughout complex implementations. Explain conceptual operations, semantic phases, motivation, invariants, identity domains, and correctness constraints rather than narrating mechanical code operations. The conceptual meaning should be understandable without reverse-engineering individual assignments, loops, and data structures. Apply this to new implementations and existing algorithms when substantially modifying them; comment density follows semantic complexity, not line count.

Preserve substantive implementation understanding while it is available: before completing a subfeature, handing work to another agent, retiring a workspace, or losing the working context, capture algorithmic intent, representation choices, subtle invariants, correctness constraints, counterexamples, and important negative knowledge where a future maintainer could not cheaply reconstruct them. The scope covers all substantial work of the session's lifetime, not only the current campaign, including knowledge recovered from worker reports and design evidence. Verify recovered understanding against the current implementation before writing it down; comments state current semantics only, established guarantees stay distinguishable from hypotheses, and public/private knowledge boundaries apply. This is preservation at subfeature checkpoints, not a mechanical repository-wide pass, and it must not interrupt productive implementation.

## Checks

```bash
cargo test --workspace
```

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
- For parsing and scanning algorithms, document invariants, primary
  literature correspondence, adaptations, differences from published
  algorithms and outstanding proof obligations. An infrastructure slice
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

### Commits

- Organize commits into coherent, reasonably sized engineering
  units. Complete the associated implementation, testing, review,
  corrections and documentation before finalizing each unit.
- Avoid microcommits for intermediate attempts or minor corrections
  belonging to the same unfinished change. Avoid oversized commits
  combining unrelated changes.
- Use Conventional Commits with an informative summary line,
  a blank line and a substantive bullet-point body.
  Trivial changes may use a summary line alone.
- Explain important changes, motivation, design decisions,
  correctness properties, verification and limitations where
  relevant. Avoid boilerplate.

### Integration and workspace lifecycle

- Use isolated workspaces for parallel development where needed.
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
