//! Pyglot compiles recursive grammar networks and regular lexical
//! specifications into reusable recognizers: generate once, execute many
//! inputs. It is reusable language infrastructure, not a mandatory
//! language-description format or application framework. The authored source
//! frontends are conveniences that call the same semantic authorities a
//! programmatic caller may use directly; a consumer can construct the graph in
//! code, supply its own token source, reuse the generated data, and choose its
//! own persistence and downstream interpretation without going through the
//! authored workflow. Recognition answers membership and emits optional
//! events only — syntax trees, semantic values and editor integration belong
//! to the consuming application.
//!
//! # Capability map
//!
//! Five stages, each individually reachable; the ergonomic routes compose
//! the same authorities in order. The map names items in both feature modes;
//! the entry-point paragraph after it deep-links only what this build
//! compiles.
//!
//! 1. **Author** a language: the combined source environment
//!    `syntax::environment` (`compile` / `compile_with`), the standalone grammar
//!    (`parser::ParserPlan::build`) and lexer (`syntax::lexer::parse`)
//!    frontends, or semantic inputs built in code — a grammar graph
//!    (`graph::grammar::BasicGrammar`), lexical rules
//!    (`lexer::LexicalSpec::builder`).
//! 2. **Validate and generate** a reusable immutable product: the canonical
//!    pilot lowers a resolved grammar net into a `parser::ParserPlan`
//!    (graph-shaped input enters through `ParserPlan::from_grammar`; optional
//!    authored evidence is selected by the `BuildOptions` value that
//!    `ParserPlan::build_with` and `compile_with` take); scanner
//!    construction validates a `lexer::LexicalSpec` into a
//!    `lexer::GlobalScannerPlan`. Refusals are typed (`ParserBuildError`,
//!    `LexError`) and never silent narrowing.
//! 3. **Deploy**: `ParserPlan::runtime_artifact_bytes` exports the versioned
//!    standalone artifact; the bytes are the deployment unit, distributable
//!    independently or embedded at build time.
//! 4. **Execute**: [`recognizer`] decodes artifact bytes into a
//!    [`ValidatedPlan`](recognizer::ValidatedPlan) and runs the single canonical
//!    executor over any [`RuntimeTokenSource`](recognizer::RuntimeTokenSource) —
//!    no generator code, no authored source, no scanner.
//! 5. **Optional layers**, composed against the same plans and never required
//!    for recognition: structural projection and queries (`structural`),
//!    authored role metadata (`parser::BuildOptions::authored_roles`, `roles`),
//!    authored diagnostic evidence
//!    ([`LoadedArtifact::explain`](recognizer::LoadedArtifact::explain)), and
//!    consumability probes ([`recognizer::probe`]).
#![cfg_attr(
	feature = "generator",
	doc = "\
Entry points in this build (the `generator` capability is enabled): \
[`syntax::compile`], \
[`ParserPlan::build`](parser::ParserPlan::build) (or [`build_with`](parser::ParserPlan::build_with) \
to retain optional authored evidence), \
[`ParserPlan::from_grammar`](parser::ParserPlan::from_grammar), \
[`syntax::lexer::parse`], [`BasicGrammar`](graph::grammar::BasicGrammar), \
[`LexicalSpec::builder`](lexer::LexicalSpec::builder), \
[`runtime_artifact_bytes`](parser::ParserPlan::runtime_artifact_bytes), \
and the text-language convenience [`syntax::TextLanguage`], \
which pairs a validated scanner plan with its parser plan so repeated \
`recognize` calls rebuild nothing.\n"
)]
#![cfg_attr(
	not(feature = "generator"),
	doc = "\
This is the generator-free product (`default-features = false`): stages 1--3 \
and the structural/role layers are not compiled, and the names above are \
provided by the `generator` capability build. The entry points this build \
provides are [`ValidatedPlan::from_bytes`](recognizer::ValidatedPlan::from_bytes), \
[`parse_runtime_plan`](recognizer::parse_runtime_plan), \
[`LoadedArtifact`](recognizer::LoadedArtifact) and [`recognizer::probe`].\n"
)]
//!
//! Module ownership follows the semantic domain, not the feature flag: `recognizer`
//! is artifact execution, `lexer` is the lexical model and its scanner table,
//! `parser`/`pilot`/`graph` are grammar construction and recognition preparation,
//! `syntax` is authored source text, and `roles`/`structural` are optional layers
//! over a prepared plan. The `generator` gate is then a property of each domain's
//! actual need, not a second name for "not the recognizer".
//!
//! # Feature-mode contract
//!
//! The package exposes two additive compilation capabilities, not two parsers.
//!
//! * [`recognizer`] is the generator-independent execution owner. It consumes a
//!   validated serialized recognition artifact and executes it; it needs no
//!   generator code and no generator-only dependency, so a downstream consumer
//!   that only runs already-authored artifacts depends on this package with
//!   `default-features = false`. Raw-text scanning, the authored frontends and
//!   the structural/query layer are *not* part of that minimal build.
//! * The `generator` capability (enabled by `default`) adds the authoring
//!   frontends and the construction machinery below them: grammar and lexer
//!   sources, the canonical pilot, scanner construction and the structural/query
//!   layer. It is additive: enabling or disabling it never changes the meaning of
//!   the recognizer API, the artifact format or the executor, and it owns the only
//!   generator-only dependencies (`thiserror`, `regex-syntax`, `regex-automata`).
//!
//! Production recognition runs through one executor: `ParserPlan` (generator side)
//! serializes to the artifact format that [`recognizer`] decodes and executes. There is
//! no second production executor behind a mode switch; feature-gated engines such as
//! `legacy-elr1-reference` exist to provide differential evidence *against* that
//! executor and are never a production parsing facade.
//!
//! # Examples in this repository
//!
//! * Default-language tutorial: `docs/tutorials/first-scanner.md` — author a
//!   small combined language, scan, parse and read the diagnostics.
//! * Programmatic construction, independent of the authored frontend:
//!   `core/examples/programmatic_graph_parser.rs`
//!   (`cargo run -p pyglot --example programmatic_graph_parser`) —
//!   `ParserPlan::from_grammar` over a hand-built graph, artifact export and
//!   generator-free re-execution, plus the typed refusals for graph input.
//! * Dispatch-shape and preparation-cost instrumentation:
//!   `core/tools/measure/dispatch_shape_metrics.rs` (one stored artifact: section
//!   bytes, dense-table occupancy with per-row histograms, and the load's own
//!   allocation count — runs at `default-features = false` too) and
//!   `core/tools/measure/plan_metrics.rs` with `--prepare-cost`, `--with-diagnostics` or
//!   `--dense-shape` (the generator-side phases, the recognition-versus-sidecar byte
//!   split, and the same shape report for grammars with no stored artifact). Both
//!   measure only: they re-decide no dispatch action and change no digest. Recorded
//!   numbers, commands and non-claims: `BENCHMARKS.md`.
//! * Generator-free deployment: `examples/runtime-artifact` (producer),
//!   `examples/runtime-artifact-consumer` (execution-only consumer at
//!   `default-features = false`) and `examples/runtime-artifact-build`
//!   (build-script witness: host generator, execution target).
//!
//! # Tests and conformance
//!
//! Executable evidence lives in this package's `core/tests/` (recognition,
//! lexing and scanning, authored roles and structural queries, recognizer
//! execution and artifact round trips) and in the example programs above. Conformance of
//! complete languages (JSON with fixtures, a documented Lua 5.4 subset) is
//! maintained in the external languages collection
//! <https://github.com/pyglot-systems/pyglot-languages>; application-level
//! consumer demonstrations in <https://github.com/pyglot-systems/pyglot-examples>.
//! Capability status is owned by `FEATURES.md`, explanation and representation
//! boundaries by `ARCHITECTURE.md`, and this rustdoc owns signatures and
//! item-level contracts.
#![cfg_attr(not(test), allow(dead_code))]

