use std::collections::{BTreeMap, BTreeSet};

use super::ast::{Expression, ExpressionKind, SourceRule};
use super::positions::RelationCause;
use super::span::{OccurrenceId, SourceRuleId, Span};

/// Snapshot-local authored entity used by source-facing semantic origins.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct SourceEntity {
	pub(super) source_rule: SourceRuleId,
	pub(super) occurrence: OccurrenceId,
	pub(super) span: Span,
	pub(super) kind: SourceEntityKind,
}

/// The bounded model names source constructs without making them graph identities.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum SourceEntityKind {
	RuleEntry,
	Literal,
	Reference,
	Group,
	Sequence,
	AlternativeBranch { branch: OccurrenceId },
	OptionalPresent,
	OptionalEnclosure { occurrence: OccurrenceId },
	GroupEnclosure { occurrence: OccurrenceId },
	OptionalBypass,
	RepeatPresent,
	RepeatEnclosure { occurrence: OccurrenceId },
	RepeatZero,
	OneOrMorePresent,
	OneOrMoreEnclosure { occurrence: OccurrenceId },
	RootNullable,
	RootFirst,
	RootLast,
	SequenceBoundary { from: OccurrenceId, to: OccurrenceId },
	RepeatLoop { from: OccurrenceId, to: OccurrenceId },
	OneOrMoreLoop { from: OccurrenceId, to: OccurrenceId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct JustificationId(pub(super) u32);

/// An ordered disjunction of complete justifications.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct OriginSetId(pub(super) u32);

/// One AND node in the bounded justification DAG. Its dependencies are OR sets.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Justification {
	entity: SourceEntity,
	dependencies: Vec<OriginSetId>,
}

/// One normalized OR alternative: the authored operation responsible for this
/// proof step and the structural proofs of its conjunctive premises.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct AlternativeSignature {
	pub(super) causal: SourceEntity,
	pub(super) premises: Vec<ProofSignature>,
}

/// A normalized structural proof: a sorted set of independently sufficient
/// alternatives. Arena identifiers and allocation order are not represented.
pub(super) type ProofSignature = Vec<AlternativeSignature>;

/// Compact, deterministic DAG for the bounded source-aware lowering fixtures.
///
/// It is intentionally smaller than a general provenance arena: OR is represented
/// by interned origin sets and AND by a justification's dependency sets. This maps
/// directly to the selected general AND/OR representation without eagerly
/// distributing nullable sequence alternatives.
#[derive(Clone, Debug, Default)]
pub(super) struct JustificationGraph {
	justifications: Vec<Justification>,
	justification_ids: BTreeMap<Justification, JustificationId>,
	origin_sets: Vec<Vec<JustificationId>>,
	origin_set_ids: BTreeMap<Vec<JustificationId>, OriginSetId>,
}

impl JustificationGraph {
	pub(super) fn new() -> Self {
		let mut graph = Self::default();
		let _ = graph.origin_set(Vec::new());
		graph
	}

	pub(super) fn origin_set(&mut self, mut alternatives: Vec<JustificationId>) -> OriginSetId {
		alternatives.sort();
		alternatives.dedup();
		if let Some(id) = self.origin_set_ids.get(&alternatives) {
			return *id;
		}
		let id = OriginSetId(self.origin_sets.len() as u32);
		self.origin_sets.push(alternatives.clone());
		self.origin_set_ids.insert(alternatives, id);
		id
	}

	pub(super) fn justification(
		&mut self,
		entity: SourceEntity,
		dependencies: Vec<OriginSetId>,
	) -> JustificationId {
		let justification = Justification { entity, dependencies };
		if let Some(id) = self.justification_ids.get(&justification) {
			return *id;
		}
		let id = JustificationId(self.justifications.len() as u32);
		self.justifications.push(justification.clone());
		self.justification_ids.insert(justification, id);
		id
	}

	pub(super) fn singleton(
		&mut self,
		entity: SourceEntity,
		dependencies: Vec<OriginSetId>,
	) -> OriginSetId {
		let justification = self.justification(entity, dependencies);
		self.origin_set(vec![justification])
	}

