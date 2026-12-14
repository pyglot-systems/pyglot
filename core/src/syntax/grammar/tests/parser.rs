use super::super::ast::{Expression, ExpressionKind};
use super::super::error::GrammarSourceErrorKind;
use super::super::parse_and_resolve;
use super::super::resolve::ReferenceTarget;
use super::super::span::{SourceRuleId, Span};

fn expression_signature(expression: &Expression) -> Vec<(usize, usize, usize, String, String)> {
	fn collect(expression: &Expression, out: &mut Vec<(usize, usize, usize, String, String)>) {
		out.push((
			expression.id.0,
			expression.span.start,
			expression.span.end,
			format!("{:?}", expression.kind),
			format!("{:?}", expression.annotation),
		));
		match &expression.kind {
			ExpressionKind::Group(inner)
			| ExpressionKind::Optional(inner)
			| ExpressionKind::ZeroOrMore(inner)
			| ExpressionKind::OneOrMore(inner) => collect(inner, out),
			ExpressionKind::Sequence(parts) | ExpressionKind::Alternation(parts) => {
				for part in parts {
					collect(part, out);
				}
			}
			ExpressionKind::Reference { .. } | ExpressionKind::Literal(_) => {}
			ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
				unreachable!("grammar source has no domain atoms or counted repetition")
			}
		}
	}
	let mut signature = Vec::new();
	collect(expression, &mut signature);
	signature
}

#[test]
fn grammar_and_lexer_frontends_share_expression_shape_ids_and_byte_spans() {
	let lexical =
		crate::syntax::lexer::expression_signature_for_test("        R = A \"x\" | (B? \"y\")* -> R");
	let grammar =
		parse_and_resolve("axiom S\nS = A \"x\" | (B? \"y\")*\nterminal A\nterminal B\n").unwrap();
	assert_eq!(grammar.rules[0].expression.span, Span { start: 12, end: 29 });
	assert_eq!(lexical, expression_signature(&grammar.rules[0].expression));
}

#[test]
fn preserves_duplicate_occurrences_and_resolves_forward_reference() {
	let result = parse_and_resolve("axiom S; S = A | A; A = \"x\";").unwrap();
	let ExpressionKind::Alternation(xs) = &result.rules[0].expression.kind else { panic!() };
	assert_ne!(xs[0].id, xs[1].id);
	assert_eq!(result.references[xs[0].id.0], Some(ReferenceTarget::Rule(SourceRuleId(1))));
	assert_eq!(result.references[xs[1].id.0], Some(ReferenceTarget::Rule(SourceRuleId(1))));
	assert_eq!(result.axiom_rule, SourceRuleId(0));
}
#[test]
fn axiom_declaration_spans_cover_keyword_name_and_semicolon() {
	let before = parse_and_resolve("axiom S; S = \"x\";").unwrap();
	assert_eq!(before.axiom_span, Span { start: 0, end: 8 });
	assert_eq!(before.axiom_name_span, Span { start: 6, end: 7 });
	let after = parse_and_resolve("S = \"x\"; axiom S;").unwrap();
	assert_eq!(after.axiom_span, Span { start: 9, end: 17 });
}
#[test]
fn axiom_is_a_contextual_directive_word_and_remains_a_rule_name_and_reference() {
	let result = parse_and_resolve("axiom axiom\naxiom = fragment+\nfragment = \"x\"").unwrap();
	assert_eq!(result.axiom, "axiom");
	assert_eq!(result.rules[0].name, "axiom");
	assert_eq!(result.rules[1].name, "fragment");
	let ExpressionKind::OneOrMore(reference) = &result.rules[0].expression.kind else { panic!() };
	assert!(matches!(&reference.kind, ExpressionKind::Reference { name } if name == "fragment"));
	assert_eq!(result.references[reference.id.0], Some(ReferenceTarget::Rule(SourceRuleId(1))));

	// It is also an ordinary expression reference when the following token is
	// not the declaration-only `axiom IDENT` prefix.
	let terminal = parse_and_resolve("axiom Start\nterminal axiom\nStart = axiom").unwrap();
	let ExpressionKind::Reference { name } = &terminal.rules[0].expression.kind else { panic!() };
	assert_eq!(name, "axiom");
	assert_eq!(
		terminal.references[terminal.rules[0].expression.id.0],
		Some(ReferenceTarget::Terminal)
	);
}

