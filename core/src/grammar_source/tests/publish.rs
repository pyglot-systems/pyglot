use super::super::ast::ExpressionKind;

use super::super::parse_and_resolve;
use super::super::positions::RelationCause;
use super::super::publish::lower;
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
