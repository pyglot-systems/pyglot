use super::super::ast::ExpressionKind;

use super::super::parse_and_resolve;
use super::super::positions::RelationCause;
use super::super::publish::lower;
use super::super::semantics::SourceEntityKind;
use crate::graph::grammar::Grammar;
use crate::graph::symbol::SimpleSymbol;
use crate::pilot::elr0::builder::build_elr_0;

#[test]
fn publication_builds_a_graph_transactionally() {
	let source = parse_and_resolve("axiom A; A = \"x\";").unwrap();
	let lowered = lower(&source).unwrap();
	assert_eq!(lowered.grammar.rules().len(), 1);
	assert_eq!(lowered.rules.len(), 1);
	assert_eq!(lowered.source_to_rule.len(), 1);
	assert_eq!(lowered.rule_to_source.len(), 1);
	assert_eq!(lowered.states.len(), 1);
	assert_eq!(lowered.state_origins.len(), 1);
	assert_eq!(lowered.finals.len(), 1);
	assert_eq!(lowered.entries.len(), 1);
	assert_eq!(lowered.entry_origins.len(), 1);
	assert_eq!(lowered.transitions.len(), 1);
}

#[test]
fn publication_witnesses_non_first_axiom_and_nullable_finals_exactly() {
	let source = parse_and_resolve("axiom B; A = \"a\"; B = A \"b\";").unwrap();
	let lowered = lower(&source).unwrap();
	let a = super::super::span::SourceRuleId(0);
	let b = super::super::span::SourceRuleId(1);
	let a_rule = lowered.source_to_rule[&a];
	let b_rule = lowered.source_to_rule[&b];
	assert_eq!(lowered.rule_to_source[&a_rule], a);
	assert_eq!(lowered.rule_to_source[&b_rule], b);
	assert_eq!(lowered.grammar.start_node_key().unwrap().rule, b_rule);
	assert_eq!(lowered.grammar.symbol_of_rule(b_rule).unwrap(), &SimpleSymbol::non_terminal("B"));
	let b_entry = lowered.entries[&b];
	assert_eq!(lowered.entry_origins[&b_entry].source_rule, b);
	assert_eq!(lowered.entry_origins[&b_entry].span, source.rules[1].name_span);
	let ExpressionKind::Sequence(parts) = &source.rules[1].expression.kind else { panic!() };
	let call = &parts[0];
	let literal = &parts[1];
	let call_node = lowered.states[&call.id];
	let literal_node = lowered.states[&literal.id];
	assert_eq!(lowered.state_origins[&call_node].occurrence, Some(call.id));
	assert_eq!(lowered.state_origins[&call_node].span, call.span);
	assert_eq!(
		lowered.state_origins[&call_node].symbol,
		Some(super::super::candidate::PositionSymbol::Nonterminal { name: "A".into(), target: a })
	);
	assert_eq!(
		lowered.state_origins[&literal_node].symbol,
		Some(super::super::candidate::PositionSymbol::Terminal("b".into()))
	);
	let optional = lower(&parse_and_resolve("axiom A; A = \"a\"?;").unwrap()).unwrap();
	let entry = optional.entries[&super::super::span::SourceRuleId(0)];
	assert_eq!(optional.finals[&entry][0].kind, super::super::candidate::FinalKind::NullableEntry);
}

#[test]
fn transition_and_final_witnesses_preserve_exact_causes() {
	let source = parse_and_resolve("axiom A; A = \"a\" \"b\";").unwrap();
	let root = &source.rules[0].expression;
	let ExpressionKind::Sequence(parts) = &root.kind else { panic!() };
	let lowered = lower(&source).unwrap();
	let entry = lowered.entries[&super::super::span::SourceRuleId(0)];
	let a = lowered.states[&parts[0].id];
	let b = lowered.states[&parts[1].id];
	assert_eq!(
		lowered.transitions[&(entry, super::super::candidate::PositionSymbol::Terminal("a".into()), a)],
		vec![RelationCause::RootFirst { occurrence: parts[0].id, span: root.span }]
	);
	assert_eq!(
		lowered.transitions[&(a, super::super::candidate::PositionSymbol::Terminal("b".into()), b)],
		vec![RelationCause::SequenceBoundary {
			operator: root.id,
			span: root.span,
			from: parts[0].id,
			to: parts[1].id
		}]
	);
	assert_eq!(lowered.finals[&b][0].kind, super::super::candidate::FinalKind::PositionLast);
	let source = parse_and_resolve("axiom A; A = \"a\"*;").unwrap();
	let root = &source.rules[0].expression;
	let ExpressionKind::Repeat(inner) = &root.kind else { panic!() };
	let lowered = lower(&source).unwrap();
	let entry = lowered.entries[&super::super::span::SourceRuleId(0)];
	let node = lowered.states[&inner.id];
	assert_eq!(
		lowered.transitions
			[&(entry, super::super::candidate::PositionSymbol::Terminal("a".into()), node)],
		vec![
			RelationCause::RootFirst { occurrence: inner.id, span: root.span },
			RelationCause::RepeatEnclosure { operator: root.id, span: root.span, occurrence: inner.id },
		]
	);
	assert_eq!(
		lowered.transitions
			[&(node, super::super::candidate::PositionSymbol::Terminal("a".into()), node)],
		vec![RelationCause::RepeatLoop {
			operator: root.id,
			span: root.span,
			from: inner.id,
			to: inner.id
		}]
	);
	assert_eq!(
		lowered.finals[&entry].iter().map(|record| &record.kind).collect::<Vec<_>>(),
		vec![&super::super::candidate::FinalKind::NullableEntry]
	);
	assert_eq!(
		lowered.finals[&node].iter().map(|record| &record.kind).collect::<Vec<_>>(),
		vec![&super::super::candidate::FinalKind::PositionLast]
	);
}

