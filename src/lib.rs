//! Pyglot: single-crate baseline (will split later if needed).
pub mod graph;
pub mod error;
pub mod misc;
pub mod parsing;
pub mod pilot;
pub mod machine_net;

pub mod prelude {
  pub use crate::graph::symbol::{Symbol, SimpleSymbol};
  pub use crate::graph::token::{self, Token, TokenWithPayload, SimpleToken, PayloadToken};
  pub use crate::graph::node::{NodeLike, Node};
  pub use crate::graph::edge::{Edge, SimpleEdge};
  pub use crate::graph::grammar::*;
  pub use crate::graph::lookahead::{LookaheadSet, BasicLookaheadSet};
  pub use crate::graph::macro_state::*;
  pub use crate::parsing::{parser::Parser, symbol_provider::SymbolProvider};
  pub use crate::pilot::pilot::{Pilot, PilotCreator};
  pub use crate::machine_net::ebnf::EbnfPilotData;
  pub use crate::error::{PyError, Result};
}
