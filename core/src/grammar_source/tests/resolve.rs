use super::super::ast::ExpressionKind;
use super::super::error::GrammarSourceErrorKind;
use super::super::parse_and_resolve;
use super::super::resolve::ReferenceTarget;
use super::super::span::{SourceRuleId, Span};

#[test]
fn named_target_token_resolves_to_a_terminal_reference() {
	let result = parse_and_resolve("axiom S; terminal NUMBER; S = NUMBER \"+\" NUMBER;").unwrap();
	assert_eq!(
		result.named_terminals.iter().map(|nt| nt.name.as_str()).collect::<Vec<_>>(),
		["NUMBER"]
	);
	let ExpressionKind::Sequence(parts) = &result.rules[0].expression.kind else { panic!() };
	// Named-terminal references resolve to Terminal (not a rule); literals stay None.
	assert_eq!(result.references[parts[0].id.0], Some(ReferenceTarget::Terminal));
	assert_eq!(result.references[parts[1].id.0], None);
	assert_eq!(result.references[parts[2].id.0], Some(ReferenceTarget::Terminal));
	assert_eq!(result.axiom_rule, SourceRuleId(0));
}

#[test]
fn capitalization_is_category_neutral_and_resolution_is_explicit() {
	let source = "axiom lowerRule\nterminal lowerToken\nterminal MiXeDToken\nlowerRule = UpperRule lowerToken MiXeDToken\nUpperRule = \"x\"";
	let result = parse_and_resolve(source).unwrap();
	let ExpressionKind::Sequence(parts) = &result.rules[0].expression.kind else { panic!() };
	assert_eq!(result.references[parts[0].id.0], Some(ReferenceTarget::Rule(SourceRuleId(1))));
	assert_eq!(result.references[parts[1].id.0], Some(ReferenceTarget::Terminal));
	assert_eq!(result.references[parts[2].id.0], Some(ReferenceTarget::Terminal));
	assert_eq!(result.rules[0].name, "lowerRule");
	assert_eq!(result.rules[1].name, "UpperRule");
}

#[test]
fn duplicate_terminal_and_terminal_rule_name_collision_are_errors() {
	let error =
		parse_and_resolve("axiom S; terminal NUMBER; terminal NUMBER; S = NUMBER;").unwrap_err();
	assert_eq!(error.kind, GrammarSourceErrorKind::DuplicateTerminal("NUMBER".into()));

	// Collision reports the span of the terminal declaration that actually
	// collides with a rule name, not the (unrelated) axiom-name span.
	let error = parse_and_resolve("axiom S; S = \"x\"; terminal S;").unwrap_err();
	assert_eq!(error.kind, GrammarSourceErrorKind::TerminalNameCollision("S".into()));
	assert_eq!(error.span, Span { start: 27, end: 28 });
}

#[test]
fn forward_named_terminal_declaration_is_valid() {
	let result = parse_and_resolve("axiom S; S = NUMBER; terminal NUMBER;").unwrap();
	assert_eq!(
		result.named_terminals.iter().map(|nt| nt.name.as_str()).collect::<Vec<_>>(),
		["NUMBER"]
	);
	assert_eq!(result.references[result.rules[0].expression.id.0], Some(ReferenceTarget::Terminal));
}

#[test]
fn semantic_resolution_uses_declaration_order_for_axiom_and_references() {
	let result =
		parse_and_resolve("axiom C; B = \"b\"; A = B; C = A | B; D = \"unreachable\";").unwrap();
	assert_eq!(
		result.rules.iter().map(|rule| rule.name.as_str()).collect::<Vec<_>>(),
		["B", "A", "C", "D"]
	);
	assert_eq!(result.axiom_rule, SourceRuleId(2));
	let ExpressionKind::Reference { .. } = result.rules[1].expression.kind else { panic!() };
	assert_eq!(
		result.references[result.rules[1].expression.id.0],
		Some(ReferenceTarget::Rule(SourceRuleId(0)))
	);
	let ExpressionKind::Alternation(choices) = &result.rules[2].expression.kind else { panic!() };
	assert_eq!(result.references[choices[0].id.0], Some(ReferenceTarget::Rule(SourceRuleId(1))));
	assert_eq!(result.references[choices[1].id.0], Some(ReferenceTarget::Rule(SourceRuleId(0))));
	assert_eq!(result.rules[3].name, "D");
}

#[test]
fn semantic_resolution_preserves_recursion_duplicates_and_structural_none_slots() {
	let result = parse_and_resolve("axiom A; A = (B | B)* \"x\"?; B = A;").unwrap();
	let ExpressionKind::Sequence(parts) = &result.rules[0].expression.kind else { panic!() };
	let ExpressionKind::ZeroOrMore(group) = &parts[0].kind else { panic!() };
	let ExpressionKind::Group(alternative) = &group.kind else { panic!() };
	let ExpressionKind::Alternation(references) = &alternative.kind else { panic!() };
	assert_ne!(references[0].id, references[1].id);
	for reference in references {
		assert_eq!(result.references[reference.id.0], Some(ReferenceTarget::Rule(SourceRuleId(1))));
	}
	for expression in [&result.rules[0].expression, &parts[0], group, alternative, &parts[1]] {
		assert_eq!(result.references[expression.id.0], None);
	}
	let ExpressionKind::Optional(literal) = &parts[1].kind else { panic!() };
	assert_eq!(result.references[literal.id.0], None);
	assert_eq!(
		result.references[result.rules[1].expression.id.0],
		Some(ReferenceTarget::Rule(SourceRuleId(0)))
	);
}

#[test]
fn semantic_snapshots_are_deterministic_and_fail_transactionally() {
	let source = "axiom A; A = (B | B)* \"x\"?; B = A; D = \"unreachable\";";
	assert_eq!(parse_and_resolve(source).unwrap(), parse_and_resolve(source).unwrap());
	for (source, kind, span) in [
		(
			"axiom A; A = \"\\q\";",
			GrammarSourceErrorKind::UnsupportedEscape('q'),
			Span { start: 14, end: 16 },
		),
		("axiom A; A = ;", GrammarSourceErrorKind::ExpectedExpression, Span { start: 13, end: 14 }),
		(
			"axiom Missing; A = \"x\";",
			GrammarSourceErrorKind::UnknownAxiomRule("Missing".into()),
			Span { start: 6, end: 13 },
		),
		(
			"axiom A; A = Missing;",
			GrammarSourceErrorKind::UndefinedReference("Missing".into()),
			Span { start: 13, end: 20 },
		),
	] {
		let error = parse_and_resolve(source).unwrap_err();
		assert_eq!(error.kind, kind);
		assert_eq!(error.span, span);
	}
}

#[test]
fn semantic_missing_axiom_and_mutual_recursion_are_exact() {
	let error = parse_and_resolve("A = \"x\";").unwrap_err();
	assert_eq!(error.kind, GrammarSourceErrorKind::MissingAxiom);
	assert_eq!(error.span, Span { start: 8, end: 8 });
	let result = parse_and_resolve("axiom A; A = B; B = A;").unwrap();
	assert_eq!(result.axiom_rule, SourceRuleId(0));
	assert_eq!(
		result.references[result.rules[0].expression.id.0],
		Some(ReferenceTarget::Rule(SourceRuleId(1)))
	);
	assert_eq!(
		result.references[result.rules[1].expression.id.0],
		Some(ReferenceTarget::Rule(SourceRuleId(0)))
	);
}
