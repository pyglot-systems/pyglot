//! Source-faithful representation of authored lexer source.
//!
//! This module is the authored/source-facing layer, analogous in purpose to the
//! grammar-source frontend's snapshot: it preserves authored structure and
//! coordinates (declaration order, spans, occurrence identity, explicit
//! grouping) long enough for lowering to be explainable and for source-local
//! diagnostics to point at the relevant authored occurrence. It is deliberately
//! internal to the lexer-source frontend; the public facade
//! [`crate::lexer_source::parse`] returns the lowered semantic
//! [`crate::lex::LexicalSpec`].
//!
//! Identity here is **source occurrence identity**, distinct from semantic
//! [`crate::lex::LexicalRuleId`] / [`crate::lex::LexicalDefinitionId`], from
//! emitted parser-terminal identity, and from backend `PatternID`/DFA identity.

use super::Span;

/// Snapshot-local identity of one authored occurrence.
///
/// Assigned deterministically within one source snapshot (post-order for
/// expressions). It promises no stability across separately parsed snapshots and
/// is not a semantic identity: it exists so that equal-valued authored
/// occurrences remain distinguishable source-side and so lowering/correspondence
/// can be stated explicitly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct OccurrenceId(pub(super) usize);

/// The validated source snapshot of one authored lexer-source unit.
///
/// Declaration order is retained. `rules`, `fragments`, and `dominance` are
/// separate typed collections: a fragment is never a scanner competitor, and
/// the fragment and rule namespaces are distinct.
#[derive(Debug)]
pub(super) struct SourceLexerSpec {
	pub rules: Vec<SourceRule>,
	pub fragments: Vec<SourceFragment>,
	pub dominance: Vec<SourceDominance>,
}

/// One authored scanner-visible rule.
///
/// Rules are distinguished by their authored name (rule namespace has no
/// duplicates); only expressions carry occurrence identity.
#[derive(Debug)]
pub(super) struct SourceRule {
	/// Authored rule name (rule-namespace spelling).
	pub name: String,
	/// Authored name span (fidelity contract, exercised by tests).
	#[cfg_attr(not(test), allow(dead_code))]
	pub name_span: Span,
	/// Half-open span of the whole declaration (fidelity contract, exercised by
	/// tests).
	#[cfg_attr(not(test), allow(dead_code))]
	pub span: Span,
	pub pattern: SourcePattern,
	pub disposition: SourceDisposition,
}

/// One authored consuming pattern for a rule.
#[derive(Debug)]
pub(super) enum SourcePattern {
	/// A single bare quoted literal (keeps the `Literal` semantic fast path).
	Literal { value: String, span: Span },
	/// A whole-rule raw regex literal (parallel/reference path).
	Regex { source: String, span: Span },
	/// A native expression.
	Regular(SourceExpression),
}

/// The disposition of a rule after it is selected.
#[derive(Debug)]
pub(super) enum SourceDisposition {
	/// Explicit `-> TERMINAL`.
	Emit { terminal: String, span: Span },
	/// Explicit `-> skip`.
	Skip { span: Span },
	/// No arrow; emit a parser terminal named after the rule.
	ImplicitEmit,
}

/// One authored reusable named lexical fragment (never a scanner competitor).
///
/// Fragments are distinguished by their authored name (fragment namespace has
/// no duplicates); only expressions carry occurrence identity.
#[derive(Debug)]
pub(super) struct SourceFragment {
	/// Authored fragment name (fragment-namespace spelling).
	pub name: String,
	/// Authored name span (fidelity contract, exercised by tests).
	#[cfg_attr(not(test), allow(dead_code))]
	pub name_span: Span,
	/// Half-open span of the whole declaration (fidelity contract, exercised by
	/// tests).
	#[cfg_attr(not(test), allow(dead_code))]
	pub span: Span,
	pub expression: SourceExpression,
}

/// One authored explicit dominance relation `dominant > submissive`.
///
/// Directed and non-transitive; operands are rule names (rule namespace).
#[derive(Debug)]
pub(super) struct SourceDominance {
	pub dominant: String,
	pub dominant_span: Span,
	pub submissive: String,
	pub submissive_span: Span,
}

/// A native expression occurrence.
#[derive(Debug)]
pub(super) struct SourceExpression {
	/// Source occurrence identity (post-order, deterministic within a snapshot).
	/// Distinguishes equal-valued authored occurrences source-side.
	#[cfg_attr(not(test), allow(dead_code))]
	pub id: OccurrenceId,
	/// Half-open source byte span of this occurrence.
	pub span: Span,
	pub kind: SourceExpressionKind,
}

/// The kind of a native expression occurrence.
///
/// Explicit grouping is preserved here even though semantic lowering erases it:
/// a group affects precedence and may wrap any expression, and source fidelity
/// keeps it distinct until the correspondence boundary.
#[derive(Debug)]
pub(super) enum SourceExpressionKind {
	Literal(String),
	Class(Vec<SourceRange>),
	Reference(String),
	Sequence(Vec<SourceExpression>),
	Alternation(Vec<SourceExpression>),
	Optional(Box<SourceExpression>),
	ZeroOrMore(Box<SourceExpression>),
	OneOrMore(Box<SourceExpression>),
	Group(Box<SourceExpression>),
}

/// One inclusive Unicode scalar range (or single scalar) in a class occurrence.
///
/// `start == end` for a single scalar. Reversed ranges are left as authored and
/// diagnosed by the semantic layer.
#[derive(Debug)]
pub(super) struct SourceRange {
	pub start: char,
	pub end: char,
	/// Range occurrence span (fidelity contract, exercised by tests).
	#[cfg_attr(not(test), allow(dead_code))]
	pub span: Span,
}
