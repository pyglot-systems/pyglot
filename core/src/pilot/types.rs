//! # Parser & Pilot Shared Types
//!
//! Contains all shared identifiers, item keys, errors, and observer interfaces
//! used across ELR builders, recognizers, and future parsers.
//!
//! - `RuleId`, `NodeId`, `ItemKey`: IDs for Grammar Graph elements
//! - `ParseError`: unified parser error enum
//! - `ParserObserver`: optional hook interface for tracing parser actions
//! - `TokenSource`: minimal token provider abstraction
//!
//! Keeping these definitions centralized avoids circular dependencies between
//! `elr0`, `recognizer`, and `driver` modules.

use crate::graph::symbol::SimpleSymbol;

/// Identifies a rule within one `BasicGrammar` instance.
///
/// Rule IDs are opaque grammar-local values. They are not stable across
/// independently constructed grammars or processes.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct RuleId(pub u32);

/// Identifies a node within one grammar rule.
///
/// Pair this with its owning `RuleId` for a complete grammar-node identity.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct NodeId(pub u32);

/// Identifies a parser item by a grammar-local `RuleId`, rule-local `NodeId`,
/// and reducibility flag.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct ItemKey {
	pub rule: RuleId,
	pub node: NodeId,
	pub reducible: bool,
}

/// Parser / recognizer errors.
#[derive(Clone, Debug)]
pub struct ParseError {
	pub kind: ParseErrorKind,
	pub position: usize, // if you don't have positions yet, driver will set 0
	pub state_id: u32,
	pub expected: Vec<String>,
}

/// Lightweight parse error payload (tool/IDE friendly).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseErrorKind {
	UnexpectedToken,
	EarlyEof,
	/// An active reducible item and an active terminal transition compete.
	ShiftReduceConflict,
	/// Two distinct active reducible item keys request different reductions.
	ReduceReduceConflict,
	/// Multiple origins of one reducible item restore incompatible caller actions.
	AmbiguousReduction,
	/// A selected transition has no VMS provenance mappings.
	UnsupportedMapping,
	/// An exact zero-token-progress nullable runtime configuration would repeat.
	NullableReductionCycle,
	Internal(String),
}

/// Optional observer for parser actions (debug, tracing, visualization).
pub trait ParserObserver {
	fn on_shift(&mut self, _sym: &SimpleSymbol) {}
	fn on_reduce(&mut self, _rule: &RuleId) {}
	fn on_accept(&mut self) {}
	fn on_error(&mut self, _err: &ParseError) {}
}

/// Minimal token source: streaming `(terminal, lexeme)` with explicit EOF.
/// `peek()` returns the next token without consuming it; `bump()` advances.
pub trait TokenSource {
	fn peek(&self) -> Option<SimpleSymbol>;
	fn bump(&mut self);
}
