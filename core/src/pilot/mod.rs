//! # Pilots (Macro-State Graphs)
//!
//! The **Macro-State Graph** (“pilot”) is the parser automaton produced by ELR
//! construction over grammar nets. Each macro-state groups items; edges encode
//! transitions labeled by terminals/nonterminals.
//!
//! Pilot items use rule-qualified, grammar-local IDs (`GrammarNodeKey` =
//! `RuleId` + rule-local `NodeId`) rather than pointers. These IDs are not
//! persistent across grammars or processes and need not be dense; resolve them
//! through the owning `BasicGrammar`. Exact-snapshot compatibility metadata does
//! not change that identity boundary or guarantee O(1) node lookup.
//!
//! This module hosts the `elr0` and `elr1` variants.

use crate::graph::macro_state::MacroStateNode;

pub trait Pilot {
	fn root_node(&self) -> &MacroStateNode;
}

pub trait PilotCreator {
	fn create(&self) -> Box<dyn Pilot + Send + Sync>;
}

pub mod driver;
pub mod elr0;
pub mod elr1;
pub mod item_key_helpers;
pub mod token;
pub mod types;
pub mod value;

pub use token::{TargetSpan, TerminalSymbol};