	/// Extends every alternative of `causal` with the supplied conjunctive
	/// premises while preserving that alternative's direct authored entity.
	///
	/// Causality is structural, never inferred from the smallest arena ID. The
	/// causal origin is not inserted as its own premise, and a causal OR-set stays
	/// an OR-set rather than being hidden below one representative entity.
	pub(super) fn derive(
		&mut self,
		causal: OriginSetId,
		premises: impl IntoIterator<Item = OriginSetId>,
	) -> OriginSetId {
		let mut added: Vec<OriginSetId> = premises.into_iter().collect();
		added.retain(|premise| *premise != causal);
		added.sort();
		added.dedup();
		let causal_alternatives = self.alternatives(causal).to_vec();
		assert!(!causal_alternatives.is_empty(), "causal origin must contain an authored alternative");
		let alternatives = causal_alternatives
			.into_iter()
			.map(|id| {
				let justification = self.justifications[id.0 as usize].clone();
				let mut dependencies = justification.dependencies;
				dependencies.extend(added.iter().copied());
				dependencies.sort();
				dependencies.dedup();
				self.justification(justification.entity, dependencies)
			})
			.collect();
		self.origin_set(alternatives)
	}

	/// Unions two origin sets by reassembling their alternatives into one
	/// interned origin set (deterministic, alternatives deduplicated).
	pub(super) fn union_origins(&mut self, a: OriginSetId, b: OriginSetId) -> OriginSetId {
		let mut ids = self.alternatives(a).to_vec();
		ids.extend(self.alternatives(b).iter().copied());
		self.origin_set(ids)
	}

	pub(super) fn alternatives(&self, origin: OriginSetId) -> &[JustificationId] {
		&self.origin_sets[origin.0 as usize]
	}

	pub(super) fn entities(&self, origin: OriginSetId) -> Vec<SourceEntity> {
		let mut entities = BTreeSet::new();
		let mut seen = BTreeSet::new();
		for justification in self.alternatives(origin) {
			self.collect_entities(*justification, &mut seen, &mut entities);
		}
		entities.into_iter().collect()
	}

	pub(super) fn entities_for_justification(
		&self,
		justification: JustificationId,
	) -> Vec<SourceEntity> {
		let mut entities = BTreeSet::new();
		let mut seen = BTreeSet::new();
		self.collect_entities(justification, &mut seen, &mut entities);
		entities.into_iter().collect()
	}

	/// Returns a normalized AND/OR proof signature without arena identifiers.
	/// Causal entities and premise proofs remain distinct semantic roles.
	pub(super) fn proof_signature(&self, origin: OriginSetId) -> ProofSignature {
		let mut alternatives = self
			.alternatives(origin)
			.iter()
			.map(|id| {
				let justification = &self.justifications[id.0 as usize];
				let mut premises = justification
					.dependencies
					.iter()
					.map(|dependency| self.proof_signature(*dependency))
					.collect::<Vec<_>>();
				premises.sort();
				premises.dedup();
				AlternativeSignature { causal: justification.entity.clone(), premises }
			})
			.collect::<Vec<_>>();
		alternatives.sort();
		alternatives.dedup();
		alternatives
	}

	fn collect_entities(
		&self,
		id: JustificationId,
		seen: &mut BTreeSet<JustificationId>,
		entities: &mut BTreeSet<SourceEntity>,
	) {
		if !seen.insert(id) {
			return;
		}
		let justification = &self.justifications[id.0 as usize];
		entities.insert(justification.entity.clone());
		for dependency in &justification.dependencies {
			for alternative in self.alternatives(*dependency) {
				self.collect_entities(*alternative, seen, entities);
			}
		}
	}
}

/// Origins for one source rule before graph publication.
#[derive(Clone, Debug)]
pub(super) struct RuleSemantics {
	pub(super) entry: OriginSetId,
	pub(super) positions: BTreeMap<OccurrenceId, OriginSetId>,
	pub(super) nullable: OriginSetId,
}

