//! # Parser & Pilot Shared Types
//!
//! Contains all shared identifiers, item keys, errors, and observer interfaces
//! used across ELR builders, recognizers, and future parsers.
//!
//! - `RuleId`, `NodeId`, `ItemKey`: stable IDs for Grammar Graph elements
//! - `ParseError`: unified parser error enum
//! - `ParserObserver`: optional hook interface for tracing parser actions
//! - `TokenSource`: minimal token provider abstraction
//!
//! Keeping these definitions centralized avoids circular dependencies between
//! `elr0`, `recognizer`, and `driver` modules.

use crate::graph::symbol::SimpleSymbol;

/// Identifies a rule in the Grammar Graph.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct RuleId(pub u32);

/// Identifies a node in the Grammar Graph.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct NodeId(pub u32);

/// Uniquely identifies a parser item (rule + node + reducibility flag).
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct ItemKey {
    pub rule: RuleId,
    pub node: NodeId,
    pub reducible: bool,
}

/// Parser / recognizer errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// Unexpected end-of-input before reaching an accepting configuration.
    UnexpectedEof,
    /// Encountered a terminal that cannot be shifted in the current state.
    UnexpectedTerminal(SimpleSymbol),
    /// Internal inconsistency (e.g., missing transition or invalid state).
    InternalInvariant(String),
}

/// Lightweight parse error payload (tool/IDE friendly).
#[derive(Clone, Debug)]
pub enum ParseErrorKind {
	UnexpectedToken,
	EarlyEof,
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
