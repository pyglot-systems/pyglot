//! Pyglot: parser and parser-generator core in one package.
//!
//! The package exposes two additive compilation capabilities, not two parsers.
//!
//! * [`runtime`] is the generator-independent execution core. It consumes a
//!   validated serialized recognition artifact and executes it; it needs no
//!   generator code and no generator-only dependency, so a downstream consumer
//!   that only runs already-authored artifacts depends on this package with
//!   `default-features = false`.
//! * The `generator` capability (enabled by `default`) adds the authoring
//!   frontends and the construction machinery below them: grammar and lexer
//!   sources, the canonical pilot, scanner construction and the structural/query
//!   layer. It is additive: enabling or disabling it never changes the meaning of
//!   the runtime API, the artifact format or the executor, and it owns the only
//!   generator-only dependencies (`thiserror`, `regex-syntax`, `regex-automata`).
//!
//! Production recognition runs through one executor: `ParserPlan` (generator side)
//! serializes to the artifact format that [`runtime`] decodes and executes. There is
//! no second production executor behind a mode switch; feature-gated engines such as
//! `legacy-elr1-reference` exist to provide differential evidence *against* that
//! executor and are never a production parsing facade.
#![cfg_attr(not(test), allow(dead_code))]

// Execution core: always present, generator-independent, and the only module that
// compiles in the minimal (`default-features = false`) configuration. Nothing in
// this module tree may link the generator, which is what makes the minimal
// dependency graph the compile-time witness for that boundary.
pub mod runtime;

// Everything below is the `generator` capability. The gates are per module root:
// a generator module may not be pulled in by the execution core, and the
// generator-only dependencies are reachable only from here.
#[cfg(feature = "generator")]
pub mod error;
// The grammar-source frontend's typed errors and spans are part of the public
// surface: the combined source environment (`source_environment`) exposes them
// inside its own public error type, so they must be nameable by consumers.
// Internal frontend machinery stays crate-visible; some frontend helpers are
// exercised only by the test build, hence the conditional dead-code allow.
#[cfg(feature = "generator")]
#[cfg_attr(not(test), allow(dead_code))]
pub mod grammar_source;
#[cfg(feature = "generator")]
pub mod graph;
#[cfg(feature = "generator")]
pub mod json;
#[cfg(feature = "generator")]
pub mod lex;
#[cfg(feature = "generator")]
pub mod lexer;
#[cfg(feature = "generator")]
pub mod lexer_source;
// Shared logical-line model for the authored source front ends: the one
// terminator predicate, the one CR/LF coalescing rule, and the whole-line
// iterator consumed by source_environment, grammar_source and lexer_source.
// Public so the front ends' integration evidence exercises the shared model
// itself, not per-frontend re-derivations of it.
#[cfg(feature = "generator")]
pub mod logical_lines;
#[cfg(feature = "generator")]
pub mod machine_net;
#[cfg(feature = "generator")]
pub mod misc;
#[cfg(feature = "generator")]
pub mod parser;
#[cfg(feature = "generator")]
pub mod roles;
#[cfg(feature = "generator")]
pub mod source_environment;
#[cfg(feature = "generator")]
pub mod source_map;
#[cfg(feature = "generator")]
pub mod structural;
// Reference/evidence machinery independent of the production pilot.
#[cfg(all(feature = "generator", feature = "backend-bench"))]
pub mod backend_bench;
#[cfg(feature = "generator")]
pub(crate) mod oracle;
#[cfg(feature = "generator")]
pub mod pilot;
// Shared source-faithful language-expression layer; currently used by lexer
// source and grammar source (both frontends parse into it).
#[cfg(feature = "generator")]
pub(crate) mod source_expr;
// Shared source-position component construction stage: the position algebra
// and canonical machine construction are common to both authoring frontends,
// while label domains, position generation and acceptance gating stay
// domain-owned. Crate-visible until a domain links components into execution.
#[cfg(feature = "generator")]
pub(crate) mod component;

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
