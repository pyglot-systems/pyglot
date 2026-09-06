# Pyglot

Pyglot is a Rust project for parser and compiler development.

## Workspace

```text
Cargo.toml
core/
```

## Checks

```bash
cargo test --workspace
```

## Backend Research

The parser backend comparison harness is an internal experiment, not a public
backend selector. Run its tests with:

```bash
cargo test -p pyglot --features backend-bench
```

For bounded Criterion measurements:

```bash
cargo bench -p pyglot --features backend-bench --bench parser_backend -- --noplot
```

The harness separates canonical construction from derived LR/ELR artifacts and
labels the direct compact path as a canonical-backed reference. Its timings and
state counts are workload-scoped evidence, not general performance or
minimality claims.
