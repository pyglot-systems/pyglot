# Pyglot

## Repository layout

```text
Cargo.toml
core/
```

## Semantic commentary

Maintain sufficient semantic and algorithmic commentary throughout complex implementations. Explain conceptual operations, semantic phases, motivation, invariants, identity domains, and correctness constraints rather than narrating mechanical code operations. The conceptual meaning should be understandable without reverse-engineering individual assignments, loops, and data structures. Apply this to new implementations and existing algorithms when substantially modifying them; comment density follows semantic complexity, not line count.

## Checks

```bash
cargo test --workspace
```

## Development and integration workflow

- Use `draft` as the development and integration branch.
- Develop independently where appropriate and integrate completed,
  reviewed changes continuously into `draft`.
- Prefer linear history and fast-forward integration where practical.
  Use merges when required to preserve meaningful history.
- Validate the integrated development revision, including relevant
  tests and cross-repository compatibility checks.
- Keep `main` as the accepted, validated project baseline.
- Promotion from `draft` to `main` is a separate, deliberate
  operation, not an automatic consequence of development integration.
- Do not rewrite published history or bypass branch protection.

## Publication boundary

This repository's instructions do not restate the publication policy. Agents
never publish, by any mechanism, on any bookmark: work ends at a local commit on
the development bookmark, followed by a receipt naming the bookmark, the current
remote revision and the proposed local revision. The user performs every push and
every promotion. The canonical policy lives in the assistant-context repository
documentation; this section is a pointer to it, not a second source of truth.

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
- Regularly integrate completed, reviewed work into the canonical
  local development line throughout a campaign. Do not accumulate
  independent branches or defer integration unnecessarily.
- Retire completed workspaces and obsolete local campaign bookmarks
  once their useful work is integrated, workers no longer depend
  on them and unique local material is preserved.
- Reconcile retained workspaces after history rewriting before
  resuming work.

### Execution and verification

- Execute substantial work packages autonomously, including
  implementation, testing, review, correction and integration.
- Prioritize engineering progress and the user's time. Minimize
  unnecessary user intervention and consolidate commands and
  repetitive procedures where practical.
- Escalate genuine blockers and consequential decisions rather
  than routine implementation choices.
- Keep disposable experiments, review exports and generated
  artifacts outside tracked repository content unless justified.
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
