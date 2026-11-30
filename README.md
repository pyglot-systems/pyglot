# Pyglot

Pyglot is an experimental Rust language-engineering and research project for constructing lexical scanners and deterministic parsers from authored specifications. Its central design keeps EBNF grammar structure as recursive machine nets and builds ELR-family parsers directly over that representation. The implementation is intended to be inspectable, testable, and useful as a basis for further language-tooling work; its source languages and APIs are still evolving.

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

## What is implemented

- **Grammar frontend and direct EBNF lowering.** The source frontend preserves authored groups, alternatives, sequences, references, and source spans while resolving declarations. Supported grammar constructs lower into recursive per-rule machine nets rather than user-visible synthetic BNF productions.
- **Generated lexical scanning.** A programmatic or textual lexical specification compiles regular-language rules into a combined recognizer and a validated global scanner plan. Selection is maximal-munch followed by explicit lexical dominance; lexical determinism is checked before scanning.
- **Deterministic parser generation.** `ParserPlan::build` generates the current source-facing ELR(1) parser. The crate also contains ELR(0) implementation components. ELR(1) construction classifies shift/reduce, reduce/reduce, and convergence conflicts.
- **Events and semantic values.** `parse_observed` exposes derivation-level terminal and reduction events for AST or value construction. The JSON module demonstrates a complete lexer–parser–semantic-fold composition.
- **Validation and experiments.** The suite includes independent scanner and LR(1) references, bounded-language checks, property-oriented tests, and external-library comparisons on finite shared inputs. These are scoped executable evidence, not a general correctness proof. See [testing and contracts](ARCHITECTURE.md#correctness-and-testing) and the [benchmark guide](BENCHMARKS.md).

## Maturity

Pyglot is an active experimental system, not a stable production parser-generator package. The grammar and lexer source languages and parts of their APIs remain provisional. The current grammar lowering rejects cases requiring provenance-preserving determinization and structurally nullable repeated operands. The scanner’s native negated-Unicode-class path also has a known edge case at the U+D7FF/U+E000 surrogate gap; avoid that case until it is fixed and covered by regression tests. Additional implementation boundaries are documented in the [architecture guide](ARCHITECTURE.md#current-boundaries).

## License and development

Pyglot is available under either the [MIT License](LICENSE-MIT) or [Apache License, Version 2.0](LICENSE-APACHE), declared in Cargo as `MIT OR Apache-2.0`. See [`CONTRIBUTING.md`](CONTRIBUTING.md) for contribution terms. Third-party dependencies retain their own licenses and notices. Pyglot was founded and is maintained by Christoph Schmidpeter and contributors.

