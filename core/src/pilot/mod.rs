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
//! This module hosts the `elr0` and `elr1` construction variants and the ELR(0)
//! runtime in [`driver`], and — on the other side of the same boundary — the
//! public consumer surface that is driven by derivation events rather than by
//! engine internals: [`types`] carries the [`TokenSource`](types::TokenSource)
//! acquisition boundary, the [`ParseEvent`](types::ParseEvent) stream and the
//! [`ParseObserver`](types::ParseObserver) contract, [`token`] the terminal and
//! target-span values a token source supplies, and [`value`] the semantic folds
//! ([`SemanticFold`](value::SemanticFold),
//! [`RoleAwareSemanticFold`](value::RoleAwareSemanticFold)) with the
//! [`FoldError`](value::FoldError) taxonomy of their composed entry
//! [`ParserPlan::fold_with_roles`](crate::parser::ParserPlan::fold_with_roles).
//! Driving tokens, observing a derivation or folding values is therefore
//! ordinary use of this module, not a visit into a parser variant. In-memory
//! input for that boundary is [`VecTokenSource`](vec_token_source::VecTokenSource):
//! already-tokenized terminal identities, with end-of-input as source exhaustion.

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
/// In-memory [`TokenSource`](types::TokenSource) over already-tokenized input.
/// It lives with that contract rather than in the lexical domain: it performs no
/// lexing, and it changes only when the acquisition boundary changes.
pub mod vec_token_source;
pub mod value;

pub use token::{TargetSpan, TerminalSymbol};
