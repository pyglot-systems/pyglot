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
		ExpressionKind::Repeat(inner) => wrap_positions(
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
		ExpressionKind::Alternative(parts) => {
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
		ExpressionKind::Repeat(_) => graph.singleton(
			entity(rule, expression.id, expression.span, SourceEntityKind::RepeatZero),
			Vec::new(),
		),
		ExpressionKind::Alternative(parts) => {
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
	}
}
