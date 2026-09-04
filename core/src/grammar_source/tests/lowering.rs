use super::super::candidate::{ComponentCandidate, PositionSymbol};
use super::super::lowering::{LoweringError, reject_nullable_repetition, validate_deterministic};
use super::super::parse_and_resolve;
use super::super::span::SourceRuleId;

#[test]
fn structurally_nullable_repetition_is_rejected() {
	let source = parse_and_resolve("axiom A; A = (\"x\"?)*;").unwrap();
	assert!(matches!(
		reject_nullable_repetition("A", &source.rules[0].expression, source.references.len()),
		Err(LoweringError::StructurallyNullableRepeatedOperand { .. })
	));
}

#[test]
fn same_symbol_paths_are_rejected_before_publication() {
	let source = parse_and_resolve("axiom A; A = \"x\" | \"x\";").unwrap();
	let candidate =
		ComponentCandidate::construct_for(SourceRuleId(0), &source.rules[0], &source.references)
			.unwrap();
	let LoweringError::RequiresDeterminization { symbol, destinations, .. } =
		validate_deterministic(&candidate).unwrap_err()
	else {
		panic!()
	};
	assert_eq!(symbol, PositionSymbol::Terminal("x".into()));
	assert_eq!(destinations.len(), 2);
}

#[test]
fn deterministic_boundary_rejects_only_semantic_collisions() {
	for text in [
		"axiom A; A = \"x\" | \"x\" \"y\"?;",
		"axiom A; A = \"x\"? \"x\"?;",
		"axiom A; A = B | B; B = \"x\";",
	] {
		let source = parse_and_resolve(text).unwrap();
		let candidate =
			ComponentCandidate::construct_for(SourceRuleId(0), &source.rules[0], &source.references)
				.unwrap();
		assert!(
			matches!(validate_deterministic(&candidate), Err(LoweringError::RequiresDeterminization { causes, .. }) if !causes.is_empty()),
			"{text}"
		);
	}
	let source = parse_and_resolve("axiom A; A = \"B\" | B; B = \"x\";").unwrap();
	let candidate =
		ComponentCandidate::construct_for(SourceRuleId(0), &source.rules[0], &source.references)
			.unwrap();
	assert!(validate_deterministic(&candidate).is_ok());
}

#[test]
fn language_nullable_callee_does_not_reject_repeat() {
	let source = parse_and_resolve("axiom A; A = B*; B = \"x\"?;").unwrap();
	assert!(
		reject_nullable_repetition("A", &source.rules[0].expression, source.references.len()).is_ok()
	);
}

#[test]
fn structurally_nullable_one_or_more_operand_is_rejected_at_lowering() {
	// nullable(E+) == nullable(E). The collapsed position language is
	// representable, but this bounded source-tight lowering deliberately rejects
	// repeated operands whose zero-consumption iterations would have unbounded
	// authored/source-path multiplicity.
	let source = parse_and_resolve("axiom A; A = (\"a\"?)+;").unwrap();
	assert!(matches!(
		reject_nullable_repetition("A", &source.rules[0].expression, source.references.len()),
		Err(LoweringError::StructurallyNullableRepeatedOperand { .. })
	));
	assert!(super::super::publish::lower(&source).is_err());
	// A language-nullable callee behind a reference stays atomic: `B+` with
	// `B = "x"?` is publishable because the authored B reference is not
	// structurally nullable.
	let source = parse_and_resolve("axiom A; A = B+; B = \"x\"?;").unwrap();
	assert!(
		reject_nullable_repetition("A", &source.rules[0].expression, source.references.len()).is_ok()
	);
	assert!(super::super::publish::lower(&source).is_ok());
}