#[test]
fn publication_preserves_supported_source_shapes() {
	for text in [
		"axiom A; A = \"a\" \"b\";",
		"axiom A; A = \"a\" | \"b\";",
		"axiom A; A = \"a\"?;",
		"axiom A; A = \"a\"*;",
		"axiom A; A = \"a\"+;",
		"axiom A; A = (\"a\" \"b\")+;",
		"axiom A; A = (\"a\" | \"b\")+;",
		"axiom A; A = (\"a\");",
		"axiom A; A = B; B = \"x\";",
		"axiom B; A = \"a\"; B = A \"b\";",
		"axiom A; A = \"$\";",
	] {
		let lowered = lower(&parse_and_resolve(text).unwrap()).unwrap();
		assert!(!lowered.finals.is_empty(), "{text}");
		assert_eq!(lowered.source_to_rule.len(), lowered.rule_to_source.len(), "{text}");
	}
}

#[test]
fn source_lowering_connects_to_elr0_for_supported_components() {
	for text in [
		"axiom A; A = \"a\";",
		"axiom A; A = \"a\" \"b\";",
		"axiom A; A = \"a\" | \"b\";",
		"axiom A; A = \"a\"?;",
		"axiom A; A = \"a\"*;",
		"axiom A; A = \"a\"+;",
		"axiom A; A = (\"a\" \"b\")+;",
		"axiom A; A = (\"a\" | \"b\")+;",
		"axiom A; A = (\"a\");",
		"axiom A; A = B; B = \"x\";",
		"axiom B; A = \"a\"; B = A \"b\";",
		"axiom A; A = B; B = A? \"x\";",
	] {
		let lowered = lower(&parse_and_resolve(text).unwrap()).unwrap();
		let pilot = build_elr_0(&lowered.grammar);
		assert!(!pilot.states.is_empty(), "{text}");
		assert!(!pilot.edges.is_empty(), "{text}");
	}
}

#[test]
fn lowered_components_expose_exact_authored_pilot_symbols() {
	for (text, symbols) in [
		("axiom A; A = \"a\" \"b\";", vec![SimpleSymbol::terminal("a"), SimpleSymbol::terminal("b")]),
		("axiom A; A = \"a\" | \"b\";", vec![SimpleSymbol::terminal("a"), SimpleSymbol::terminal("b")]),
		(
			"axiom A; A = B; B = \"x\";",
			vec![SimpleSymbol::non_terminal("B"), SimpleSymbol::terminal("x")],
		),
		(
			"axiom A; A = B; B = A? \"x\";",
			vec![
				SimpleSymbol::non_terminal("A"),
				SimpleSymbol::non_terminal("B"),
				SimpleSymbol::terminal("x"),
			],
		),
	] {
		let lowered = lower(&parse_and_resolve(text).unwrap()).unwrap();
		let pilot = build_elr_0(&lowered.grammar);
		for symbol in symbols {
			assert!(pilot.edges.iter().any(|edge| edge.payload.symbol == symbol), "{text}");
		}
	}
}

#[test]
fn lowered_authored_eof_spelling_remains_an_elr_transition() {
	let lowered = lower(&parse_and_resolve("axiom A; A = \"$\";").unwrap()).unwrap();
	let pilot = build_elr_0(&lowered.grammar);
	let authored = SimpleSymbol::terminal("$");
	assert_ne!(&authored, lowered.grammar.exit_symbol());
	assert!(pilot.edges.iter().any(|edge| edge.payload.symbol == authored));
	assert!(pilot.edges.iter().all(|edge| edge.payload.symbol != *lowered.grammar.exit_symbol()));
}

#[test]
fn publication_does_not_escape_unsupported_source() {
	let source = parse_and_resolve("axiom A; A = \"x\" | \"x\";").unwrap();
	assert!(lower(&source).is_err());
}