// Recognition: always present, generator-independent, and the only module tree
// that compiles in the minimal (`default-features = false`) configuration. Nothing
// here may link the generator, which is what makes the minimal dependency graph the
// compile-time witness for that boundary.
pub mod recognizer;

// Everything below is the `generator` capability: authoring frontends, canonical
// pilot construction, scanner construction and the layers that read their output.
// The gates are per module root: a generator module may not be pulled in by the
// recognizer, and the generator-only dependencies are reachable only from here.
//
// Grouping follows semantic ownership, not compilation need: text authoring, the
// lexical domain, the parser/plan domain, and the optional layers over a plan.
//
// Authored source text: the combined `.pyglot` environment plus the grammar and
// lexer frontends it projects. The frontend errors and spans are part of the
// public surface — the combined environment exposes them inside its own error
// type — while internal frontend machinery stays crate-visible; some frontend
// helpers are exercised only by the test build, hence the dead-code allow.
#[cfg(feature = "generator")]
#[cfg_attr(not(test), allow(dead_code))]
pub mod syntax;
// Shared logical-line model for the authored source frontends: the one
// terminator predicate, the one CR/LF coalescing rule, and the whole-line
// iterator consumed by the combined environment and both frontends.
// Public so the frontends' integration evidence exercises the shared model
// itself, not per-frontend re-derivations of it.
#[cfg(feature = "generator")]
pub mod logical_lines;
// Shared source-faithful language-expression layer; currently used by both
// authoring frontends, which parse into it.
#[cfg(feature = "generator")]
pub(crate) mod source_expr;
// Shared source-position component construction stage: the position algebra
// and canonical machine construction are common to both authoring frontends,
// while label domains, position generation and acceptance gating stay
// domain-owned. Crate-visible until a domain links components into execution.
#[cfg(feature = "generator")]
pub(crate) mod component;
// The lexical domain: authored lexical specifications, regular-language
// construction, the global and finite-context scanner policies, and the encoder
// of the deployed scanner table. Scanner *execution* is in `recognizer`.
#[cfg(feature = "generator")]
pub mod lexer;
// Grammar construction, ELR preparation and plan building: `parser` owns the
// prepared plan and its deployment routes, `graph`/`machine_net` the authored
// graph shapes, `pilot` the canonical ELR construction and the parser-facing
// token-control contract.
#[cfg(feature = "generator")]
pub mod parser;
#[cfg(feature = "generator")]
pub mod graph;
#[cfg(feature = "generator")]
pub mod machine_net;
#[cfg(feature = "generator")]
pub mod pilot;
// Optional layers over a prepared plan, neither of which recognition depends on:
// authored role descriptors and their projection, and the source-facing structural
// views and queries built from parser events.
#[cfg(feature = "generator")]
pub mod roles;
#[cfg(feature = "generator")]
pub mod structural;
// Complete convenience APIs and shared modelling.
#[cfg(feature = "generator")]
pub mod json;
#[cfg(feature = "generator")]
pub mod error;
#[cfg(feature = "generator")]
pub mod source_map;
#[cfg(feature = "generator")]
pub mod misc;
// Reference/evidence machinery independent of the production pilot.
#[cfg(all(feature = "generator", feature = "backend-bench"))]
pub mod backend_bench;
#[cfg(feature = "generator")]
pub(crate) mod oracle;

#[cfg(feature = "generator")]
pub mod prelude {
	pub use crate::graph::edge::{Edge, SimpleEdge};
	pub use crate::graph::grammar::*;
	pub use crate::graph::lookahead::{BasicLookaheadSet, LookaheadSet};
	pub use crate::graph::macro_state::*;
	pub use crate::graph::node::{Node, NodeLike};
	pub use crate::graph::state_machine::StateMachine;
	pub use crate::graph::symbol::{SimpleSymbol, Symbol};

	pub use crate::machine_net::ebnf::EbnfPilotData;
	pub use crate::pilot::{Pilot, PilotCreator};

	pub use crate::error::{PyError, Result};
}
