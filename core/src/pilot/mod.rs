//! # Pilots (Macro-State Graphs)
//!
//! The **Macro-State Graph** (“pilot”) is the parser automaton produced by ELR
//! construction over grammar nets. Each macro-state groups items; edges encode
//! transitions labeled by terminals/nonterminals.
//!
//! Items in Pyglot use **stable IDs** (`RuleId`, `NodeId`) rather than pointers,
//! enabling snapshot semantics, `Send + Sync`, and O(1) resolution via dense vectors.
//! See `docs/decisions/ADR-0001-item-keys-vs-pointers.md`.
//!
//! This module hosts ELR variants (e.g., `elr0`, later `elr1`).

use crate::graph::macro_state::MacroStateNode;

pub trait Pilot {
	fn root_node(&self) -> &MacroStateNode;
}

pub trait PilotCreator {
	fn create(&self) -> Box<dyn Pilot + Send + Sync>;
}

pub mod driver;
pub mod elr0;
pub mod item_key_helpers;
pub mod recognizer;
pub mod token;
pub mod types;
pub mod value;

pub use token::{TargetSpan, TerminalSymbol};
