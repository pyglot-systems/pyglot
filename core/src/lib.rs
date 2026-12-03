//! Pyglot: single-crate baseline (will split later if needed).
pub mod error;
// The grammar-source frontend is staged before lowering supplies its first caller.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod grammar_source;
pub mod graph;
pub mod json;
pub mod lex;
pub mod lexer;
pub mod lexer_source;
pub mod machine_net;
pub mod misc;
pub mod parser;
pub mod roles;
pub mod source_map;
pub mod structural;
// Reference/evidence machinery independent of the production pilot.
#[cfg(feature = "backend-bench")]
pub mod backend_bench;
pub(crate) mod oracle;
pub mod pilot;
// Shared source-faithful language-expression layer; currently used by lexer
// source (grammar source is a prospective consumer, not an established user).
pub(crate) mod source_expr;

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
