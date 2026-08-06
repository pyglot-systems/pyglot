use super::super::ast::ExpressionKind;
use super::super::parse_and_resolve;
use std::collections::BTreeSet;

use super::super::positions::{PositionRelations, RelationCause};
use super::super::semantics::{SourceEntityKind, derive_rule};
use super::super::span::SourceRuleId;

#[test]
fn positions_preserve_atomic_nullable_callee_calls() {
	let source = parse_and_resolve("axiom A; A = B \"x\"; B = \"y\"?;").unwrap();
	let relations = PositionRelations::derive(&source.rules[0].expression, source.references.len());
	assert!(!relations.position_nullable);
	assert_eq!(relations.first_positions.len(), 1);
	assert_eq!(relations.last_positions.len(), 1);
	let first = *relations.first_positions.first().unwrap();
	let last = *relations.last_positions.first().unwrap();
	assert!(relations.follow_positions[first.0].contains(&last));
}

#[test]
fn repeated_positions_follow_their_first_positions() {
	let source = parse_and_resolve("axiom A; A = (\"a\" | \"b\")*;").unwrap();
	let relations = PositionRelations::derive(&source.rules[0].expression, source.references.len());
	assert!(relations.position_nullable);
	for position in &relations.last_positions {
		assert_eq!(relations.follow_positions[position.0], relations.first_positions);
	}
}

#[test]
fn relation_causes_are_complete_and_deterministic() {
	for text in [
		"axiom A; A = \"a\";",
		"axiom A; A = \"a\" \"b\";",
		"axiom A; A = \"a\" | \"b\";",
		"axiom A; A = (\"a\");",
		"axiom A; A = \"a\"?;",
		"axiom A; A = \"a\"*;",
		"axiom A; A = (\"a\" | \"b\")*;",
		"axiom A; A = \"a\" (\"b\" \"c\")?;",
		"axiom A; A = B \"x\"; B = \"y\"?;",
		"axiom A; A = \"x\" | \"x\";",
	] {
		let source = parse_and_resolve(text).unwrap();
		let relations = PositionRelations::derive(&source.rules[0].expression, source.references.len());
		for position in &relations.first_positions {
			assert!(!relations.first_causes[position].is_empty(), "{text}");
		}
		for position in &relations.last_positions {
			assert!(!relations.last_causes[position].is_empty(), "{text}");
		}
		for (from, destinations) in relations.follow_positions.iter().enumerate() {
			for destination in destinations {
				assert!(
					!relations.follow_causes[&(super::super::span::OccurrenceId(from), *destination)]
						.is_empty(),
					"{text}"
				);
			}
		}
		if relations.position_nullable {
			assert!(!relations.nullable_causes.is_empty(), "{text}");
		}
		let repeat = PositionRelations::derive(&source.rules[0].expression, source.references.len());
		assert_eq!(relations, repeat, "{text}");
	}
}

#[test]
fn literal_and_sequence_causes_are_exact() {
	let source = parse_and_resolve("axiom A; A = \"a\";").unwrap();
	let expression = &source.rules[0].expression;
	let relations = PositionRelations::derive(expression, source.references.len());
	assert_eq!(relations.first_positions.iter().copied().collect::<Vec<_>>(), vec![expression.id]);
	assert!(
		relations.first_causes[&expression.id]
			.contains(&RelationCause::RootFirst { occurrence: expression.id, span: expression.span })
	);
	assert!(
		relations.last_causes[&expression.id]
			.contains(&RelationCause::RootLast { occurrence: expression.id, span: expression.span })
	);
	assert!(relations.follow_causes.is_empty());
	let source = parse_and_resolve("axiom A; A = \"a\" \"b\";").unwrap();
	let expression = &source.rules[0].expression;
	let ExpressionKind::Sequence(parts) = &expression.kind else { panic!() };
	let (left, right) = (&parts[0], &parts[1]);
	let relations = PositionRelations::derive(expression, source.references.len());
	assert!(relations.follow_causes[&(left.id, right.id)].contains(
		&RelationCause::SequenceBoundary {
			operator: expression.id,
			span: expression.span,
			from: left.id,
			to: right.id
		}
	));
}

