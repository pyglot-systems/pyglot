//! Canonical lowering of a validated grammar source: structural validation,
//! candidate certification and the source-facing failure projection.
//!
//! This layer holds two structurally different analyses over the same authored
//! expression trees, and keeping them distinct is the point.
//!
//! * *Validation* answers a question about the authored shape — is any repeat
//!   operator structurally nullable-through, and which is first in authored
//!   order? [`reject_nullable_repetition`] answers it with a single postorder
//!   boolean fold ([`RepeatCheck`]): one visit per node, no allocation, no
//!   positional identity beyond what the tree already carries. That is exactly
//!   what the decision consumes — nullability is a property of expression
//!   structure alone, so materializing positions, sets or causes to learn it
//!   would spend the relation budget on an answer a bit per node already
//!   holds, and would spend it *before* the bounded construction stage,
//!   defeating the gate the budget exists to enforce.
//! * *Construction* answers a question about the position language — which
//!   authored positions start, end and follow which, each with its source
//!   provenance. That genuinely needs [`crate::component`]'s relation algebra,
//!   and it runs behind the rule-scoped cause budget in
//!   [`super::candidate::ComponentCandidate::construct_for`].
//!
//! The structural fold is deliberately not the relation algebra minus its
//! memory: a leaf is one authored consuming position — including a nonterminal
//! call — and its value never consults the callee's recursive-language
//! nullability, the same identity discipline the relation algebra keeps (see
//! [`super::positions`]). Where the two analyses must agree (structural
//! nullability), they agree by shared inductive definition, and the grammar
//! test root pins that agreement against an independent oracle.

use std::collections::BTreeMap;

use super::ast::{Expression, ExpressionKind};
use super::candidate::{CandidateError, ComponentCandidate, PositionSymbol};
use super::positions::RelationCause;
use super::span::{OccurrenceId, SourceRuleId, Span};

/// Source-facing projection of lowering failures across the grammar-source
/// subsystem boundary.
///
/// The detailed [`LoweringError`] below deliberately remains private to lowering:
/// it retains occurrence ids, position symbols, relation causes, and other
/// evidence useful for source-aware implementation and diagnostics. Callers
/// outside this subsystem receive only semantic capability/resource/invariant
/// classes and authored source coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LoweringFailure {
	RequiresDeterminization {
		rule: String,
		span: Span,
	},
	StructurallyNullableRepeatedOperand {
		rule: String,
		span: Span,
	},
	/// A resource budget or representational limit was exceeded while lowering
	/// an otherwise valid grammar. Two dimensions share the authored-rule
	/// payload today: occurrence-identity exhaustion (a representational limit
	/// of the snapshot) and the structural-FOLLOW cause-membership gate in
	/// [`super::candidate::ComponentCandidate::construct_for`] (an advertised,
	/// corpus-calibrated resource budget whose refusal is expected engineering
	/// behavior, never an internal malfunction). The saturated membership count
	/// and budget live on the structured
	/// [`super::candidate::CandidateError::RelationCauseLimitExceeded`] this
	/// class projects from; widening the payload through the public
	/// `ParserBuildError` boundary requires that boundary's variant to carry
	/// the dimension, limit and observed lower bound, which is the recorded
	/// follow-up.
	ResourceLimit {
		rule: String,
	},
	Internal(String),
}

impl From<LoweringError> for LoweringFailure {
	fn from(error: LoweringError) -> Self {
		match error {
			LoweringError::RequiresDeterminization { rule, rule_span, .. } => {
				LoweringFailure::RequiresDeterminization { rule, span: rule_span }
			}
			LoweringError::StructurallyNullableRepeatedOperand { rule, span, .. } => {
				LoweringFailure::StructurallyNullableRepeatedOperand { rule, span }
			}
			LoweringError::NodeIdOverflow { rule, .. } => LoweringFailure::ResourceLimit { rule },
			LoweringError::Publication { operation, message } => {
				LoweringFailure::Internal(format!("{operation}: {message}"))
			}
			LoweringError::Candidate(error) => match error {
				// The relation-cause refusal is the one candidate failure reachable
				// on authored input, and it is an advertised resource refusal: a
				// rule whose structural FOLLOW relation outgrows the budget is a
				// predictable author-scale outcome, so it projects to the
				// resource-refusal class alongside occurrence-identity exhaustion,
				// never to `Internal` — an expected budget refusal rendered as an
				// internal malfunction tells consumers their build broke when it
				// actually completed its documented gate. The saturated count and
				// budget stay structured on `CandidateError::RelationCauseLimitExceeded`
				// (and the remedy wording on the candidate diagnostic); consumers
				// classify by this class and the authored rule, never by matching
				// rendered text. The lexical shared-position route still renders
				// its budget arm through `LexError::Backend` wording with the same
				// typed cause and counts; a typed lexical resource class
				// mirroring `ExpressionExpansionLimit` is that route's recorded
				// upgrade, and the public `ParserBuildError::ResourceLimit`
				// payload extension (dimension, limit, saturated count) is the
				// matching follow-up on this route's consumer boundary.
				CandidateError::RelationCauseLimitExceeded { rule, .. } => {
					LoweringFailure::ResourceLimit { rule }
				}
				other => LoweringFailure::Internal(format!("candidate construction failed: {other:?}")),
			},
			LoweringError::SemanticConsistency { operation } => {
				LoweringFailure::Internal(format!("semantic consistency check failed: {operation}"))
			}
		}
	}
}

