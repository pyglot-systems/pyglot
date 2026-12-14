# Documentation index

What each owner is authoritative for, so a question reaches one file rather
than three partial copies:

| Owner | Owns |
| --- | --- |
| [`../README.md`](../README.md) | Entry point: five-minute flow, capability overview, scientific foundations, build commands |
| rustdoc (`cargo doc -p pyglot --no-deps`) | Signatures and item-level contracts: semantic role of each public type, feature requirements, error/panic behavior, minimal runnable examples |
| [`../ARCHITECTURE.md`](../ARCHITECTURE.md) | Explanation: representation boundaries, algorithm structure, design rationale, current boundaries |
| [`../FEATURES.md`](../FEATURES.md) | Capability status: implemented / integrated / verified / experimental / planned, with evidence pointers |
| [`../BENCHMARKS.md`](../BENCHMARKS.md) | Measurement method and recorded results |
| [`figures/README.md`](figures/README.md) | Technical-figure ownership, source-only policy and registry |
| [`../examples/`](../examples/) | Runnable deployment examples (their READMEs are the canonical command records) |

## Tutorials

Learning-oriented guides; each is runnable end-to-end against this revision,
embeds only the core lines of its committed example or test, and records
actual output (including one meaningful rejection):

- [First scanner](tutorials/first-scanner.md) — author a small combined text
  language, recognize good and bad inputs, read the typed diagnostics and the
  token stream. Anchored to the `syntax::environment` doctests and
  `core/tests/syntax_environment.rs`.
- [Artifact deployment](tutorials/artifact-deployment.md) — generate once,
  execute without the generator: distributed artifact bytes and the
  build-script witness variant. Anchored to
  [`examples/runtime-artifact`](../examples/runtime-artifact/README.md),
  [`examples/runtime-artifact-consumer`](../examples/runtime-artifact-consumer/)
  and [`examples/runtime-artifact-build`](../examples/runtime-artifact-build/README.md).
- [Programmatic composition](tutorials/programmatic-composition.md) — build a
  grammar graph in code, reach the plan directly, export and re-execute;
  and what a raw graph deliberately never fabricates. Anchored to
  [`core/examples/programmatic_graph_parser.rs`](../core/examples/programmatic_graph_parser.rs)
  and `core/tests/parser_from_grammar.rs`.

Tutorials stay explanation-free by design: explanations go to
`ARCHITECTURE.md`, status to `FEATURES.md`, contracts to rustdoc.

## Building the site locally

[`scripts/docs/build-docs-site.sh`](../scripts/docs/build-docs-site.sh)
assembles the documentation this index already describes into one navigable
tree under the ignored `target/docs-site/`: rustdoc for the default and the
generator-free build, the Markdown guides, the registered figures rendered by
the existing figure script, and a link check that fails the build on any
unresolvable link, dangling anchor or missing rendered figure. `--help`
records the modes, including `--skip-figures` for hosts without the pinned
figure toolchain. The output is a local build product only: the script neither
publishes nor deploys, and no documentation job does either. The assembly and its gates are
illustrated in [`docs/figures/documentation/documentation-pipeline.typ`](figures/documentation/documentation-pipeline.typ).
