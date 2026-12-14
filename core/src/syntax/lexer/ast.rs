//! Source-faithful representation of authored lexer source.
//!
//! This module is the authored/source-facing layer, analogous in purpose to the
//! grammar-source frontend's snapshot: it preserves authored structure and
//! coordinates (complete declaration order, spans, occurrence identity, explicit
//! grouping) long enough for lowering to be explainable and for source-local
//! diagnostics to point at the relevant authored occurrence. It is deliberately
//! internal to the lexer-source frontend; the public facade
//! [`crate::syntax::lexer::parse`] returns the lowered semantic
//! [`crate::lexer::LexicalSpec`].
//!
//! Identity here is **source occurrence identity**, distinct from semantic
//! [`crate::lexer::LexicalRuleId`] / [`crate::lexer::LexicalDefinitionId`], from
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
use crate::lexer::regular::UnicodePropertyQuery;
use crate::source_expr::{SourceExpr, SourceExprKind};

/// The shared source-faithful language-expression representation used by the
/// authored lexer-source frontend, instantiated over the lexer's own byte span
/// and its domain atom (a character class).
pub(super) type SourceExpression = SourceExpr<Span, ClassExpr>;
pub(super) type SourceExpressionKind = SourceExprKind<Span, ClassExpr>;

/// The lexer's domain-specific expression atom: a character class.
///
/// A union of class members in authored order, optionally complemented
/// (`[^ ... ]`). The `negated` flag preserves the authored spelling so the semantic
/// layer materializes the complement (range validation and complement arithmetic
/// live in the semantic model, not here).
///
/// `Clone` supports the component stage's per-occurrence fragment instantiation,
/// which copies authored atoms into freshly generated occurrences.
#[derive(Clone, Debug)]
pub(super) struct ClassExpr {
	pub negated: bool,
	pub members: Vec<ClassMember>,
}

/// One authored class member, kept in authored order with its exact span so a
/// diagnostic can point at the occurrence that produced it.
#[derive(Clone, Debug)]
pub(super) enum ClassMember {
	/// One inclusive Unicode scalar range (a single scalar when the bounds are
	/// equal). Reversed bounds are preserved as authored.
	Range(SourceRange),
	/// A named Unicode property set (`\p{…}`) or its complement (`\P{…}`).
	///
	/// Authored properties are kept as a *property query*, not as an expanded
	/// range list: the class stays readable at this layer, and the expansion is a
	/// resolution-time concern. A property is therefore not interchangeable with a
	/// hand-written range list even when the two denote the same set today.
	Property { query: UnicodePropertyQuery, negated: bool, span: Span },
}

impl ClassMember {
	/// The exact authored span of this member, whatever its kind.
	pub(super) fn span(&self) -> Span {
		match self {
			ClassMember::Range(range) => range.span,
			ClassMember::Property { span, .. } => *span,
		}
	}
}

/// One authored declaration, in its authored position.
///
/// Every variant carries an exact whole-declaration [`Span`], exposed uniformly
/// through [`SourceDeclaration::span`].
#[derive(Debug)]
pub(super) enum SourceDeclaration {
	Rule(SourceRule),
	Fragment(SourceFragment),
	Group(SourceGroup),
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
			SourceDeclaration::Group(g) => g.span,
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
	/// Each authored dominance declaration resolved once to dense rule slots,
	/// in authored order. This is the view lowering consumes: operand names are
	/// resolved a single time at source validation, so lowering never
	/// re-resolves them.
	resolved_dominance: Vec<ResolvedDominance>,
}

impl SourceLexerSpec {
	/// Constructs a snapshot from declarations in exact authored order together
	/// with their once-resolved dominance expansion.
	pub(super) fn new(
		declarations: Vec<SourceDeclaration>,
		resolved_dominance: Vec<ResolvedDominance>,
	) -> Self {
		Self { declarations, resolved_dominance }
	}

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

	/// Generic rule groups, in authored order (source-level fidelity view,
	/// exercised by tests; lowering erases groups).
	#[cfg_attr(not(test), allow(dead_code))]
	pub(super) fn groups(&self) -> impl Iterator<Item = &SourceGroup> {
		self.declarations.iter().filter_map(|d| match d {
			SourceDeclaration::Group(g) => Some(g),
			_ => None,
		})
	}