/// Source-projected failures of deterministic lowering.
///
/// Cases that require provenance-preserving topology determinization are
/// reported as `RequiresDeterminization`; this lowering rejects them rather
/// than merging source-distinct origins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum LoweringError {
	RequiresDeterminization {
		rule: String,
		rule_id: SourceRuleId,
		rule_span: Span,
		from: Option<OccurrenceId>,
		symbol: PositionSymbol,
		destinations: Vec<OccurrenceId>,
		spans: Vec<Span>,
		causes: Vec<RelationCause>,
	},
	StructurallyNullableRepeatedOperand {
		rule: String,
		occurrence: OccurrenceId,
		span: Span,
	},
	Publication {
		operation: &'static str,
		message: String,
	},
	NodeIdOverflow {
		rule: String,
		node: usize,
	},
	Candidate(CandidateError),
	SemanticConsistency {
		operation: &'static str,
	},
}

/// One-node result of the structural repeat summary: the subexpression's
/// structural nullability plus the first invalid repeat operator it contains.
///
/// The two fields are computed together precisely because the invalid-repeat
/// decision consumes nullability: `b(e)` is the first invalid `*`/`+` in the
/// subtree in authored preorder, and "invalid" means the operator's *operand*
/// is structurally nullable — a fact only the operand's summary carries.
/// Computing nullability alone (and separately re-walking for the operator)
/// was the old route's cost; computing them in one postorder walk is linear in
/// the tree and allocates nothing beyond the recursion the tree depth already
/// costs the parser that built it.
pub(super) struct RepeatCheck {
	/// Structural nullability of the subexpression over authored consuming
	/// positions. A leaf — literal or reference, including a reference whose
	/// callee is language-nullable — is one consuming position and is never
	/// nullable here: recursive call/return nullability belongs to parser
	/// analysis, never to this authored-structure layer. This is the same
	/// structural relation whose inductive definition
	/// [`crate::component::PositionRelations::derive_bounded`] implements
	/// alongside its sets; the grammar test root pins the two against an
	/// independent Python oracle over shared generated trees
	/// (`nullability-agreement-20261213`).
	pub(super) nullable: bool,
	/// The first `*`/`+` whose operand is structurally nullable, in the exact
	/// preorder the old per-node validation produced: each invalid enclosing
	/// repeat precedes its descendants (the operator is checked before its
	/// operand subtree is examined for further offenders), and among siblings
	/// the earliest authored subtree wins. The pair is the operator's own
	/// occurrence and span, so the diagnostic keeps pointing at the operator.
	pub(super) bad: Option<(OccurrenceId, Span)>,
}

/// One structural pass over the authored expression tree; see [`RepeatCheck`].
///
/// Every child is visited even where a boolean AND/OR could short-circuit: a
/// short-circuit that skips a subtree can drop the first invalid operator that
/// subtree contains. The fold's result must identify the same operator as a
/// full preorder walk, so only the *booleans* combine with short-circuit-free
/// arithmetic, never the *traversal*.
pub(super) fn repeat_check(expression: &Expression) -> RepeatCheck {
	match &expression.kind {
		// Atomic authored positions consume one terminal or one call.
		ExpressionKind::Literal(_) | ExpressionKind::Reference { .. } => {
			RepeatCheck { nullable: false, bad: None }
		}
		ExpressionKind::Group(inner) => repeat_check(inner),
		// An enclosure is nullable; its operand's offending operators stay as-is.
		ExpressionKind::Optional(inner) => RepeatCheck { nullable: true, ..repeat_check(inner) },
		// `*` is nullable whatever its operand; `+` inherits nullability from
		// its operand. Both are invalid exactly when their operand is
		// structurally nullable — and the operator's own invalidity precedes
		// any descendant offender, matching the old preorder.
		ExpressionKind::ZeroOrMore(inner) | ExpressionKind::OneOrMore(inner) => {
			let operand = repeat_check(inner);
			let bad = if operand.nullable { Some((expression.id, expression.span)) } else { operand.bad };
			let nullable = matches!(&expression.kind, ExpressionKind::ZeroOrMore(_)) || operand.nullable;
			RepeatCheck { nullable, bad }
		}
		ExpressionKind::Sequence(parts) | ExpressionKind::Alternation(parts) => {
			let sequence = matches!(&expression.kind, ExpressionKind::Sequence(_));
			let mut out = RepeatCheck { nullable: sequence, bad: None };
			for part in parts {
				let child = repeat_check(part);
				out.nullable =
					if sequence { out.nullable && child.nullable } else { out.nullable || child.nullable };
				if out.bad.is_none() {
					out.bad = child.bad;
				}
			}
			out
		}
		ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
			// Honest domain fact, not a convenience: the grammar lexer has no
			// `{` token (any brace is an `InvalidCharacter` refusal) and the
			// grammar cursor keeps the shared `counted_repetition` hook's
			// consume-nothing default, so no parser-produced grammar tree can
			// contain a count node, and the grammar atom domain is empty. A
			// grammar extension adding count syntax must revisit this fold with
			// the algebra's caution: generic scalar-count nullability is
			// `min == 0 || nullable(operand)`, while the validity of that
			// multiplicity under a repeat is a domain decision this fold cannot
			// make by analogy.
			unreachable!("grammar source has no domain atoms or counted repetition")
		}
	}
}

