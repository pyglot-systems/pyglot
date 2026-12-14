use super::super::ast::ExpressionKind;
use super::super::parse_and_resolve;
use std::collections::BTreeSet;

use super::super::positions::{PositionRelations, RelationCause};
use super::super::semantics::{SourceEntityKind, derive_rule};
use super::super::span::SourceRuleId;

#[test]
fn positions_preserve_atomic_nullable_callee_calls() {
	let source = parse_and_resolve("axiom A; A = B \"x\"; B = \"y\"?;").unwrap();
	let relations = PositionRelations::derive(&source.rules[0].expression, source.references.len())
		.expect("grammar expressions carry no counted repetition");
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
	let relations = PositionRelations::derive(&source.rules[0].expression, source.references.len())
		.expect("grammar expressions carry no counted repetition");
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
		"axiom A; A = \"a\"+;",
		"axiom A; A = (\"a\" | \"b\")*;",
		"axiom A; A = (\"a\" | \"b\")+;",
		"axiom A; A = (\"a\" \"b\")+;",
		"axiom A; A = \"a\" (\"b\" \"c\")?;",
		"axiom A; A = B \"x\"; B = \"y\"?;",
		"axiom A; A = \"x\" | \"x\";",
	] {
		let source = parse_and_resolve(text).unwrap();
		let relations = PositionRelations::derive(&source.rules[0].expression, source.references.len())
			.expect("grammar expressions carry no counted repetition");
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
		let repeat = PositionRelations::derive(&source.rules[0].expression, source.references.len())
			.expect("grammar expressions carry no counted repetition");
		assert_eq!(relations, repeat, "{text}");
	}
}