#[test]
fn axiom_terminal_name_remains_an_atom_in_a_same_line_sequence() {
	let source = "axiom Start\nterminal A\nterminal axiom\nterminal B\nStart = A axiom B";
	let resolved = parse_and_resolve(source).unwrap();
	let ExpressionKind::Sequence(parts) = &resolved.rules[0].expression.kind else { panic!() };
	assert_eq!(parts.len(), 3);
	for (part, expected_name) in parts.iter().zip(["A", "axiom", "B"]) {
		let ExpressionKind::Reference { name } = &part.kind else { panic!() };
		assert_eq!(name, expected_name);
		assert_eq!(resolved.references[part.id.0], Some(ReferenceTarget::Terminal));
	}
}

#[test]
fn duplicate_declaration_precedes_its_malformed_rhs() {
	for source in ["axiom A; A = \"x\"; A = \"y\";", "axiom A; A = \"x\"; A = (;"] {
		let error = parse_and_resolve(source).unwrap_err();
		assert_eq!(error.kind, GrammarSourceErrorKind::DuplicateRule("A".into()));
		assert_eq!(error.span, Span { start: 18, end: 19 });
	}
}
#[test]
fn duplicate_terminal_precedes_malformed_declaration_tail() {
	for source in
		["axiom S; terminal NUMBER; terminal NUMBER; @", "axiom S; terminal NUMBER; terminal NUMBER ="]
	{
		let error = parse_and_resolve(source).unwrap_err();
		assert_eq!(error.kind, GrammarSourceErrorKind::DuplicateTerminal("NUMBER".into()), "{source}");
		assert_eq!(error.span, Span { start: 35, end: 41 }, "{source}");
	}
}

#[test]
fn terminal_rule_collision_precedes_malformed_second_declaration() {
	for (source, span) in [
		("axiom S; S = \"x\"; terminal S =", Span { start: 27, end: 28 }),
		("axiom S; S = \"x\"; terminal S; @", Span { start: 27, end: 28 }),
		("terminal S; axiom S; S = (;", Span { start: 9, end: 10 }),
		("terminal S; axiom S; S = \"x\"; @", Span { start: 9, end: 10 }),
	] {
		let error = parse_and_resolve(source).unwrap_err();
		assert_eq!(error.kind, GrammarSourceErrorKind::TerminalNameCollision("S".into()), "{source}");
		assert_eq!(error.span, span, "{source}");
	}
}

#[test]
fn reports_spanned_lexical_and_semantic_errors() {
	let e = parse_and_resolve("axiom S; S = \"\\q\";").unwrap_err();
	assert_eq!(e.kind, GrammarSourceErrorKind::UnsupportedEscape('q'));
	assert_eq!(e.span, Span { start: 14, end: 16 });
	let e = parse_and_resolve("axiom S; S = A;").unwrap_err();
	assert_eq!(e.kind, GrammarSourceErrorKind::UndefinedReference("A".into()));
}
#[test]
fn handles_precedence_and_recursion() {
	let r = parse_and_resolve("A = (A | \"x\")* \"y\"?; axiom A;").unwrap();
	assert_eq!(r.rules.len(), 1);
}
#[test]
fn malformed_expression_errors_are_exact() {
	for (source, kind, span) in [
		(
			"axiom A; A = | \"x\";",
			GrammarSourceErrorKind::ExpectedExpression,
			Span { start: 13, end: 14 },
		),
		(
			"axiom A; A = \"x\" |;",
			GrammarSourceErrorKind::EmptyAlternative,
			Span { start: 18, end: 19 },
		),
		("axiom A; A = \"x\"**;", GrammarSourceErrorKind::ChainedPostfix, Span { start: 17, end: 18 }),
	] {
		let error = parse_and_resolve(source).unwrap_err();
		assert_eq!(error.kind, kind);
		assert_eq!(error.span, span);
	}
}
#[test]
fn duplicate_axiom_wins_at_the_second_keyword() {
	for source in
		["axiom A; A = \"x\"; axiom A;", "axiom A; A = \"x\"; axiom ;", "axiom A; A = \"x\"; axiom"]
	{
		let error = parse_and_resolve(source).unwrap_err();
		assert_eq!(error.kind, GrammarSourceErrorKind::DuplicateAxiom);
		assert_eq!(error.span, Span { start: 18, end: 23 });
	}
}
#[test]
fn eof_contexts_use_contextual_errors() {
	for (source, kind, span) in [
		("axiom", GrammarSourceErrorKind::ExpectedIdentifier, Span { start: 5, end: 5 }),
		("axiom A; A =", GrammarSourceErrorKind::ExpectedExpression, Span { start: 12, end: 12 }),
		(
			"axiom A; A = (\"x\"",
			GrammarSourceErrorKind::ExpectedRightParen,
			Span { start: 17, end: 17 },
		),
		(
			"axiom A A = \"x\"",
			GrammarSourceErrorKind::ExpectedDeclarationSeparator,
			Span { start: 8, end: 9 },
		),
	] {
		let error = parse_and_resolve(source).unwrap_err();
		assert_eq!(error.kind, kind);
		assert_eq!(error.span, span);
	}
}