/// Reject structurally nullable repetition before publication.
///
/// Zero-consumption repetition can induce unbounded iteration/source-path multiplicity,
/// which is outside the bounded source-tight lowering model.
///
/// This is a limit of this publication model, and it is deliberately not the lexical
/// frontend's decision on a similarly shaped expression. The lexical frontend accepts a
/// nullable operand under a count or a loop — `("a"?){2}` and `("a"?)*` are both
/// admissible there — because a repetition operator bounds how many times an operand may
/// contribute, not whether one contribution can be empty, and it refuses only a rule that
/// is nullable *as a whole*; the law and the enforcing layer are recorded at the
/// nullability computation in [`crate::lex::regular`]. Nothing here can take the same
/// step by analogy: this refusal exists because lowering must keep each authored position
/// relation finite and source-tight, which is a property of bounded publication rather
/// than of the operator. So the two frontends genuinely differ today for `*` and `+` over
/// a nullable operand, and that difference is open rather than resolved. It cannot be
/// settled by copying the lexical rule either: the authored grammar language has no
/// counted-repetition spelling at all, so a count over a nullable operand is not a shape
/// any published grammar shape can yet denote, and adding one would have to answer this
/// refusal on its own terms.
///
/// The decision runs on the [`repeat_check`] fold before candidate construction,
/// deliberately without deriving any position relation: this stage needs only
/// authored-structure nullability, and deriving the full positional relation
/// here would materialize — before the construction stage's cause budget can
/// refuse — exactly the wide relation that budget exists to bound. The
/// diagnostic consumes the fold's first-invalid operator (occurrence and span),
/// so repeated refusal keeps the operator-anchored span the per-node walk
/// produced, and refuses the same operator the per-node walk refused.
#[allow(clippy::result_large_err)]
pub(super) fn reject_nullable_repetition(
	rule: &str,
	expression: &Expression,
) -> Result<(), LoweringError> {
	if let Some((occurrence, span)) = repeat_check(expression).bad {
		return Err(LoweringError::StructurallyNullableRepeatedOperand {
			rule: rule.into(),
			occurrence,
			span,
		});
	}
	Ok(())
}

/// The source diagnostic intentionally retains all collision evidence.
#[allow(clippy::result_large_err)]
pub(super) fn validate_deterministic(candidate: &ComponentCandidate) -> Result<(), LoweringError> {
	let mut outgoing: BTreeMap<
		usize,
		BTreeMap<PositionSymbol, Vec<&super::candidate::PositionTransition>>,
	> = BTreeMap::new();
	for edge in &candidate.transitions {
		outgoing.entry(edge.from).or_default().entry(edge.symbol.clone()).or_default().push(edge);
	}
	for (from, groups) in outgoing {
		for (symbol, edges) in groups {
			if edges.len() > 1 {
				let destinations = edges.iter().map(|edge| edge.occurrence).collect::<Vec<_>>();
				let causes = edges.iter().flat_map(|edge| edge.causes.iter().cloned()).collect::<Vec<_>>();
				let spans = edges
					.iter()
					.filter_map(|edge| candidate.states.get(edge.to).map(|state| state.span))
					.collect::<Vec<_>>();
				return Err(LoweringError::RequiresDeterminization {
					rule: candidate.rule_name.clone(),
					rule_id: candidate.source_rule,
					rule_span: candidate.rule_name_span,
					from: candidate.states.get(from).and_then(|state| state.occurrence),
					symbol,
					destinations,
					spans,
					causes,
				});
			}
		}
	}
	Ok(())
}
