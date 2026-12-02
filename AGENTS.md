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