#[test]
fn parser_preserves_declaration_spans_order_and_utf8_offsets() {
	let source = "axiom A; A = \"é\"; B = \"x\";";
	let result = parse_and_resolve(source).unwrap();
	assert_eq!(result.rules.iter().map(|rule| rule.name.as_str()).collect::<Vec<_>>(), ["A", "B"]);
	assert_eq!(result.rules[0].span, Span { start: 9, end: 18 });
	assert_eq!(result.rules[0].name_span, Span { start: 9, end: 10 });
	assert_eq!(result.rules[1].span, Span { start: 19, end: 27 });
	assert_eq!(result.rules[1].name_span, Span { start: 19, end: 20 });
}

#[test]
fn newline_layout_preserves_exact_utf8_spans_without_separator_bytes() {
	let source = "axiom Root\nRoot = \"é\"\nNext = \"x\"";
	let result = parse_and_resolve(source).unwrap();
	assert_eq!(result.axiom_span, Span { start: 0, end: 10 });
	assert_eq!(result.rules[0].span, Span { start: 11, end: 22 });
	assert_eq!(result.rules[0].expression.span, Span { start: 18, end: 22 });
	assert_eq!(result.rules[1].span, Span { start: 23, end: 33 });
	assert_eq!(result.rules[1].expression.span, Span { start: 30, end: 33 });
}

#[test]
fn semicolon_is_a_hard_same_line_separator_and_optional_trailing_separator() {
	let result = parse_and_resolve("axiom A; A = \"x\"; B = \"y\";").unwrap();
	assert_eq!(result.axiom_span, Span { start: 0, end: 8 });
	assert_eq!(result.rules[0].span, Span { start: 9, end: 17 });
	assert_eq!(result.rules[1].span, Span { start: 18, end: 26 });
	assert!(parse_and_resolve("axiom A\nA = \"x\";").is_ok());
}

#[test]
fn horizontal_whitespace_alone_does_not_separate_declarations() {
	let source = "axiom A A = \"x\"";
	let error = parse_and_resolve(source).unwrap_err();
	assert_eq!(error.kind, GrammarSourceErrorKind::ExpectedDeclarationSeparator);
	assert_eq!(error.span, Span { start: 8, end: 9 });

	let source = "axiom A; A = B C = \"c\"";
	let error = parse_and_resolve(source).unwrap_err();
	assert_eq!(error.kind, GrammarSourceErrorKind::ExpectedDeclarationSeparator);
	let second_header = source.find("C =").unwrap();
	assert_eq!(error.span, Span { start: second_header, end: second_header + 1 });
}

#[test]
fn declaration_headers_do_not_gain_arbitrary_newline_continuation() {
	for source in [
		"axiom\nRoot\nRoot = \"x\"",
		"axiom Root\nterminal\nTOKEN\nRoot = TOKEN",
		"axiom Root\nRoot\n= \"x\"",
	] {
		assert!(parse_and_resolve(source).is_err(), "header split unexpectedly accepted: {source:?}");
	}
}

#[test]
fn syntactic_newlines_continue_alternatives_sequences_groups_and_postfix() {
	let source = "axiom Root\nRoot =\n  (\n    \"a\"\n    \"b\"\n  )\n  *\n  | \"c\"";
	let result = parse_and_resolve(source).unwrap();
	let ExpressionKind::Alternation(branches) = &result.rules[0].expression.kind else { panic!() };
	let ExpressionKind::ZeroOrMore(group) = &branches[0].kind else { panic!() };
	let ExpressionKind::Group(sequence) = &group.kind else { panic!() };
	assert!(matches!(sequence.kind, ExpressionKind::Sequence(_)));
	assert!(matches!(branches[1].kind, ExpressionKind::Literal(_)));
	assert_eq!(result.rules[0].span.end, source.len());
}