	/// Explicit dominance relations, in authored order (authored-spelling fidelity
	/// view, exercised by tests; [`Self::resolved_dominance`] is the resolved view
	/// lowering consumes).
	#[cfg_attr(not(test), allow(dead_code))]
	pub(super) fn dominance(&self) -> impl Iterator<Item = &SourceDominance> {
		self.declarations.iter().filter_map(|d| match d {
			SourceDeclaration::Dominance(d) => Some(d),
			_ => None,
		})
	}

	/// Each authored dominance declaration resolved once to dense rule slots,
	/// in authored order. Lowering maps these resolved slots to semantic rule
	/// identities without re-resolving operand names.
	pub(super) fn resolved_dominance(&self) -> &[ResolvedDominance] { &self.resolved_dominance }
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

/// One authored dominance declaration resolved once to dense rule slots.
///
/// Resolution is the single step that turns operand spellings into rule
/// identities, and it happens at source validation — never during lowering. A
/// rule operand denotes its own slot; a group operand denotes its members'
/// slots in authored order. Slots are dense declaration-local indices: the
/// i-th scanner-visible rule declaration occupies slot `i`, so lowering maps a
/// resolved slot to a semantic rule identity by position. Source validation
/// guarantees both operand lists are nonempty and share no slot, so every
/// resolved pair is a genuine cross-rule edge. `origin` preserves the exact
/// span of the authored declaration; it is provenance exercised by tests, not
/// consumed by production diagnostics (rejection happens during resolution,
/// where the source declaration is already in hand).
#[derive(Debug)]
pub(super) struct ResolvedDominance {
	/// Dominant operand's resolved rule slots, in expansion order.
	pub dominant: Vec<usize>,
	/// Submissive operand's resolved rule slots, in expansion order.
	pub submissive: Vec<usize>,
	/// Exact half-open span of the authored dominance declaration (provenance,
	/// exercised by tests).
	#[cfg_attr(not(test), allow(dead_code))]
	pub origin: Span,
}

/// One authored generic rule group: a named collection of literal declarations
/// that elaborates to ordinary rules.
///
/// A group is **not** a semantic entity and not a fragment-like reference
/// namespace: every member declaration introduces a separate ordinary lexical
/// rule (recorded among [`SourceDeclaration::Rule`] in authored order), and the
/// group records membership so that group-level dominance can expand to
/// individual directed rule pairs and so source provenance can report which
/// declaration block introduced each member. The group namespace is distinct
/// from the rule and fragment namespaces; an operand name that resolves to both
/// a rule and a group is ambiguous and refused at the dominance declaration.
#[derive(Debug)]
pub(super) struct SourceGroup {
	/// Group name (group-namespace spelling).
	pub name: String,
	/// Authored group-name span (fidelity contract, exercised by tests).
	#[cfg_attr(not(test), allow(dead_code))]
	pub name_span: Span,
	/// Exact half-open span of the whole declaration: group-name-header start
	/// through the last member declaration's end, excluding separators.
	#[cfg_attr(not(test), allow(dead_code))]
	pub span: Span,
	/// Members in authored order; each references its elaborated rule by name.
	pub members: Vec<SourceGroupMember>,
}

/// One member of a [`SourceGroup`]: a reference to the ordinary rule that the
/// member's literal declaration elaborated to.
#[derive(Debug)]
pub(super) struct SourceGroupMember {
	/// Name of the elaborated member rule (the decoded literal spelling).
	pub rule_name: String,
	/// Exact half-open span of the member declaration as authored.
	#[cfg_attr(not(test), allow(dead_code))]
	pub span: Span,
}

/// One inclusive Unicode scalar range (or single scalar) in a class occurrence.
///
/// `start == end` for a single scalar. Reversed ranges are left as authored and
/// diagnosed by the semantic layer.
#[derive(Clone, Debug)]
pub(super) struct SourceRange {
	pub start: char,
	pub end: char,
	/// Range occurrence span (fidelity contract, exercised by tests).
	#[cfg_attr(not(test), allow(dead_code))]
	pub span: Span,
}