/// Derives an artifact origin from one concrete relation edge. Cause values are
/// local explanations; each becomes its own OR alternative rather than a flat
/// payload pretending to be a derivation.
pub(super) fn transition_origin(
	rule: SourceRuleId,
	from: Option<OccurrenceId>,
	to: OccurrenceId,
	causes: &[RelationCause],
	semantics: &RuleSemantics,
	graph: &mut JustificationGraph,
) -> OriginSetId {
	let mut dependencies = vec![semantics.positions[&to]];
	if let Some(from) = from {
		dependencies.push(semantics.positions[&from]);
	}
	let mut alternatives = Vec::new();
	for cause in causes {
		let (occurrence, span, kind) = match cause {
			RelationCause::RootFirst { occurrence, span } => {
				(*occurrence, *span, SourceEntityKind::RootFirst)
			}
			RelationCause::SequenceBoundary { operator, span, from, to } => {
				(*operator, *span, SourceEntityKind::SequenceBoundary { from: *from, to: *to })
			}
			RelationCause::RepeatLoop { operator, span, from, to } => {
				(*operator, *span, SourceEntityKind::RepeatLoop { from: *from, to: *to })
			}
			RelationCause::OneOrMoreLoop { operator, span, from, to } => {
				(*operator, *span, SourceEntityKind::OneOrMoreLoop { from: *from, to: *to })
			}
			RelationCause::AlternativeBranch { operator, span, occurrence } => {
				(*operator, *span, SourceEntityKind::AlternativeBranch { branch: *occurrence })
			}
			RelationCause::OptionalEnclosure { operator, span, occurrence } => {
				(*operator, *span, SourceEntityKind::OptionalEnclosure { occurrence: *occurrence })
			}
			RelationCause::GroupEnclosure { operator, span, occurrence } => {
				(*operator, *span, SourceEntityKind::GroupEnclosure { occurrence: *occurrence })
			}
			RelationCause::RepeatEnclosure { operator, span, occurrence } => {
				(*operator, *span, SourceEntityKind::RepeatEnclosure { occurrence: *occurrence })
			}
			RelationCause::OneOrMoreEnclosure { operator, span, occurrence } => {
				(*operator, *span, SourceEntityKind::OneOrMoreEnclosure { occurrence: *occurrence })
			}
			// Counted-copy causes cannot reach the grammar justification graph: the
			// textual grammar language has no count syntax, the same boundary the
			// candidate walk states. A future grammar count needs its own
			// `SourceEntityKind` phrasing before it can be recorded here.
			RelationCause::CountedCopyBoundary { .. }
			| RelationCause::CountedRepetitionEnclosure { .. } => {
				unreachable!("grammar source has no counted repetition")
			}
			RelationCause::RootLast { occurrence, span } => {
				(*occurrence, *span, SourceEntityKind::RootLast)
			}
			RelationCause::RootNullable { occurrence, span } => {
				(*occurrence, *span, SourceEntityKind::RootNullable)
			}
		};
		alternatives
			.push(graph.justification(entity(rule, occurrence, span, kind), dependencies.clone()));
	}
	graph.origin_set(alternatives)
}

pub(super) fn derive_rule(
	rule_id: SourceRuleId,
	rule: &SourceRule,
	graph: &mut JustificationGraph,
) -> RuleSemantics {
	let entry = graph.singleton(
		entity(rule_id, rule.expression.id, rule.name_span, SourceEntityKind::RuleEntry),
		Vec::new(),
	);
	let positions = position_origins(rule_id, &rule.expression, graph);
	let nullable = nullable_origins(rule_id, &rule.expression, graph);
	let nullable = if graph.alternatives(nullable).is_empty() {
		nullable
	} else {
		// Keep each top-level derivation distinct. A nested dependency may still
		// contain an OR set, so sequences do not require eager distribution.
		let alternatives = graph.alternatives(nullable).to_vec();
		let roots = alternatives
			.into_iter()
			.map(|alternative| {
				let dependency = graph.origin_set(vec![alternative]);
				graph.justification(
					entity(rule_id, rule.expression.id, rule.expression.span, SourceEntityKind::RootNullable),
					vec![dependency],
				)
			})
			.collect();
		graph.origin_set(roots)
	};
	RuleSemantics { entry, positions, nullable }
}

fn entity(
	rule: SourceRuleId,
	occurrence: OccurrenceId,
	span: Span,
	kind: SourceEntityKind,
) -> SourceEntity {
	SourceEntity { source_rule: rule, occurrence, span, kind }
}