#[test]
fn literal_and_sequence_causes_are_exact() {
	let source = parse_and_resolve("axiom A; A = \"a\";").unwrap();
	let expression = &source.rules[0].expression;
	let relations = PositionRelations::derive(expression, source.references.len())
		.expect("grammar expressions carry no counted repetition");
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
	let relations = PositionRelations::derive(expression, source.references.len())
		.expect("grammar expressions carry no counted repetition");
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
	let ExpressionKind::Alternation(parts) = &root.kind else { panic!() };
	let relations = PositionRelations::derive(root, source.references.len())
		.expect("grammar expressions carry no counted repetition");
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
	let relations = PositionRelations::derive(root, source.references.len())
		.expect("grammar expressions carry no counted repetition");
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
	let ExpressionKind::ZeroOrMore(inner) = &root.kind else { panic!() };
	let relations = PositionRelations::derive(root, source.references.len())
		.expect("grammar expressions carry no counted repetition");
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
	let relations = PositionRelations::derive(root, source.references.len())
		.expect("grammar expressions carry no counted repetition");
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

#[test]
fn one_or_more_single_operand_inherits_nullability_and_loops() {
	let source = parse_and_resolve("axiom A; A = \"a\"+;").unwrap();
	let root = &source.rules[0].expression;
	let ExpressionKind::OneOrMore(inner) = &root.kind else { panic!() };
	let relations = PositionRelations::derive(root, source.references.len())
		.expect("grammar expressions carry no counted repetition");
	assert!(!relations.position_nullable, "E+ inherits non-nullable E");
	assert_eq!(relations.first_positions.iter().copied().collect::<Vec<_>>(), vec![inner.id]);
	assert_eq!(relations.last_positions.iter().copied().collect::<Vec<_>>(), vec![inner.id]);
	assert_eq!(
		relations.follow_causes[&(inner.id, inner.id)],
		BTreeSet::from([RelationCause::OneOrMoreLoop {
			operator: root.id,
			span: root.span,
			from: inner.id,
			to: inner.id
		}])
	);
	assert!(relations.first_causes[&inner.id].contains(&RelationCause::OneOrMoreEnclosure {
		operator: root.id,
		span: root.span,
		occurrence: inner.id
	}));
	assert!(relations.last_causes[&inner.id].contains(&RelationCause::OneOrMoreEnclosure {
		operator: root.id,
		span: root.span,
		occurrence: inner.id
	}));
}

#[test]
fn one_or_more_keeps_inner_sequence_boundary_and_adds_back_loop() {
	let source = parse_and_resolve("axiom A; A = (\"a\" \"b\")+;").unwrap();
	let root = &source.rules[0].expression;
	let ExpressionKind::OneOrMore(group) = &root.kind else { panic!() };
	let ExpressionKind::Group(sequence) = &group.kind else { panic!() };
	let ExpressionKind::Sequence(parts) = &sequence.kind else { panic!() };
	let (a, b) = (&parts[0], &parts[1]);
	let relations = PositionRelations::derive(root, source.references.len())
		.expect("grammar expressions carry no counted repetition");
	assert!(relations.follow_causes[&(a.id, b.id)].contains(&RelationCause::SequenceBoundary {
		operator: sequence.id,
		span: sequence.span,
		from: a.id,
		to: b.id
	}));
	assert_eq!(
		relations.follow_causes[&(b.id, a.id)],
		BTreeSet::from([RelationCause::OneOrMoreLoop {
			operator: root.id,
			span: root.span,
			from: b.id,
			to: a.id
		}])
	);
}

#[test]
fn one_or_more_alternative_loops_every_last_to_every_first() {
	let source = parse_and_resolve("axiom A; A = (\"a\" | \"b\")+;").unwrap();
	let root = &source.rules[0].expression;
	let ExpressionKind::OneOrMore(group) = &root.kind else { panic!() };
	let ExpressionKind::Group(alternative) = &group.kind else { panic!() };
	let ExpressionKind::Alternation(parts) = &alternative.kind else { panic!() };
	let (a, b) = (&parts[0], &parts[1]);
	let relations = PositionRelations::derive(root, source.references.len())
		.expect("grammar expressions carry no counted repetition");
	assert_eq!(relations.first_positions.iter().copied().collect::<Vec<_>>(), vec![a.id, b.id]);
	assert_eq!(relations.last_positions.iter().copied().collect::<Vec<_>>(), vec![a.id, b.id]);
	for (from, to) in [(a.id, a.id), (a.id, b.id), (b.id, a.id), (b.id, b.id)] {
		assert!(
			relations.follow_causes[&(from, to)].contains(&RelationCause::OneOrMoreLoop {
				operator: root.id,
				span: root.span,
				from,
				to
			}),
			"{from:?}->{to:?}"
		);
	}
}

#[test]
fn one_or_more_inherits_nullability_from_a_nullable_operand() {
	let source = parse_and_resolve("axiom A; A = (\"a\"?)+;").unwrap();
	let relations = PositionRelations::derive(&source.rules[0].expression, source.references.len())
		.expect("grammar expressions carry no counted repetition");
	assert!(relations.position_nullable, "nullable(E+) == nullable(E) == true");
}

#[test]
fn one_or_more_reference_keeps_atomic_callee_calls() {
	// The authored B reference occurrence remains a single atomic source position
	// even though its callee B is language-nullable.
	let source = parse_and_resolve("axiom A; A = B+; B = \"y\"?;").unwrap();
	let root = &source.rules[0].expression;
	let ExpressionKind::OneOrMore(reference) = &root.kind else { panic!() };
	let relations = PositionRelations::derive(root, source.references.len())
		.expect("grammar expressions carry no counted repetition");
	assert_eq!(relations.first_positions, BTreeSet::from([reference.id]));
	assert_eq!(relations.last_positions, BTreeSet::from([reference.id]));
	assert_eq!(
		relations.follow_causes[&(reference.id, reference.id)],
		BTreeSet::from([RelationCause::OneOrMoreLoop {
			operator: root.id,
			span: root.span,
			from: reference.id,
			to: reference.id
		}])
	);
	assert!(!relations.position_nullable, "atomic reference is not structurally nullable");
	let candidate = super::super::candidate::ComponentCandidate::construct_for(
		SourceRuleId(0),
		&source.rules[0],
		&source.references,
	)
	.unwrap();
	assert!(!candidate.finals.contains(&candidate.entry));
}
