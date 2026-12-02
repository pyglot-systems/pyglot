# Pyglot

Pyglot is a Rust toolkit for generating lexical scanners and deterministic parsers directly from authored language specifications. Its native EBNF architecture retains grammar structure in recursive machine networks, providing a source-aware foundation for parsing, diagnostics, semantic processing and language tooling.

## At a glance

- **Native EBNF** — generate directly from recursive per-rule machine nets without expanding authored repetition and alternatives into synthetic BNF productions.
- **Source-aware grammar architecture** — retain authored rule and occurrence identities and source correspondence across supported lowering, with source-attributed diagnostics.
- **Deterministic parsing** — construct canonical ELR(1) control over transition networks and classify shift/reduce, reduce/reduce and convergence conflicts.
- **Declarative lexical analysis** — combine regular-language rules with maximal-munch selection, explicit dominance and static determinism validation.
- **Inspectable language infrastructure** — inspect generated pilot states, transitions, candidates and lookahead; observe source-facing terminal reads and component reductions.
- **Composable plans** — reuse generated scanners and parser plans independently, accept interchangeable token sources, and define semantic processing in the application.

See [FEATURES.md](FEATURES.md) for examples and the implemented capability reference. Source-facing structural views and queries are also available through `pyglot::structural`; their scope and contracts are described there.

## Pipeline

```text
EBNF grammar source ──> parse and resolve ──> recursive machine net
                                                │
                                                v
lexical source ──> LexicalSpec ──> scanner plan   ELR(1) construction
                                       │                │
                                       v                v
                                GlobalScanner ──> TokenSource ──> ParserPlan
                                                                  │
                                                    parse events / semantic fold
```

Scanner and parser generation are separate: a scanner emits parser-terminal identities, and a parser consumes any compatible `TokenSource`. The [architecture guide](ARCHITECTURE.md) describes the current representations, contracts, limitations, and evidence in more detail. Standalone consumer programs and tutorials are collected in [pyglot-examples](https://github.com/pyglot-systems/pyglot-examples).

## Scientific foundations and implementation

Pyglot implements algorithms in an established transition-network parsing tradition. The papers below explain the scientific foundations and provide useful algorithmic comparisons; Pyglot is an independent Rust implementation, not a formal verification of the cited constructions.

- Luca Breveglieri, Stefano Crespi Reghizzi, and Angelo Morzenti, [“Parsing Methods Streamlined”](https://arxiv.org/abs/1309.7584), arXiv:1309.7584v1 (2013). The paper develops ELR(1), ELL(1), and Earley-style parsing methods over recursive finite-machine representations of EBNF. It is the principal theoretical reference for Pyglot’s graph-native EBNF/ELR design.
- Angelo Borsotti, Luca Breveglieri, Stefano Crespi Reghizzi, and Angelo Morzenti, [“Fast Deterministic Parsers for Transition Networks”](https://doi.org/10.1007/s00236-017-0308-3), *Acta Informatica* 55 (2018), 547–574. This work develops deterministic ELR(1) parsing directly over transition networks and treats convergence conflicts and variable-length reduction handles. Pyglot addresses these concerns in its own pilot construction, runtime origin tracking, and regression tests; that correspondence is not a claim to reproduce the paper’s implementation or performance results.

Published parsing methods and Pyglot-specific engineering are distinct: the references establish algorithmic context, while this repository supplies Rust grammar and lexer frontends, source-aware transformations, validated reusable plans, runtime semantics, diagnostics, examples, and executable comparisons.

## Try Pyglot

Install Rust with [rustup](https://rustup.rs/) and clone this repository. The checked-in [`rust-toolchain.toml`](rust-toolchain.toml) selects the required toolchain. From the repository root:

```sh
printf '{"project":"Pyglot","valid":true,"values":[1,null]}' \
  | cargo run --quiet -p pyglot --example json-parse
```

The public `pyglot::json::parse` example runs the checked-in grammar through the internal handwritten JSON lexer and generated ELR(1) parser, then builds a value using reduction events. The handwritten lexer is an internal reference, not a caller-facing scanner API. The example prints Rust `Debug` output, not serialized JSON. The value representation retains exact number and string spellings, decoded UTF-16 code units, object-member order, and duplicate names.

## Integrate into your toolchain

The [examples workspace](https://github.com/pyglot-systems/pyglot-examples) is a standalone external consumer. Its calculator demonstrates scanner/parser composition, semantic observation, and byte-span errors:

```sh
git clone https://github.com/pyglot-systems/pyglot-examples.git
cd pyglot-examples
cargo run --locked -p calculator -- "2 + 3 * 4"
```

Expected output is `14`. That workspace pins Pyglot to a reviewed revision in its manifest and lockfile; no local core checkout is required once the pin is publicly available.

## Build a language

Start with the external [grammar lab](https://github.com/pyglot-systems/pyglot-examples/tree/main/crates/pyglot-lab): check its recursive parentheses grammar, then edit the grammar or scanner rules and parse a sample. Its commands expose plan generation, token names and UTF-8 byte spans, and source-facing reductions. The grammar and lexer frontends remain separate; this is not a combined self-identifying `.pyglot` format.

## Explore the capabilities

Pyglot combines authored grammar structure, generated scanner and parser plans, source-facing observations, reusable artifacts, and executable correctness evidence. The [feature guide](FEATURES.md) walks through these capabilities with concrete grammars, API examples, and links to the implementation and tests. The [architecture guide](ARCHITECTURE.md) records the representation boundaries and behavioral contracts; [benchmarks](BENCHMARKS.md) document measured workloads and their limits.

## Maturity

Pyglot is an active experimental system, not a stable production parser-generator package. The grammar and lexer source languages and parts of their APIs remain provisional. The current grammar lowering rejects cases requiring provenance-preserving determinization and structurally nullable repeated operands. Additional implementation boundaries are documented in the [architecture guide](ARCHITECTURE.md#current-boundaries).

## License and development

Pyglot is available under either the [MIT License](LICENSE-MIT) or [Apache License, Version 2.0](LICENSE-APACHE), declared in Cargo as `MIT OR Apache-2.0`. See [`CONTRIBUTING.md`](CONTRIBUTING.md) for contribution terms. Third-party dependencies retain their own licenses and notices. Pyglot was founded by Christoph Schmidpeter and is maintained by Christoph and contributors.