#[test]
fn publication_keeps_nullable_alternatives_as_distinct_final_origins() {
	let lowered = lower(&parse_and_resolve("axiom A; A = \"a\"? | \"b\"?;").unwrap()).unwrap();
	let entry = lowered.entries[&super::super::span::SourceRuleId(0)];
	let origin = lowered.semantics.finals[&entry];
	assert_eq!(lowered.semantics.justifications.alternatives(origin).len(), 2);
	let entities = lowered.semantics.justifications.entities(origin);
	let branches = entities
		.iter()
		.filter(|entity| matches!(entity.kind, SourceEntityKind::AlternativeBranch { .. }))
		.collect::<Vec<_>>();
	assert_eq!(branches.len(), 2);
	assert!(lowered.semantics.entries.contains_key(&entry));
	assert_eq!(lowered.semantics.states.len(), 2);
	assert_eq!(lowered.semantics.transitions.len(), 2);
}

#[test]
fn publication_lowers_one_or_more_directly_without_helper_rules_or_synthetic_structure() {
	// `("a" "b")+` must publish as exactly one rule with two authored states and
	// the direct sequence-boundary plus one-or-more back loop. No helper rule is
	// created and the authored occurrence set is not duplicated.
	let source = parse_and_resolve("axiom A; A = (\"a\" \"b\")+;").unwrap();
	let lowered = lower(&source).unwrap();
	assert_eq!(lowered.grammar.rules().len(), 1, "no helper rule for one-or-more");
	assert_eq!(lowered.source_to_rule.len(), 1);
	let root = &source.rules[0].expression;
	let ExpressionKind::OneOrMore(group) = &root.kind else { panic!() };
	let ExpressionKind::Group(sequence) = &group.kind else { panic!() };
	let ExpressionKind::Sequence(parts) = &sequence.kind else { panic!() };
	let (a, b) = (&parts[0], &parts[1]);
	assert_eq!(lowered.states.len(), 2, "authored literals a and b, no synthetic copies");
	let entry = lowered.entries[&super::super::span::SourceRuleId(0)];
	let a_node = lowered.states[&a.id];
	let b_node = lowered.states[&b.id];
	let terminal = |name: &str| super::super::candidate::PositionSymbol::Terminal(name.into());
	assert_eq!(
		lowered.transitions[&(entry, terminal("a"), a_node)],
		vec![
			RelationCause::RootFirst { occurrence: a.id, span: root.span },
			RelationCause::GroupEnclosure { operator: group.id, span: group.span, occurrence: a.id },
			RelationCause::OneOrMoreEnclosure { operator: root.id, span: root.span, occurrence: a.id },
		]
	);
	assert_eq!(
		lowered.transitions[&(a_node, terminal("b"), b_node)],
		vec![RelationCause::SequenceBoundary {
			operator: sequence.id,
			span: sequence.span,
			from: a.id,
			to: b.id
		}]
	);
	assert_eq!(
		lowered.transitions[&(b_node, terminal("a"), a_node)],
		vec![RelationCause::OneOrMoreLoop { operator: root.id, span: root.span, from: b.id, to: a.id }]
	);
	// The one-or-more operator adds the loop but its own provenance is the
	// `OneOrMoreLoop`, never a `RepeatLoop` pretending the author wrote `*`.
	assert!(
		lowered
			.transitions
			.values()
			.flatten()
			.all(|cause| !matches!(cause, RelationCause::RepeatLoop { .. }))
	);
	assert!(
		lowered.finals[&b_node]
			.iter()
			.any(|record| matches!(record.kind, super::super::candidate::FinalKind::PositionLast))
	);
}

#[test]
fn publication_lowers_one_or_more_alternative_cross_product_loop() {
	let source = parse_and_resolve("axiom A; A = (\"a\" | \"b\")+;").unwrap();
	let root = &source.rules[0].expression;
	let ExpressionKind::OneOrMore(group) = &root.kind else { panic!() };
	let ExpressionKind::Group(alternative) = &group.kind else { panic!() };
	let ExpressionKind::Alternative(parts) = &alternative.kind else { panic!() };
	let (a, b) = (&parts[0], &parts[1]);
	let lowered = lower(&source).unwrap();
	let a_node = lowered.states[&a.id];
	let b_node = lowered.states[&b.id];
	let terminal = |name: &str| super::super::candidate::PositionSymbol::Terminal(name.into());
	for (from, to) in [(a_node, a_node), (a_node, b_node), (b_node, a_node), (b_node, b_node)] {
		let (from, to) = (from, to);
		let symbol = if to == a_node { terminal("a") } else { terminal("b") };
		assert!(
			lowered
				.transitions
				.get(&(from, symbol, to))
				.map(|causes| causes
					.iter()
					.any(|cause| matches!(cause, RelationCause::OneOrMoreLoop { .. })))
				.unwrap_or(false),
			"expected one-or-more loop edge {from:?}->{to:?}"
		);
	}
}

