//! Pyglot: single-crate baseline (will split later if needed).
pub mod error;
// The grammar-source frontend's typed errors and spans are part of the public
// surface: the combined source environment (`source_environment`) exposes them
// inside its own public error type, so they must be nameable by consumers.
// Internal frontend machinery stays crate-visible; some frontend helpers are
// exercised only by the test build, hence the conditional dead-code allow.
#[cfg_attr(not(test), allow(dead_code))]
pub mod grammar_source;
pub mod graph;
pub mod json;
pub mod lex;
pub mod lexer;
pub mod lexer_source;
// Shared logical-line model for the authored source front ends: the one
// terminator predicate, the one CR/LF coalescing rule, and the whole-line
// iterator consumed by source_environment, grammar_source and lexer_source.
// Public so the front ends' integration evidence exercises the shared model
// itself, not per-frontend re-derivations of it.
pub mod logical_lines;
pub mod machine_net;
pub mod misc;
pub mod parser;
pub mod roles;
pub mod source_environment;
pub mod source_map;
pub mod structural;
// Reference/evidence machinery independent of the production pilot.
#[cfg(feature = "backend-bench")]
pub mod backend_bench;
pub(crate) mod oracle;
pub mod pilot;
// Shared source-faithful language-expression layer; currently used by lexer
// source and grammar source (both frontends parse into it).
pub(crate) mod source_expr;
// Shared source-position component construction stage: the position algebra
// and canonical machine construction are common to both authoring frontends,
// while label domains, position generation and acceptance gating stay
// domain-owned. Crate-visible until a domain links components into execution.
pub(crate) mod component;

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
