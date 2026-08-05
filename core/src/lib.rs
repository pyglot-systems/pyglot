//! Pyglot: single-crate baseline (will split later if needed).
pub mod error;
// The grammar-source frontend is staged before lowering supplies its first caller.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod grammar_source;
pub mod graph;
pub mod lexer;
pub mod machine_net;
pub mod misc;
pub mod parsing;
pub mod pilot;

pub mod prelude {
	pub use crate::graph::edge::{Edge, SimpleEdge};
	pub use crate::graph::grammar::*;
	pub use crate::graph::lookahead::{BasicLookaheadSet, LookaheadSet};
	pub use crate::graph::macro_state::*;
	pub use crate::graph::node::{Node, NodeLike};
	pub use crate::graph::state_machine::StateMachine;
	pub use crate::graph::symbol::{SimpleSymbol, Symbol};
	pub use crate::graph::token::{self, PayloadToken, SimpleToken, Token, TokenWithPayload};

	pub use crate::machine_net::ebnf::EbnfPilotData;
	pub use crate::parsing::{
		parser::Parser,
		symbol_provider::{QueueSymbolProvider, SymbolProvider},
	};
	pub use crate::pilot::{Pilot, PilotCreator};

	pub use crate::error::{PyError, Result};
}
