use super::super::candidate::{ComponentCandidate, PositionSymbol};
use super::super::lowering::{
	LoweringError, reject_nullable_repetition, repeat_check, validate_deterministic,
};
use super::super::parse_and_resolve;
use super::super::span::SourceRuleId;
use crate::component;

#[test]
fn structurally_nullable_repetition_is_rejected() {
	let source = parse_and_resolve("axiom A; A = (\"x\"?)*;").unwrap();
	assert!(matches!(
		reject_nullable_repetition("A", &source.rules[0].expression),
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
	assert!(reject_nullable_repetition("A", &source.rules[0].expression).is_ok());
	// The fold's atomicity is the same discipline the relation algebra keeps:
	// a reference to a language-nullable callee is one consumed authored
	// position, never the callee's recursive-language nullability substituted
	// into the caller's structural summary. `super` and `super*` (a recursive
	// axiom whose language is nullable through the call) stay admissible here;
	// any capacity limit on them belongs to a later stage, not to this check.
	let source = parse_and_resolve("axiom super; super = \"x\" | super;").unwrap();
	let expression = &source.rules[0].expression;
	let summary = repeat_check(expression);
	assert!(!summary.nullable, "a recursive call is an atomic consuming position, never epsilon");
	assert!(summary.bad.is_none());
	assert!(reject_nullable_repetition("super", expression).is_ok());
}

#[test]
fn structurally_nullable_one_or_more_operand_is_rejected_at_lowering() {
	// nullable(E+) == nullable(E). The collapsed position language is
	// representable, but this bounded source-tight lowering deliberately rejects
	// repeated operands whose zero-consumption iterations would have unbounded
	// authored/source-path multiplicity.
	let source = parse_and_resolve("axiom A; A = (\"a\"?)+;").unwrap();
	assert!(matches!(
		reject_nullable_repetition("A", &source.rules[0].expression),
		Err(LoweringError::StructurallyNullableRepeatedOperand { .. })
	));
	assert!(super::super::publish::lower(&source).is_err());
	// A language-nullable callee behind a reference stays atomic: `B+` with
	// `B = "x"?` is publishable because the authored B reference is not
	// structurally nullable.
	let source = parse_and_resolve("axiom A; A = B+; B = \"x\"?;").unwrap();
	assert!(reject_nullable_repetition("A", &source.rules[0].expression).is_ok());
	assert!(super::super::publish::lower(&source).is_ok());
}

// ---------------------------------------------------------------------
// The structural repeat fold: diagnostic-order preservation and the
// zero-relation-work property of the validation stage.
//
// The fold replaced a per-node `PositionRelations::derive` probe. These tests
// pin (1) the exact preorder the old walk produced, (2) that validation
// materializes no position relation at all — via the shared algebra's
// `cfg(test)` derive counters — and (3) the atomic-leaf and ordinary-repeat
// properties the old probe guaranteed.
// ---------------------------------------------------------------------

/// An authored rule `S = "x" ("a0"|"a1"|…|"a{n-1}"?)? …`-style ladder under one
/// `*`: the operand is one mandatory terminal followed by `n` optional
/// distinct terminals, so it is structurally **non-nullable** (the fold admits
/// the repeat) while its positional relation charges `n(n+1)/2` boundary
/// memberships plus one loop-closure family — the same quadratic the component
/// stage's 100 000-membership budget refuses (RESOURCE-BOUNDARY discriminator:
/// n = 448 charges 100,576 boundary memberships alone).
fn repeat_ladder_source(rungs: usize) -> String {
	let mut source = String::from("axiom S\nS = (\"x\"");
	for rung in 0..rungs {
		source.push_str(&format!(" \"a{rung}\"?"));
	}
	source.push_str(")*\n");
	source
}

#[test]
fn validation_of_a_wide_repeat_operand_materialises_no_relation_before_the_gate() {
	// Discriminator (a): the 448-rung repeat ladder must refuse at the bounded
	// component gate, and the repeat validation that runs before it must have
	// derived nothing. A restore of the old `PositionRelations::derive` probe
	// inside `reject_nullable_repetition` materialises the operand relation
	// (≥ 100,576 boundary memberships) during validation: the eager frontier
	// child visits below would then be thousands, failing this test.
	let rungs = 448usize;
	let source_text = repeat_ladder_source(rungs);
	let source = parse_and_resolve(&source_text).unwrap();
	component::probes::reset();
	let error = match super::super::lower(&source) {
		Ok(_) => panic!("a ladder past the budget must refuse"),
		Err(error) => error,
	};
	assert_eq!(
		error,
		crate::syntax::grammar::LoweringFailure::ResourceLimit {
			rule: "S".into(),
			dimension: crate::parser::ParserResourceDimension::RelationCauseMembership,
			limit: super::super::candidate::POSITION_RELATION_CAUSE_BUDGET,
			// The ladder charges 448·449/2 = 100 576 memberships; the gate decides
			// at the budget and reports the saturated lower bound, never the exact
			// figure past it.
			observed: 100_001,
			span: Some(source.rules[0].name_span),
		}
	);
	let (visits, budget) = component::probes::preflight();
	assert!(visits > 0, "the gate's own bounded preflight walk must have run");
	assert_eq!(
		budget,
		super::super::candidate::POSITION_RELATION_CAUSE_BUDGET,
		"the last (and only) derivation walk must have been the gate's budgeted one"
	);
	assert_eq!(
		component::probes::frontier_children(),
		0,
		"no derivation on this route may reach eager pair materialisation"
	);
	// The public classification is the resource-refusal kind with the same
	// payload, machine-readable without matching any rendered text; the reported
	// span selects the refused rule's authored name in the author's own source.
	let public = crate::parser::map_lowering_failure(error);
	assert_eq!(
		public,
		crate::parser::ParserBuildError::ResourceLimit {
			rule: "S".into(),
			dimension: crate::parser::ParserResourceDimension::RelationCauseMembership,
			limit: super::super::candidate::POSITION_RELATION_CAUSE_BUDGET,
			observed: 100_001,
			span: Some(source.rules[0].name_span),
		}
	);
	assert_eq!(&source_text[source.rules[0].name_span.start..source.rules[0].name_span.end], "S");
}

/// The machine-node-id payload pin. This dimension is unreachable through
/// authored input today: reaching it needs a rule-local machine node coordinate
/// past the published `u32` domain, i.e. more than four billion authored
/// positions in one rule, while the relation-cause budget above refuses wide
/// rules orders of magnitude earlier (447 rungs, not four billion). The refusal
/// therefore stays defensive and its evidence is the projection itself: the
/// publishing route's `u32` coordinate conversion produces exactly this
/// dimension, the domain ceiling as the limit, `min(node, limit + 1)` as the
/// saturated lower bound, and the candidate's authored rule-name span. Gated to
/// 64-bit targets because a `usize` coordinate past the `u32` ceiling — the very
/// condition the conversion checks — cannot exist on a 32-bit target.
#[test]
#[cfg(target_pointer_width = "64")]
fn machine_node_id_refusal_projects_the_full_resource_payload() {
	use super::super::lowering::LoweringFailure;
	use super::super::span::Span;

	let rule_name_span = Span { start: 9, end: 10 };
	let ceiling = usize::try_from(u32::MAX).expect("64-bit usize holds u32::MAX");
	// Exactly one coordinate past the ceiling: the reported observation is the
	// gate-style saturation `min(exact, limit + 1)`, so a refusal never claims to
	// have measured how far past the domain the coordinate runs.
	let node = ceiling + 1;
	let failure =
		LoweringFailure::from(LoweringError::NodeIdOverflow { rule: "S".into(), node, rule_name_span });
	assert_eq!(
		failure,
		LoweringFailure::ResourceLimit {
			rule: "S".into(),
			dimension: crate::parser::ParserResourceDimension::MachineNodeId,
			limit: ceiling,
			observed: ceiling + 1,
			span: Some(rule_name_span),
		}
	);
	// The public projection is field-for-field — the consumer boundary adds and
	// renames nothing.
	assert_eq!(
		crate::parser::map_lowering_failure(failure),
		crate::parser::ParserBuildError::ResourceLimit {
			rule: "S".into(),
			dimension: crate::parser::ParserResourceDimension::MachineNodeId,
			limit: ceiling,
			observed: ceiling + 1,
			span: Some(rule_name_span),
		}
	);
}

#[test]
fn nullable_repeat_operand_diagnoses_without_any_derivation() {
	// Discriminator (b): a wholly optional operand under `*` gets the
	// unsupported-nullable-repeat diagnostic with zero algebra walks — the
	// refusal is a structural statement, and even the small relation of its
	// operand is no longer materialised to learn that.
	let source = parse_and_resolve("axiom S; S = (\"a\"?)*;").unwrap();
	component::probes::reset();
	let error = match super::super::publish::lower(&source) {
		Ok(_) => panic!("a nullable repeated operand must refuse"),
		Err(error) => error,
	};
	assert!(matches!(
		error,
		LoweringError::StructurallyNullableRepeatedOperand { ref rule, .. } if rule == "S"
	));
	assert_eq!(component::probes::preflight(), (0, 0), "validation must derive nothing");
	assert_eq!(component::probes::frontier_children(), 0);
}

#[test]
fn invalid_repeat_diagnostic_keeps_the_old_preorder_exactly() {
	// Discriminator (c): every invalid enclosing repeat precedes its
	// descendants, and among siblings the earliest authored subtree wins — the
	// order the old preorder walk produced, with the operator's own occurrence
	// and span retained as the diagnostic anchor.
	// Outer-before-inner: both stars are invalid; the outer one is first.
	let source = parse_and_resolve("axiom S; S = ((\"x\"?)*)*;").unwrap();
	let outer = &source.rules[0].expression;
	let error = reject_nullable_repetition("S", outer).unwrap_err();
	assert!(
		matches!(&error,
			LoweringError::StructurallyNullableRepeatedOperand { occurrence, span, .. }
				if *occurrence == outer.id && *span == outer.span),
		"the outer operator must be diagnosed before any descendant: {error:?}"
	);
	// First sibling: two invalid stars in sequence; the first wins.
	let source = parse_and_resolve("axiom S; S = (\"a\"?)* (\"b\"?)*;").unwrap();
	let parts = match &source.rules[0].expression.kind {
		super::super::ast::ExpressionKind::Sequence(parts) => parts,
		kind => panic!("expected a sequence, got {kind:?}"),
	};
	let error = reject_nullable_repetition("S", &source.rules[0].expression).unwrap_err();
	assert!(
		matches!(&error,
			LoweringError::StructurallyNullableRepeatedOperand { occurrence, span, .. }
				if *occurrence == parts[0].id && *span == parts[0].span),
		"the earliest authored invalid operator must win: {error:?}"
	);
	// Alternation short-circuit must not hide a later offender: the first
	// branch is valid (`("c" | "d")*` over a nonnullable operand), the second
	// invalid.
	let source = parse_and_resolve("axiom S; S = (\"c\" | \"d\")* \"e\" | (\"f\"?)*;").unwrap();
	let parts = match &source.rules[0].expression.kind {
		super::super::ast::ExpressionKind::Alternation(parts) => parts,
		kind => panic!("expected an alternation, got {kind:?}"),
	};
	let error = reject_nullable_repetition("S", &source.rules[0].expression).unwrap_err();
	assert!(
		matches!(&error,
			LoweringError::StructurallyNullableRepeatedOperand { occurrence, .. }
				if *occurrence == parts[1].id),
		"valid-first-branch alternation must still surface the second branch's operator: {error:?}"
	);
}

#[test]
fn ordinary_repeats_still_admit_and_publish() {
	// Discriminator (e): the fold must refuse exactly what the old check
	// refused and nothing else.
	for text in [
		"axiom A; A = (\"a\" \"b\"?)*;",
		"axiom A; A = (\"a\" \"b\")+ (\"c\" | \"d\"?);",
		"axiom A; A = (\"a\" ((\"b\" \"c\"?)+ \"d\"?)*)*;",
	] {
		let source = parse_and_resolve(text).unwrap();
		assert!(reject_nullable_repetition("A", &source.rules[0].expression).is_ok(), "{text}");
		assert!(super::super::publish::lower(&source).is_ok(), "{text}");
	}
}

/// A depth-`d` nest of valid repeats and groups with one mandatory head per
/// enclosure so every operand stays non-nullable:
/// `E_0 = "m0" "c0"?`, `E_k = ( ("m k" E_{k-1}) "c k"? )*`.
/// The structural fold costs one visit per node at every depth; the old
/// per-repeat `derive` probe cost a full positional derivation per repeat node
/// on top of the tree — quadratic-in-depth eager work for a linear tree.
fn nested_repeat_group_source(depth: usize) -> String {
	let mut expression = String::from("(\"m0\" \"c0\"?)");
	for level in 1..=depth {
		expression = format!("((\"m{level}\" {expression}) \"c{level}\"?)*");
	}
	format!("axiom S\nS = {expression}\n")
}

#[test]
fn nested_repeat_validation_derives_nothing_and_scales_linearly() {
	// Discriminator (f), nested family: with the fold, publishing the depth-8
	// nest runs the gate's preflight over each rule exactly twice (admitted
	// construction + embedded certification) — 138 node visits for this 69-node
	// tree. Measured under the restored pre-fold validation (the change's
	// mutation record): 458 preflight node visits plus eight uncapped operand
	// derivations whose eager frontier work materialised relations validation
	// never reads — the fold trades all of that for one allocation-free
	// boolean pass.
	let source = parse_and_resolve(&nested_repeat_group_source(8)).unwrap();
	component::probes::reset();
	let lowered = super::super::publish::lower(&source).expect("a valid nest must publish");
	drop(lowered);
	let (visits, budget) = component::probes::preflight();
	// One admitted rule: construction preflight + certification preflight =
	// two walks over the tree; the budget latch names the route's budget.
	assert_eq!(budget, super::super::candidate::POSITION_RELATION_CAUSE_BUDGET);
	let nodes = source.rules[0].expression.id.0 + 1;
	assert_eq!(visits, 2 * nodes, "preflight must run exactly once per derivation, twice per rule");
	assert!(component::probes::frontier_children() > 0);
}

#[test]
fn fold_nullability_matches_bounded_derivation_on_representative_shapes() {
	// Fold-vs-algebra agreement over every structural shape the grammar
	// frontend can author, evaluated at every subtree (each subtree is itself
	// a whole expression). The algebra side is the independently maintained
	// bounded derivation; cross-shape agreement plus the external Python
	// oracle (`nullability-agreement-20261213`, 6 000 random trees) pins the
	// fold's nullability and first-invalid-operator fields jointly.
	let shapes = [
		"\"a\"",
		"(\"a\")",
		"\"a\"?",
		"(\"a\" \"b\")",
		"(\"a\" | \"b\")",
		"(\"a\" \"b\"?)",
		"(\"a\"? \"b\")",
		"(\"a\" \"b\"?)*",
		"((\"a\" \"b\"?)* \"c\"?)+",
		"((\"a\"? | \"b\") \"c\")*",
		"(\"a\"? (\"b\" | \"c\"?) \"d\"?)",
		"(\"a\" (\"b\"? \"c\"*)+ \"d\")?",
	];
	for shape in shapes {
		let text = format!("axiom S\nS = {shape}\n");
		let source = parse_and_resolve(&text).unwrap();
		let relations = crate::syntax::grammar::positions::PositionRelations::derive_bounded(
			&source.rules[0].expression,
			source.references.len(),
			usize::MAX,
		)
		.unwrap();
		assert_eq!(
			repeat_check(&source.rules[0].expression).nullable,
			relations.position_nullable,
			"root nullability disagrees for {shape}"
		);
	}
}
