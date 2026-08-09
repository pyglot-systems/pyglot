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
use crate::pilot::token::TargetSpan;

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
	/// Target-input span of the offending token, or the end-of-input location.
	/// `None` when the token source supplies no locations or the error is not
	/// associated with one token (e.g. internal errors). Never consumes lookahead.
	pub span: Option<TargetSpan>,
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
///
/// Parser-control looks only at the terminal identity returned by `peek`. The
/// span/EOF accessors are intentionally separate so that target-input metadata
/// never enters candidate/state/lookahead identity.
///
/// The span accessors default to `None` ("absent"). A lexer that can supply
/// source spans (e.g. the later handwritten calculator lexer) overrides them;
/// an absent span is not a fabricated range and must never be treated as span
/// evidence.
pub trait TokenSource {
	fn peek(&self) -> Option<SimpleSymbol>;
	fn bump(&mut self);

	/// The target-input half-open byte span of the token that `peek` would
	/// return, if the source can supply locations. Default: absent.
	fn token_span(&self) -> Option<TargetSpan> { None }

	/// A zero-width target-input position for end-of-input (after any trailing
	/// whitespace), if the source can supply locations. Default: absent.
	fn eof_location(&self) -> Option<TargetSpan> { None }
}