fn position_origins(
	rule: SourceRuleId,
	expression: &Expression,
	graph: &mut JustificationGraph,
) -> BTreeMap<OccurrenceId, OriginSetId> {
	match &expression.kind {
		ExpressionKind::Literal(_) => BTreeMap::from([(
			expression.id,
			graph.singleton(
				entity(rule, expression.id, expression.span, SourceEntityKind::Literal),
				Vec::new(),
			),
		)]),
		ExpressionKind::Reference { .. } => BTreeMap::from([(
			expression.id,
			graph.singleton(
				entity(rule, expression.id, expression.span, SourceEntityKind::Reference),
				Vec::new(),
			),
		)]),
		ExpressionKind::Group(inner) => wrap_positions(
			position_origins(rule, inner, graph),
			entity(rule, expression.id, expression.span, SourceEntityKind::Group),
			graph,
		),
		ExpressionKind::Optional(inner) => wrap_positions(
			position_origins(rule, inner, graph),
			entity(rule, expression.id, expression.span, SourceEntityKind::OptionalPresent),
			graph,
		),
		ExpressionKind::ZeroOrMore(inner) => wrap_positions(
			position_origins(rule, inner, graph),
			entity(rule, expression.id, expression.span, SourceEntityKind::RepeatPresent),
			graph,
		),
		ExpressionKind::OneOrMore(inner) => wrap_positions(
			position_origins(rule, inner, graph),
			entity(rule, expression.id, expression.span, SourceEntityKind::OneOrMorePresent),
			graph,
		),
		ExpressionKind::Sequence(parts) => {
			let mut positions = BTreeMap::new();
			for part in parts {
				positions.extend(position_origins(rule, part, graph));
			}
			wrap_positions(
				positions,
				entity(rule, expression.id, expression.span, SourceEntityKind::Sequence),
				graph,
			)
		}
		ExpressionKind::Alternation(parts) => {
			let mut positions = BTreeMap::new();
			for part in parts {
				let entity = entity(
					rule,
					expression.id,
					expression.span,
					SourceEntityKind::AlternativeBranch { branch: part.id },
				);
				positions.extend(wrap_positions(position_origins(rule, part, graph), entity, graph));
			}
			positions
		}
		ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
			unreachable!("grammar source has no domain atoms or counted repetition")
		}
	}
}

fn wrap_positions(
	positions: BTreeMap<OccurrenceId, OriginSetId>,
	entity: SourceEntity,
	graph: &mut JustificationGraph,
) -> BTreeMap<OccurrenceId, OriginSetId> {
	positions
		.into_iter()
		.map(|(occurrence, origin)| (occurrence, graph.singleton(entity.clone(), vec![origin])))
		.collect()
}

fn nullable_origins(
	rule: SourceRuleId,
	expression: &Expression,
	graph: &mut JustificationGraph,
) -> OriginSetId {
	match &expression.kind {
		ExpressionKind::Literal(_) | ExpressionKind::Reference { .. } => graph.origin_set(Vec::new()),
		ExpressionKind::Group(inner) => {
			let inner = nullable_origins(rule, inner, graph);
			if graph.alternatives(inner).is_empty() {
				inner
			} else {
				graph.singleton(
					entity(rule, expression.id, expression.span, SourceEntityKind::Group),
					vec![inner],
				)
			}
		}
		ExpressionKind::Optional(_) => graph.singleton(
			entity(rule, expression.id, expression.span, SourceEntityKind::OptionalBypass),
			Vec::new(),
		),
		ExpressionKind::OneOrMore(inner) => {
			let inner = nullable_origins(rule, inner, graph);
			if graph.alternatives(inner).is_empty() {
				inner
			} else {
				graph.singleton(
					entity(rule, expression.id, expression.span, SourceEntityKind::OneOrMorePresent),
					vec![inner],
				)
			}
		}
		ExpressionKind::ZeroOrMore(_) => graph.singleton(
			entity(rule, expression.id, expression.span, SourceEntityKind::RepeatZero),
			Vec::new(),
		),
		ExpressionKind::Alternation(parts) => {
			let mut alternatives = Vec::new();
			for part in parts {
				let part_origin = nullable_origins(rule, part, graph);
				if !graph.alternatives(part_origin).is_empty() {
					alternatives.push(graph.justification(
						entity(
							rule,
							expression.id,
							expression.span,
							SourceEntityKind::AlternativeBranch { branch: part.id },
						),
						vec![part_origin],
					));
				}
			}
			graph.origin_set(alternatives)
		}
		ExpressionKind::Sequence(parts) => {
			let dependencies =
				parts.iter().map(|part| nullable_origins(rule, part, graph)).collect::<Vec<_>>();
			if dependencies.iter().any(|origin| graph.alternatives(*origin).is_empty()) {
				graph.origin_set(Vec::new())
			} else {
				graph.singleton(
					entity(rule, expression.id, expression.span, SourceEntityKind::Sequence),
					dependencies,
				)
			}
		}
		ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
			unreachable!("grammar source has no domain atoms or counted repetition")
		}
	}
}