#[test]
fn publication_maps_cross_component_competitors_to_distinct_call_origins() {
	let lowered =
		lower(&parse_and_resolve("axiom S; S = A | B; A = \"x\"; B = \"x\";").unwrap()).unwrap();
	let s = super::super::span::SourceRuleId(0);
	let s_entry = lowered.entries[&s];
	let call_origins = lowered
		.semantics
		.transitions
		.iter()
		.filter(|((from, _, _), _)| *from == s_entry)
		.map(|(_, origin)| *origin)
		.collect::<Vec<_>>();
	assert_eq!(call_origins.len(), 2);
	assert_ne!(call_origins[0], call_origins[1]);
	for origin in call_origins {
		assert!(
			lowered
				.semantics
				.justifications
				.entities(origin)
				.iter()
				.any(|entity| matches!(entity.kind, SourceEntityKind::AlternativeBranch { .. }))
		);
	}
}

#[test]
fn transition_origins_distinguish_root_sequence_and_repeat_relations() {
	let literal = lower(&parse_and_resolve("axiom A; A = \"a\";").unwrap()).unwrap();
	assert_eq!(literal.semantics.transitions.len(), 1);
	let sequence = lower(&parse_and_resolve("axiom A; A = \"a\" \"b\";").unwrap()).unwrap();
	let sequence_origin = *sequence.semantics.transitions.values().last().unwrap();
	assert!(
		sequence
			.semantics
			.justifications
			.entities(sequence_origin)
			.iter()
			.any(|entity| matches!(entity.kind, SourceEntityKind::SequenceBoundary { .. }))
	);
	let repeat = lower(&parse_and_resolve("axiom A; A = \"a\"*;").unwrap()).unwrap();
	let origins = repeat.semantics.transitions.values().copied().collect::<Vec<_>>();
	assert_eq!(origins.len(), 2);
	assert_ne!(origins[0], origins[1]);
	assert!(
		repeat
			.semantics
			.justifications
			.entities(origins[1])
			.iter()
			.any(|entity| matches!(entity.kind, SourceEntityKind::RepeatLoop { .. }))
	);
}

#[test]
fn transition_origins_retain_exact_enclosure_and_branch_kinds() {
	for (text, expected) in [
		("axiom A; A = \"a\" | \"b\";", "alternative"),
		("axiom A; A = (\"a\");", "group"),
		("axiom A; A = \"a\"?;", "optional"),
		("axiom A; A = \"a\"*;", "repeat"),
		("axiom A; A = \"a\"+;", "one-or-more"),
	] {
		let lowered = lower(&parse_and_resolve(text).unwrap()).unwrap();
		let kinds = lowered
			.semantics
			.transitions
			.values()
			.flat_map(|origin| lowered.semantics.justifications.entities(*origin))
			.map(|entity| entity.kind)
			.collect::<Vec<_>>();
		let found = match expected {
			"alternative" => {
				kinds.iter().any(|kind| matches!(kind, SourceEntityKind::AlternativeBranch { .. }))
			}
			"group" => kinds.iter().any(|kind| matches!(kind, SourceEntityKind::GroupEnclosure { .. })),
			"optional" => {
				kinds.iter().any(|kind| matches!(kind, SourceEntityKind::OptionalEnclosure { .. }))
			}
			"repeat" => kinds.iter().any(|kind| matches!(kind, SourceEntityKind::RepeatEnclosure { .. })),
			"one-or-more" => {
				kinds.iter().any(|kind| matches!(kind, SourceEntityKind::OneOrMoreEnclosure { .. }))
			}
			_ => unreachable!(),
		};
		assert!(found, "{text}");
	}
}

#[test]
fn named_target_token_appears_as_a_terminal_in_the_pilot() {
	let source = parse_and_resolve("axiom S; terminal NUMBER; S = NUMBER \"+\" NUMBER;").unwrap();
	assert_eq!(
		source.named_terminals.iter().map(|nt| nt.name.as_str()).collect::<Vec<_>>(),
		["NUMBER"]
	);
	let lowered = lower(&source).unwrap();
	let pilot = build_elr_0(&lowered.grammar);
	let number = SimpleSymbol::terminal("NUMBER");
	let plus = SimpleSymbol::terminal("+");
	assert!(
		pilot.edges.iter().any(|edge| edge.payload.symbol == number),
		"named target-token must appear as a terminal edge"
	);
	assert!(
		pilot.edges.iter().any(|edge| edge.payload.symbol == plus),
		"literal terminal must still appear"
	);
	assert!(
		pilot.edges.iter().all(|edge| &edge.payload.symbol != lowered.grammar.exit_symbol()),
		"exit symbol must not leak as an edge"
	);
}
