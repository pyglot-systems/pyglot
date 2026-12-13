use std::collections::BTreeMap;

use super::ast::{Expression, ExpressionKind};
use super::candidate::{CandidateError, ComponentCandidate, PositionSymbol};
use super::positions::{PositionRelations, RelationCause};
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
	RequiresDeterminization { rule: String, span: Span },
	StructurallyNullableRepeatedOperand { rule: String, span: Span },
	ResourceLimit { rule: String },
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
				// on authored input, so it renders as the engineering statement it
				// is rather than the structural-failure Debug shape the other
				// candidate arms keep: the typed cause name with its saturated
				// count, the authored rule identity, and the remedy. This mirrors
				// the budget arm of `lex::scanner_bridge::compile_shared_position`.
				// It stays in this path's existing Internal projection because
				// this budget wiring adds no public error variant, and not into
				// `ResourceLimit`, whose established shape carries only a rule name
				// (node-id exhaustion) and whose contract is a representational
				// limit, not a gate that reports the saturated membership count
				// against its budget; promoting this class there is the identified
				// upgrade if machine classification ever needs it — the same
				// decision the lexical budget arm recorded for its `Backend` class.
				CandidateError::RelationCauseLimitExceeded { rule, causes, limit } => {
					LoweringFailure::Internal(format!(
						"grammar publication route: rule {rule:?} exceeded the relation-cause \
                         budget (RelationCauseLimitExceeded {{ causes: {causes}, limit: {limit} \
                         }}): its structural FOLLOW relation is too wide, so it is refused \
                         before any position pair is materialised — split the rule or narrow \
                         its optional and repeated groups"
					))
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
#[allow(clippy::result_large_err)]
pub(super) fn reject_nullable_repetition(
	rule: &str,
	expression: &Expression,
	occurrence_count: usize,
) -> Result<(), LoweringError> {
	if let ExpressionKind::ZeroOrMore(inner) = &expression.kind {
		// The grammar frontend has no counted-repetition syntax, so a repeated
		// operand tree cannot contain a count node; the algebra's typed refusal
		// is unreachable for parser-produced trees. A future grammar extension
		// that adds counts must revisit this with a typed refusal path.
		let nullable = PositionRelations::derive(inner, occurrence_count)
			.expect("grammar source has no counted repetition")
			.position_nullable;
		if nullable {
			return Err(LoweringError::StructurallyNullableRepeatedOperand {
				rule: rule.into(),
				occurrence: expression.id,
				span: expression.span,
			});
		}
	}
	// A one-or-more over a structurally nullable operand inherits nullability
	// from the operand. Its collapsed position language is representable, but the
	// current source-tight bounded lowering does not preserve the unbounded
	// zero-consumption iteration/source-path multiplicity of such repetition.
	// Reject it under the same bounded publication capability as nullable `*`.
	if let ExpressionKind::OneOrMore(inner) = &expression.kind {
		// Same unreachability argument as the zero-or-more branch above.
		let nullable = PositionRelations::derive(inner, occurrence_count)
			.expect("grammar source has no counted repetition")
			.position_nullable;
		if nullable {
			return Err(LoweringError::StructurallyNullableRepeatedOperand {
				rule: rule.into(),
				occurrence: expression.id,
				span: expression.span,
			});
		}
	}
	match &expression.kind {
		ExpressionKind::Group(inner)
		| ExpressionKind::Optional(inner)
		| ExpressionKind::ZeroOrMore(inner)
		| ExpressionKind::OneOrMore(inner) => reject_nullable_repetition(rule, inner, occurrence_count)?,
		ExpressionKind::Sequence(parts) | ExpressionKind::Alternation(parts) => {
			for part in parts {
				reject_nullable_repetition(rule, part, occurrence_count)?;
			}
		}
		ExpressionKind::Literal(_) | ExpressionKind::Reference { .. } => {}
		ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
			unreachable!("grammar source has no domain atoms or counted repetition")
		}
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