#[test]
fn comments_preserve_layout_and_original_utf8_offsets() {
	let source = "# λ\naxiom Root # axiom\nRoot = \"é\" # branch\n  | \"x\" # eof";
	let result = parse_and_resolve(source).unwrap();
	assert_eq!(result.axiom_span, Span { start: 5, end: 15 });
	assert_eq!(result.rules[0].name_span, Span { start: 24, end: 28 });
	assert_eq!(result.rules[0].span, Span { start: 24, end: 52 });
	assert_eq!(result.rules[0].expression.span, Span { start: 31, end: 52 });
}

#[test]
fn every_unicode_logical_newline_separates_declarations_and_crlf_is_coherent() {
	for newline in ["\n", "\u{000b}", "\u{000c}", "\r", "\u{0085}", "\u{2028}", "\u{2029}", "\r\n"] {
		let source = format!("axiom A{newline}A = \"x\"");
		let result = parse_and_resolve(&source).unwrap();
		assert_eq!(result.axiom_span, Span { start: 0, end: 7 }, "{newline:?}");
		assert_eq!(result.rules[0].span.start, 7 + newline.len(), "{newline:?}");
	}
}

#[test]
fn parser_retains_grouping_precedence_and_postorder_ids() {
	let result = parse_and_resolve("axiom A; A = (B | \"x\")* \"y\"?; B = \"b\";").unwrap();
	let ExpressionKind::Sequence(parts) = &result.rules[0].expression.kind else { panic!() };
	let ExpressionKind::ZeroOrMore(group) = &parts[0].kind else { panic!() };
	let ExpressionKind::Group(alternative) = &group.kind else { panic!() };
	let ExpressionKind::Alternation(choices) = &alternative.kind else { panic!() };
	let ExpressionKind::Reference { name, .. } = &choices[0].kind else { panic!() };
	assert_eq!(name, "B");
	let ExpressionKind::Literal(value) = &choices[1].kind else { panic!() };
	assert_eq!(value, "x");
	let ExpressionKind::Optional(literal) = &parts[1].kind else { panic!() };
	assert!(matches!(literal.kind, ExpressionKind::Literal(_)));
	assert_eq!(
		[
			choices[0].id.0,
			choices[1].id.0,
			alternative.id.0,
			group.id.0,
			parts[0].id.0,
			literal.id.0,
			parts[1].id.0,
			result.rules[0].expression.id.0
		],
		[0, 1, 2, 3, 4, 5, 6, 7]
	);
	assert_eq!(result.rules[0].expression.span, Span { start: 13, end: 28 });
}

#[test]
fn one_or_more_binds_at_postfix_level_and_keeps_exact_span_and_ids() {
	let result = parse_and_resolve("axiom A; A = \"a\"+;").unwrap();
	let ExpressionKind::OneOrMore(inner) = &result.rules[0].expression.kind else { panic!() };
	assert_eq!(result.rules[0].expression.span, Span { start: 13, end: 17 });
	assert_eq!(inner.span, Span { start: 13, end: 16 });
	assert_eq!(
		[inner.id.0, result.rules[0].expression.id.0],
		[0, 1],
		"postfix one-or-more keeps dense post-order occurrence IDs"
	);
}

#[test]
fn one_or_more_binds_tighter_than_sequence_and_alternative() {
	// postfix > sequence: `"a" "b"+` is `"a" ("b"+)`, not `("a" "b")+`.
	let result = parse_and_resolve("axiom A; A = \"a\" \"b\"+;").unwrap();
	let ExpressionKind::Sequence(parts) = &result.rules[0].expression.kind else { panic!() };
	assert!(matches!(parts[0].kind, ExpressionKind::Literal(_)));
	assert!(matches!(parts[1].kind, ExpressionKind::OneOrMore(_)));
	// alternative contains one-or-more branch: `("a"+ | "b")`.
	let result = parse_and_resolve("axiom A; A = \"a\"+ | \"b\";").unwrap();
	let ExpressionKind::Alternation(branches) = &result.rules[0].expression.kind else { panic!() };
	assert!(matches!(branches[0].kind, ExpressionKind::OneOrMore(_)));
	assert!(matches!(branches[1].kind, ExpressionKind::Literal(_)));
	// group defers the postfix operator: `("a")+` is a one-or-more over the group.
	let result = parse_and_resolve("axiom A; A = (\"a\" \"b\")+;").unwrap();
	let ExpressionKind::OneOrMore(group) = &result.rules[0].expression.kind else { panic!() };
	let ExpressionKind::Group(sequence) = &group.kind else { panic!() };
	assert!(matches!(sequence.kind, ExpressionKind::Sequence(_)));
}