#[test]
fn alternative_optional_and_repeat_cause_sets_are_exact() {
	let source = parse_and_resolve("axiom A; A = \"a\" | \"b\";").unwrap();
	let root = &source.rules[0].expression;
	let ExpressionKind::Alternative(parts) = &root.kind else { panic!() };
	let relations = PositionRelations::derive(root, source.references.len());
	for part in parts {
		assert_eq!(
			relations.first_causes[&part.id],
			BTreeSet::from([
				RelationCause::AlternativeBranch {
					operator: root.id,
					span: root.span,
					occurrence: part.id
				},
				RelationCause::RootFirst { occurrence: part.id, span: root.span }
			])
		);
		assert_eq!(
			relations.last_causes[&part.id],
			BTreeSet::from([
				RelationCause::AlternativeBranch {
					operator: root.id,
					span: root.span,
					occurrence: part.id
				},
				RelationCause::RootLast { occurrence: part.id, span: root.span }
			])
		);
	}
	let source = parse_and_resolve("axiom A; A = \"a\"?;").unwrap();
	let root = &source.rules[0].expression;
	let ExpressionKind::Optional(inner) = &root.kind else { panic!() };
	let relations = PositionRelations::derive(root, source.references.len());
	assert_eq!(
		relations.nullable_causes,
		BTreeSet::from([
			RelationCause::OptionalEnclosure { operator: root.id, span: root.span, occurrence: root.id },
			RelationCause::RootNullable { occurrence: root.id, span: root.span }
		])
	);
	assert!(relations.first_causes[&inner.id].contains(&RelationCause::OptionalEnclosure {
		operator: root.id,
		span: root.span,
		occurrence: inner.id
	}));
	let source = parse_and_resolve("axiom A; A = \"a\"*;").unwrap();
	let root = &source.rules[0].expression;
	let ExpressionKind::Repeat(inner) = &root.kind else { panic!() };
	let relations = PositionRelations::derive(root, source.references.len());
	assert_eq!(
		relations.follow_causes[&(inner.id, inner.id)],
		BTreeSet::from([RelationCause::RepeatLoop {
			operator: root.id,
			span: root.span,
			from: inner.id,
			to: inner.id
		}])
	);
	assert!(relations.first_causes[&inner.id].contains(&RelationCause::RepeatEnclosure {
		operator: root.id,
		span: root.span,
		occurrence: inner.id
	}));
}

#[test]
fn regression_atomic_leaves_are_seeded_before_enclosure_causes() {
	let source = parse_and_resolve("axiom A; A = (B); B = \"x\";").unwrap();
	let root = &source.rules[0].expression;
	let ExpressionKind::Group(reference) = &root.kind else { panic!() };
	let relations = PositionRelations::derive(root, source.references.len());
	assert_eq!(
		relations.first_causes[&reference.id],
		BTreeSet::from([
			RelationCause::GroupEnclosure {
				operator: root.id,
				span: root.span,
				occurrence: reference.id
			},
			RelationCause::RootFirst { occurrence: reference.id, span: root.span }
		])
	);
	assert_eq!(
		relations.last_causes[&reference.id],
		BTreeSet::from([
			RelationCause::GroupEnclosure {
				operator: root.id,
				span: root.span,
				occurrence: reference.id
			},
			RelationCause::RootLast { occurrence: reference.id, span: root.span }
		])
	);
}

#[test]
fn nullable_alternatives_keep_or_derivations_separate_from_local_causes() {
	let source = parse_and_resolve("axiom A; A = \"a\"? | \"b\"?;").unwrap();
	let mut graph = super::super::semantics::JustificationGraph::new();
	let semantics = derive_rule(SourceRuleId(0), &source.rules[0], &mut graph);
	assert_eq!(graph.alternatives(semantics.nullable).len(), 2);
	assert_eq!(graph.alternatives(semantics.entry).len(), 1);
	assert_eq!(semantics.positions.len(), 2);
	let entities = graph.entities(semantics.nullable);
	let branches = entities
		.iter()
		.filter(|entity| matches!(entity.kind, SourceEntityKind::AlternativeBranch { .. }))
		.collect::<Vec<_>>();
	assert_eq!(branches.len(), 2);
	assert_ne!(branches[0].kind, branches[1].kind);
	assert!(entities.iter().any(|entity| entity.kind == SourceEntityKind::OptionalBypass));
}

#[test]
fn one_optional_has_one_nullable_justification() {
	let source = parse_and_resolve("axiom A; A = \"a\"?;").unwrap();
	let mut graph = super::super::semantics::JustificationGraph::new();
	let semantics = derive_rule(SourceRuleId(0), &source.rules[0], &mut graph);
	assert_eq!(graph.alternatives(semantics.nullable).len(), 1);
	let entities = graph.entities(semantics.nullable);
	assert_eq!(
		entities.iter().filter(|entity| entity.kind == SourceEntityKind::OptionalBypass).count(),
		1
	);
}
