//! # Parser & Pilot Shared Types
//!
//! Contains all shared identifiers, item keys, errors, and observer interfaces
//! used across ELR builders, runtimes, and future parser backends.
//!
//! - `RuleId`, `NodeId`, `ItemKey`: IDs for Grammar Graph elements
//! - `ParseError`: unified parser error enum
//! - `ParseObserver`: optional derivation-level parse-event observer
//! - `TokenSource`: minimal token provider abstraction
//!
//! Keeping these definitions centralized gives pilot construction and runtime
//! execution one parser-facing contract without coupling those layers together.

use crate::graph::symbol::SimpleSymbol;
use crate::pilot::token::{TargetSpan, TerminalSymbol};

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
	/// A token source could not produce a token because the remaining target
	/// input is malformed, distinct from genuine end-of-input.
	LexicalFailure,
	Internal(String),
}

/// Derivation-level parse events (grammar/tree-invariant, engine-agnostic).
///
/// These describe what the parse *is*: a terminal was read, a production was
/// reduced over its handle, or the parse accepted/failed. They are the stable
/// surface for semantic values, AST construction, and diagnostics, and are
/// intentionally distinct from the ELR engine's mechanism events
/// (`RuntimeEvent` in `driver.rs`), which describe how the specific engine
/// decided.
#[derive(Clone, Debug)]
pub enum ParseEvent<'a> {
	/// A terminal was read as a leaf in the derivation (bottom-up/postorder).
	/// Span is present when the token source supplies byte-accurate locations.
	TerminalRead { terminal: &'a SimpleSymbol, span: Option<TargetSpan> },
	/// A production was reduced over `arity` child symbols.
	ProductionReduced { rule: RuleId, arity: usize },
	/// The axiom was reduced at end-of-input: the parse succeeded.
	Accepted,
	/// The parse failed.
	Failed { error: &'a ParseError },
}

/// Distinguishes why [`TokenSource::peek`] returns `None`, so that genuine
/// end-of-input is never conflated with a lexical (token-source) failure at
/// the parser-facing boundary.
///
/// Parser control still keys only on the terminal identity returned by
/// `peek`; this is orthogonal classification that lets the parser refuse to
/// mistake a lexical failure for end-of-input (which could otherwise
/// fabricate a successful acceptance). A `LexicalFailure` is never
/// end-of-input even when its `span` is absent: the span is only a locator,
/// not the failure signal. Sources that cannot fail report
/// [`NoTokenCause::EndOfInput`] whenever `peek` returns `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoTokenCause {
	/// The source has genuinely consumed all input.
	EndOfInput,
	/// No token could be produced because the remaining input is malformed.
	/// `span`, when present, locates the offending input.
	LexicalFailure { span: Option<TargetSpan> },
}

/// Observer for derivation-level parse events.
///
/// This is the semantic/action surface: the value fold, AST construction, and
/// diagnostics consume these events. It is not a substitute for the ELR
/// engine's mechanism trace (`RuntimeObserver`).
pub trait ParseObserver {
	fn on_event(&mut self, _event: ParseEvent<'_>) {}
}

/// Minimal target-input source: streaming parser-control symbols with explicit
/// classification of token absence.
/// `peek()` returns the next parser-control symbol without consuming it;
/// `bump()` advances only after the parser commits that input symbol.
///
/// Parser-control looks only at the terminal identity returned by `peek`. The
/// span/EOF accessors are intentionally separate so that target-input metadata
/// never enters candidate/state/lookahead identity.
///
/// The span accessors default to `None` ("absent"). A lexer that can supply
/// source spans (e.g. the later handwritten calculator lexer) overrides them;
/// an absent span is not a fabricated range and must never be treated as span
/// evidence.
///
/// A present input symbol is a [`TerminalSymbol`], so nonterminals and the
/// grammar-owned EOF identity are unrepresentable at this boundary. Genuine EOF
/// is represented by `peek() == None` together with
/// [`TokenSource::no_token_cause`].
pub trait TokenSource {
	fn peek(&self) -> Option<TerminalSymbol>;
	fn bump(&mut self);

	/// The target-input half-open byte span of the token that `peek` would
	/// return, if the source can supply locations. Default: absent.
	fn token_span(&self) -> Option<TargetSpan> { None }

	/// A zero-width target-input position for end-of-input (after any trailing
	/// whitespace), if the source can supply locations. Default: absent.
	fn eof_location(&self) -> Option<TargetSpan> { None }

	/// When `peek` returns `None`, whether that absence is genuine end-of-input
	/// (`EndOfInput`) or a lexical failure (`LexicalFailure`, with any known
	/// target-input span). Sources that cannot fail return `EndOfInput`.
	fn no_token_cause(&self) -> NoTokenCause { NoTokenCause::EndOfInput }
}