#[test]
fn chained_postfix_applies_to_every_postfix_operator_including_plus() {
	for source in [
		"axiom A; A = \"a\"+*;",
		"axiom A; A = \"a\"++;",
		"axiom A; A = \"a\"?+;",
		"axiom A; A = \"a\"*+;",
	] {
		let error = parse_and_resolve(source).unwrap_err();
		assert_eq!(error.kind, GrammarSourceErrorKind::ChainedPostfix, "{source}");
	}
}

#[test]
fn role_annotations_keep_label_and_target_spans_and_bind_before_postfix() {
	let source = "# λ\naxiom S; S = @items A*; A = \"λ\";";
	let parsed = parse_and_resolve(source).unwrap();
	let root = &parsed.rules[0].expression;
	assert!(root.annotation.is_none(), "the postfix node is not the role target");
	let ExpressionKind::ZeroOrMore(target) = &root.kind else { panic!() };
	let role = target.annotation.as_ref().expect("atomic target carries its authored role");
	let label_start = source.find("@items").unwrap();
	let target_start = source.find("A*").unwrap();
	assert_eq!(role.name, "items");
	assert_eq!(role.span, Span { start: label_start, end: label_start + "@items".len() });
	assert_eq!(role.name_span, Span { start: label_start + 1, end: label_start + "@items".len() });
	assert_eq!(target.span, Span { start: target_start, end: target_start + 1 });
	assert_eq!(parsed.references[target.id.0], Some(ReferenceTarget::Rule(SourceRuleId(1))));
	// The annotation is metadata on an existing atomic occurrence, not a new
	// source expression position that changes reference resolution.
	assert_eq!(parsed.references.len(), 3);
}

#[test]
fn role_names_are_owner_local_and_duplicate_declarations_are_rejected() {
	let valid = parse_and_resolve("axiom S; S = @item A; A = @item \"a\";").unwrap();
	assert_eq!(valid.rules.len(), 2);

	let source = "axiom S; S = @item A @item A; A = \"a\";";
	let error = parse_and_resolve(source).unwrap_err();
	assert_eq!(error.kind, GrammarSourceErrorKind::DuplicateRole("item".into()));
	let second = source.rfind("@item").unwrap();
	assert_eq!(error.span, Span { start: second + 1, end: second + "@item".len() });
}

#[test]
fn malformed_role_annotations_have_precise_errors() {
	for (source, kind, span) in [
		("axiom S; S = @;", GrammarSourceErrorKind::ExpectedRoleName, Span { start: 14, end: 15 }),
		("axiom S; S = @key;", GrammarSourceErrorKind::RoleRequiresAtomic, Span { start: 17, end: 18 }),
		(
			"axiom S; S = @key (A);",
			GrammarSourceErrorKind::RoleRequiresAtomic,
			Span { start: 18, end: 19 },
		),
		("axiom S; S = @(A);", GrammarSourceErrorKind::ExpectedRoleName, Span { start: 14, end: 15 }),
	] {
		let error = parse_and_resolve(source).unwrap_err();
		assert_eq!(error.kind, kind, "{source}");
		assert_eq!(error.span, span, "{source}");
	}
}

#[test]
fn parser_malformed_forms_have_exact_errors() {
	for (source, kind, span) in [
		(
			"axiom A; A = \"x\" || \"y\";",
			GrammarSourceErrorKind::EmptyAlternative,
			Span { start: 18, end: 19 },
		),
		("axiom A; A = ();", GrammarSourceErrorKind::ExpectedExpression, Span { start: 14, end: 15 }),
		("axiom A; A = ;", GrammarSourceErrorKind::ExpectedExpression, Span { start: 13, end: 14 }),
		("axiom A; A \"x\";", GrammarSourceErrorKind::ExpectedEquals, Span { start: 11, end: 14 }),
		(";", GrammarSourceErrorKind::ExpectedDeclaration, Span { start: 0, end: 1 }),
	] {
		let error = parse_and_resolve(source).unwrap_err();
		assert_eq!(error.kind, kind);
		assert_eq!(error.span, span);
	}
}