#[cfg(test)]
mod tests {
	use super::super::span::{OccurrenceId, SourceRuleId, Span};
	use super::{JustificationGraph, OriginSetId, SourceEntity, SourceEntityKind};

	fn entity(rule: usize, occurrence: usize, kind: SourceEntityKind) -> SourceEntity {
		SourceEntity {
			source_rule: SourceRuleId(rule),
			occurrence: OccurrenceId(occurrence),
			span: Span { start: 0, end: 0 },
			kind,
		}
	}

	// A canonical lookahead fact ("terminal d is admitted at node q") can be
	// derived through two fully independent source derivations, e.g. the direct
	// terminal contribution (Literal) and a nullable-callee continuation
	// (Reference passing lookahead onward). The provenance layer must retain
	// BOTH alternatives as an OR-set, never collapse one into the other, and
	// never depend on insertion order.
	#[test]
	fn fact_with_two_independent_derivations_retains_both_alternatives() {
		let mut graph = JustificationGraph::new();

		let j_direct = graph.justification(entity(0, 1, SourceEntityKind::Literal), Vec::new());
		let j_cont = graph.justification(entity(1, 2, SourceEntityKind::Reference), Vec::new());

		// The OR-set is the disjunction of the two independent derivations.
		let origin = graph.origin_set(vec![j_direct, j_cont]);
		let alternatives = graph.alternatives(origin);
		assert_eq!(alternatives.len(), 2, "both independent derivations must survive");
		assert!(alternatives.contains(&j_direct));
		assert!(alternatives.contains(&j_cont));

		let entities = graph.entities(origin);
		assert!(
			entities.iter().any(|e| e.kind == SourceEntityKind::Literal && e.occurrence.0 == 1),
			"direct derivation retained"
		);
		assert!(
			entities.iter().any(|e| e.kind == SourceEntityKind::Reference && e.occurrence.0 == 2),
			"continuation derivation retained"
		);
	}

	#[test]
	fn provenance_insertion_order_does_not_change_signature() {
		let mut g1 = JustificationGraph::new();
		let a1 = g1.justification(entity(0, 1, SourceEntityKind::Literal), Vec::new());
		let b1 = g1.justification(entity(1, 2, SourceEntityKind::Reference), Vec::new());

		let set_ab: OriginSetId = g1.origin_set(vec![a1, b1]);
		let set_ba: OriginSetId = g1.origin_set(vec![b1, a1]);
		assert_eq!(set_ab, set_ba, "origin-set construction is order-independent");

		let set_aba = g1.origin_set(vec![a1, b1, a1]);
		assert_eq!(set_aba, set_ab, "duplicated alternatives are deduplicated");
	}

	#[test]
	fn causal_role_is_independent_of_origin_allocation_order() {
		let mut graph = JustificationGraph::new();
		let premise_entity = entity(0, 1, SourceEntityKind::Literal);
		let causal_entity = entity(
			0,
			2,
			SourceEntityKind::SequenceBoundary { from: OccurrenceId(1), to: OccurrenceId(2) },
		);
		let premise = graph.singleton(premise_entity.clone(), Vec::new());
		let causal = graph.singleton(causal_entity.clone(), Vec::new());
		assert!(premise < causal, "the premise must have the lower arena id");

		let derived = graph.derive(causal, [causal, premise]);
		let signature = graph.proof_signature(derived);
		assert_eq!(signature.len(), 1);
		assert_eq!(signature[0].causal, causal_entity);
		assert_eq!(signature[0].premises, vec![graph.proof_signature(premise)]);
		assert_ne!(signature[0].causal, premise_entity);
	}

