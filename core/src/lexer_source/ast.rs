//! Source-faithful representation of authored lexer source.
//!
//! This module is the authored/source-facing layer, analogous in purpose to the
//! grammar-source frontend's snapshot: it preserves authored structure and
//! coordinates (complete declaration order, spans, occurrence identity, explicit
//! grouping) long enough for lowering to be explainable and for source-local
//! diagnostics to point at the relevant authored occurrence. It is deliberately
//! internal to the lexer-source frontend; the public facade
//! [`crate::lexer_source::parse`] returns the lowered semantic
//! [`crate::lex::LexicalSpec`].
//!
//! Identity here is **source occurrence identity**, distinct from semantic
//! [`crate::lex::LexicalRuleId`] / [`crate::lex::LexicalDefinitionId`], from
//! emitted parser-terminal identity, and from backend `PatternID`/DFA identity.
//!
//! # What the snapshot preserves
//!
//! - **Complete authored declaration order** is a first-class property:
//!   [`SourceLexerSpec::declarations`] holds every declaration in authored
//!   order, while [`SourceLexerSpec::rules`], [`SourceLexerSpec::fragments`],
//!   and [`SourceLexerSpec::dominance`] are typed views that preserve order
//!   within each category. Preserving authored order is *not* declaration-order
//!   lexical priority: the scanner architecture explicitly rejects declaration
//!   order as implicit priority, and the source layer forgetting none of it is
//!   orthogonal.
//! - **Occurrence identity** on every native-expression node, so equal-valued
//!   authored occurrences remain distinct source-side.
//! - **Explicit grouping**, retained until semantic lowering erases it.
//! - **Exact UTF-8 byte spans** for every occurrence and declaration.
//! - **Typed namespaces**: a fragment is never a scanner competitor; the
//!   fragment and rule namespaces are distinct.
//!
//! A rule's consuming pattern is either a whole-rule raw regex (the deliberately
//! opaque interoperability/reference path) or a native source expression. The
//! `Pattern::Literal` / `Pattern::Regular` semantic specialization is a
//! **lowering** decision, not a source-model distinction: every native rule RHS,
//! including a bare quoted literal, is uniformly a [`SourceExpression`] and
//! receives occurrence identity.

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

/// One authored declaration, in its authored position.
///
/// Every variant carries an exact whole-declaration [`Span`], exposed uniformly
/// through [`SourceDeclaration::span`].
#[derive(Debug)]
pub(super) enum SourceDeclaration {
	Rule(SourceRule),
	Fragment(SourceFragment),
	Dominance(SourceDominance),
}

impl SourceDeclaration {
	/// The exact half-open UTF-8 span of the whole declaration (from the start of
	/// its first token through the end of its last token, excluding any
	/// separator or trailing comment, consistently across declaration kinds).
	#[cfg_attr(not(test), allow(dead_code))]
	pub(super) fn span(&self) -> Span {
		match self {
			SourceDeclaration::Rule(r) => r.span,
			SourceDeclaration::Fragment(f) => f.span,
			SourceDeclaration::Dominance(d) => d.span,
		}
	}
}

/// The validated source snapshot of one authored lexer-source unit.
///
/// `declarations` preserves the complete authored interleaving of rules,
/// fragments, and dominance relations as a first-class source-fidelity
/// property. `rules`, `fragments`, and `dominance` are typed views over that
/// ordered sequence, each preserving within-category order; they do not carry
/// the interleaving themselves.
#[derive(Debug)]
pub(super) struct SourceLexerSpec {
	declarations: Vec<SourceDeclaration>,
}

impl SourceLexerSpec {
	/// Constructs a snapshot from declarations in exact authored order.
	pub(super) fn new(declarations: Vec<SourceDeclaration>) -> Self { Self { declarations } }

	/// All declarations in exact authored order (fidelity contract, exercised by
	/// tests).
	#[cfg_attr(not(test), allow(dead_code))]
	pub(super) fn declarations(&self) -> &[SourceDeclaration] { &self.declarations }

	/// Scanner-visible rules, in authored order.
	pub(super) fn rules(&self) -> impl Iterator<Item = &SourceRule> {
		self.declarations.iter().filter_map(|d| match d {
			SourceDeclaration::Rule(r) => Some(r),
			_ => None,
		})
	}

	/// Reusable fragments, in authored order.
	pub(super) fn fragments(&self) -> impl Iterator<Item = &SourceFragment> {
		self.declarations.iter().filter_map(|d| match d {
			SourceDeclaration::Fragment(f) => Some(f),
			_ => None,
		})
	}

	/// Explicit dominance relations, in authored order.
	pub(super) fn dominance(&self) -> impl Iterator<Item = &SourceDominance> {
		self.declarations.iter().filter_map(|d| match d {
			SourceDeclaration::Dominance(d) => Some(d),
			_ => None,
		})
	}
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
	/// A whole-rule raw regex literal (parallel/interoperability/reference path;
	/// deliberately opaque and never composed with native atoms).
	Regex { source: String, span: Span },
	/// A native source expression (including a bare or grouped quoted literal).
	/// The semantic `Pattern::Literal` / `Pattern::Regular` split is decided by
	/// lowering, not by this source model.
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
/// Directed and non-transitive; operands are rule names (rule namespace). `span`
/// is the exact whole-declaration extent (dominant-name start through
/// submissive-name end, excluding any separator or trailing comment), matching
/// the whole-declaration spans of rules and fragments.
#[derive(Debug)]
pub(super) struct SourceDominance {
	pub dominant: String,
	pub dominant_span: Span,
	pub submissive: String,
	pub submissive_span: Span,
	/// Exact half-open UTF-8 span of the whole dominance declaration.
	#[cfg_attr(not(test), allow(dead_code))]
	pub span: Span,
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
/// keeps it distinct until the correspondence boundary. Lowering may erase the
/// group because the lexical semantic layer explicitly does not observe
/// non-semantic grouping, so `("a")` and `"a"` converge to the same lowered
/// literal `Pattern`; the permission to erase comes from the target layer's
/// observation contract, not from a general "equal regular language" rule.
#[derive(Debug)]
pub(super) enum SourceExpressionKind {
	Literal(String),
	/// A character class: a union of scalar ranges, optionally complemented
	/// (`[^ ... ]`). The `negated` flag preserves the authored spelling so the
	/// semantic layer materializes the complement (range validation and
	/// complement arithmetic live in the semantic model, not here).
	Class {
		negated: bool,
		ranges: Vec<SourceRange>,
	},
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