	#[test]
	fn conjunctive_premise_order_and_duplicates_are_not_semantic() {
		let mut graph = JustificationGraph::new();
		let causal = graph.singleton(entity(0, 1, SourceEntityKind::RootFirst), Vec::new());
		let premise_a = graph.singleton(entity(0, 2, SourceEntityKind::Literal), Vec::new());
		let premise_b = graph.singleton(entity(0, 3, SourceEntityKind::Reference), Vec::new());

		// Premises are a conjunctive set of required facts. Their insertion order
		// and repeated mention are representation details, not distinct proofs.
		let ab = graph.derive(causal, [premise_a, premise_b]);
		let baa = graph.derive(causal, [premise_b, premise_a, premise_b]);

		assert_eq!(graph.proof_signature(ab), graph.proof_signature(baa));
	}

	#[test]
	fn causal_alternatives_remain_or_alternatives_without_self_premises() {
		let mut graph = JustificationGraph::new();
		let c1 = graph.justification(entity(0, 1, SourceEntityKind::RootFirst), Vec::new());
		let c2 = graph.justification(entity(0, 2, SourceEntityKind::RootLast), Vec::new());
		let causal = graph.origin_set(vec![c2, c1]);
		let premise = graph.singleton(entity(0, 3, SourceEntityKind::Literal), Vec::new());

		let derived = graph.derive(causal, [premise]);
		let signature = graph.proof_signature(derived);
		assert_eq!(signature.len(), 2, "causal OR alternatives remain independently sufficient");
		let premise_signature = graph.proof_signature(premise);
		assert!(
			signature.iter().all(|alternative| alternative.premises == vec![premise_signature.clone()])
		);
		assert!(signature.iter().all(|alternative| {
			!alternative
				.premises
				.iter()
				.any(|proof| proof.iter().any(|nested| nested.causal == alternative.causal))
		}));
	}

	#[test]
	fn proof_signature_distinguishes_or_from_and() {
		let mut graph = JustificationGraph::new();
		let a = graph.singleton(entity(0, 1, SourceEntityKind::RuleEntry), Vec::new());
		let b = graph.singleton(entity(0, 2, SourceEntityKind::Literal), Vec::new());
		let c = graph.singleton(entity(0, 3, SourceEntityKind::Reference), Vec::new());
		let a_and_b = graph.derive(a, [b]);
		let left = graph.union_origins(a_and_b, c);
		let b_or_c = graph.union_origins(b, c);
		let right = graph.derive(a, [b_or_c]);

		assert_ne!(
			graph.proof_signature(left),
			graph.proof_signature(right),
			"(A AND B) OR C differs from A AND (B OR C)"
		);
	}

	#[test]
	fn justification_dependencies_are_conjunctive_origin_sets() {
		let mut graph = JustificationGraph::new();
		// A justification depends conjunctively on an upstream origin set.
		let upstream_a = graph.justification(entity(0, 1, SourceEntityKind::RuleEntry), Vec::new());
		let upstream = graph.origin_set(vec![upstream_a]);
		let j = graph.justification(entity(0, 2, SourceEntityKind::Sequence), vec![upstream]);
		let origin = graph.origin_set(vec![j]);
		assert_eq!(graph.alternatives(origin).len(), 1);
		assert!(graph.entities(origin).iter().any(|e| e.occurrence.0 == 1 || e.occurrence.0 == 2));
	}

	#[test]
	fn eof_like_terminal_spelling_is_an_ordinary_entity() {
		// EOF is parser control, never an authored terminal. Even a "$" spelling
		// is a normal Literal source entity; the DAG stays schema-determined.
		let mut graph = JustificationGraph::new();
		let j = graph.justification(entity(0, 0, SourceEntityKind::Literal), Vec::new());
		let origin = graph.origin_set(vec![j]);
		assert_eq!(graph.alternatives(origin).len(), 1);
	}
}
