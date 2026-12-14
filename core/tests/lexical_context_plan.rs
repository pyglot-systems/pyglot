use pyglot::lexer::{
	ContextualPlanError, ContextualPlanLimits, ContextualScannerPlan, Disposition, GlobalScannerPlan,
	LexError, LexicalRuleId, LexicalSpec, Limits, Pattern,
};
use pyglot::pilot::token::TerminalSymbol;

fn kw_id_spec() -> (LexicalSpec, LexicalRuleId, LexicalRuleId) {
	let mut builder = LexicalSpec::builder();
	let keyword = builder.rule_with_provenance(
		Pattern::Literal("if".into()),
		Disposition::Emit(TerminalSymbol::terminal("KW")),
		"KW",
	);
	let identifier = builder.rule_with_provenance(
		Pattern::Regex("[a-z]+".into()),
		Disposition::Emit(TerminalSymbol::terminal("ID")),
		"ID",
	);
	(builder.build(), keyword, identifier)
}

#[test]
fn per_context_validation_accepts_disjoint_keyword_identifier_modes() {
	let (spec, keyword, identifier) = kw_id_spec();
	let global = GlobalScannerPlan::build_default(&spec).unwrap_err();
	match global {
		LexError::Conflict(conflict) => assert_eq!(conflict.witness, "if"),
		other => panic!("expected a global keyword/identifier conflict, got {other:?}"),
	}

	let contexts = [vec![keyword], vec![identifier]];
	let plan = ContextualScannerPlan::build_default(&spec, &contexts).unwrap();
	let kw_handle = plan.context(&[keyword]).unwrap();
	let id_handle = plan.context(&[identifier]).unwrap();
	assert_eq!(plan.context_rules(&kw_handle).unwrap(), &[keyword]);
	assert_eq!(plan.context_rules(&id_handle).unwrap(), &[identifier]);
	assert_ne!(kw_handle, id_handle);

	let validation = plan.validation();
	assert_eq!(validation.aggregate.context_count, 2);
	assert_eq!(validation.contexts.len(), 2);
	for context in &validation.contexts {
		assert_eq!(context.accepted_rules, context.selected_rules);
		assert!(context.never_selected.is_empty());
	}

	let conflict =
		ContextualScannerPlan::build_default(&spec, &[vec![keyword, identifier]]).unwrap_err();
	let ContextualPlanError::Conflict(conflict) = conflict else {
		panic!("expected a context-specific conflict");
	};
	assert_eq!(conflict.witness, "if");
	assert_eq!(conflict.participating_rules, vec![keyword, identifier]);
	assert_eq!(
		conflict.candidates.iter().map(|candidate| candidate.rule).collect::<Vec<_>>(),
		vec![keyword, identifier]
	);
	assert!(
		conflict
			.candidates
			.iter()
			.any(|candidate| candidate.rule == keyword && candidate.provenance.as_deref() == Some("KW"))
	);
	assert!(
		conflict.candidates.iter().any(
			|candidate| candidate.rule == identifier && candidate.provenance.as_deref() == Some("ID")
		)
	);
	assert_eq!(conflict.undominated, vec![keyword, identifier]);
	assert!(conflict.dominance_edges.is_empty());
	assert_eq!(conflict.context.index(), 0);
}

#[test]
fn product_bfs_returns_shortest_conflict_and_byte_class_tie_winner() {
	let mut builder = LexicalSpec::builder();
	let z_first = builder.emit_literal("z", "Z0");
	let a_first = builder.emit_literal("a", "A0");
	let z_second = builder.emit_literal("z", "Z1");
	let a_second = builder.emit_literal("a", "A1");
	let unicode_first = builder.emit_literal("é", "E0");
	let unicode_second = builder.emit_literal("é", "E1");
	builder.emit_literal("aa", "AA");
	let spec = builder.build();

	let conflict = ContextualScannerPlan::build_default(
		&spec,
		&[vec![z_first, a_first, z_second, a_second, unicode_first, unicode_second]],
	)
	.unwrap_err();
	let ContextualPlanError::Conflict(conflict) = conflict else {
		panic!("expected lexical conflict");
	};
	assert_eq!(conflict.witness, "a", "shortest byte witness, then lowest byte class wins");
	assert_eq!(conflict.undominated, vec![a_first, a_second]);
	assert_eq!(
		conflict.candidates.iter().map(|item| item.rule).collect::<Vec<_>>(),
		conflict.undominated
	);
}

#[test]
fn equal_witness_conflicts_tie_by_canonical_context_id() {
	let mut builder = LexicalSpec::builder();
	let canonical_first_a = builder.emit_literal("x", "FIRST_A");
	let canonical_first_b = builder.emit_literal("x", "FIRST_B");
	let canonical_second_a = builder.emit_literal("x", "SECOND_A");
	let canonical_second_b = builder.emit_literal("x", "SECOND_B");
	let spec = builder.build();

	// Supply contexts opposite to their canonical rule-ID order. Both conflict
	// on the same one-byte witness, so the public tie-break must choose ID zero.
	let error = ContextualScannerPlan::build_default(
		&spec,
		&[vec![canonical_second_a, canonical_second_b], vec![canonical_first_a, canonical_first_b]],
	)
	.unwrap_err();
	let ContextualPlanError::Conflict(conflict) = error else {
		panic!("expected one of the equal-witness contexts to conflict");
	};
	assert_eq!(conflict.witness, "x");
	assert_eq!(conflict.context.index(), 0);
	assert_eq!(conflict.participating_rules, vec![canonical_first_a, canonical_first_b]);
}

#[test]
fn dominance_is_direct_and_cycles_have_typed_conflict_evidence() {
	let mut builder = LexicalSpec::builder();
	let a = builder.emit_literal("x", "SAME");
	let b = builder.emit_literal("x", "SAME");
	let c = builder.emit_literal("x", "SAME");
	builder.dominates(a, b).dominates(b, c).dominates(c, a);
	let spec = builder.build();

	let resolved = ContextualScannerPlan::build_default(&spec, &[vec![a, b]]).unwrap();
	let resolved_context = resolved.context(&[a, b]).unwrap();
	let report = resolved.context_validation(&resolved_context).unwrap();
	assert_eq!(report.selected_rules, vec![a]);
	assert!(report.never_selected.iter().any(|entry| entry.rule == b));

	let error = ContextualScannerPlan::build_default(&spec, &[vec![a, b, c]]).unwrap_err();
	let ContextualPlanError::Conflict(conflict) = error else {
		panic!("expected cycle conflict");
	};
	assert_eq!(conflict.witness, "x");
	assert!(conflict.undominated.is_empty(), "a direct dominance cycle removes every candidate");
	assert_eq!(conflict.dominance_edges, vec![(a, b), (b, c), (c, a)]);
}

#[test]
fn extent_changing_contexts_and_always_active_skip_rules_validate() {
	let mut builder = LexicalSpec::builder();
	let whitespace = builder.skip_regex(r"[ \t]+");
	let a = builder.emit_literal("a", "A");
	let ab = builder.emit_literal("ab", "AB");
	let b = builder.emit_literal("b", "B");
	let spec = builder.build();
	GlobalScannerPlan::build_default(&spec).expect("global {A,AB,B} is deterministic");

	let plan =
		ContextualScannerPlan::build_default(&spec, &[vec![a], vec![ab], vec![b], vec![]]).unwrap();
	let empty_emitting = plan.context(&[]).unwrap();
	assert_eq!(plan.context_rules(&empty_emitting).unwrap(), &[whitespace]);
	let only_a = plan.context(&[a]).unwrap();
	assert_eq!(plan.context_rules(&only_a).unwrap(), &[whitespace, a]);
	let empty_report = plan.context_validation(&empty_emitting).unwrap();
	assert_eq!(empty_report.accepted_rules, vec![whitespace]);
	assert_eq!(empty_report.selected_rules, vec![whitespace]);
	assert!(empty_report.never_selected.is_empty());
	assert_eq!(plan.validation().aggregate.context_count, 4);
	assert_eq!(
		plan.validation().aggregate.reachable_state_context_pairs,
		plan.validation().contexts.iter().map(|context| context.reachable_dfa_states).sum()
	);
}

#[test]
fn skip_rules_are_always_participants_in_context_validation() {
	let mut conflicting = LexicalSpec::builder();
	let skip = conflicting.skip_literal(" ");
	let emit = conflicting.emit_literal(" ", "SPACE");
	let conflicting = conflicting.build();
	let error = ContextualScannerPlan::build_default(&conflicting, &[vec![emit]]).unwrap_err();
	let ContextualPlanError::Conflict(conflict) = error else {
		panic!("the omitted skip rule must still compete at its matching extent");
	};
	assert_eq!(conflict.witness, " ");
	assert_eq!(conflict.participating_rules, vec![skip, emit]);
	assert_eq!(conflict.undominated, vec![skip, emit]);

	let mut resolved = LexicalSpec::builder();
	let skip = resolved.skip_literal(" ");
	let emit = resolved.emit_literal(" ", "SPACE");
	resolved.dominates(skip, emit);
	let resolved = resolved.build();
	let plan = ContextualScannerPlan::build_default(&resolved, &[vec![emit], vec![]]).unwrap();
	let emitting = plan.context(&[emit]).unwrap();
	let empty_emitting = plan.context(&[]).unwrap();
	assert_eq!(plan.context_rules(&emitting).unwrap(), &[skip, emit]);
	assert_eq!(plan.context_rules(&empty_emitting).unwrap(), &[skip]);
	let report = plan.context_validation(&emitting).unwrap();
	assert_eq!(report.selected_rules, vec![skip]);
	assert!(report.never_selected.iter().any(|entry| entry.rule == emit));
}

#[test]
fn context_handles_are_plan_local_and_rule_ids_are_validated() {
	let mut builder = LexicalSpec::builder();
	let x = builder.emit_literal("x", "X");
	let y = builder.emit_literal("y", "Y");
	let spec = builder.build();
	let admitted = [vec![], vec![x], vec![x, x], vec![x, y, y]];
	let plan = ContextualScannerPlan::build_default(&spec, &admitted).unwrap();
	assert_eq!(plan.validation().aggregate.context_count, 3, "duplicate sets are canonicalized");
	let empty = plan.context(&[]).unwrap();
	let x_context = plan.context(&[x]).unwrap();
	assert!(plan.context_rules(&empty).unwrap().is_empty(), "empty context is legal");
	assert_ne!(empty, x_context);
	assert_eq!(x_context, plan.context(&[x, x]).unwrap());
	assert_eq!(plan.context(&[y, x, y]).unwrap(), plan.context(&[x, y]).unwrap());
	assert!(matches!(plan.context(&[y]), Err(ContextualPlanError::ContextNotAdmitted { .. })));

	let other_plan = ContextualScannerPlan::build_default(&spec, &admitted).unwrap();
	assert!(matches!(other_plan.context_rules(&empty), Err(ContextualPlanError::ForeignPlan)));

	let mut longer = LexicalSpec::builder();
	longer.emit_literal("x", "X");
	longer.emit_literal("y", "Y");
	let invalid_rule = longer.emit_literal("z", "Z");
	let mut short_builder = LexicalSpec::builder();
	let short_rule = short_builder.emit_literal("x", "X");
	short_builder.emit_literal("y", "Y");
	let short = short_builder.build();
	assert!(matches!(
		ContextualScannerPlan::build_default(&short, &[vec![invalid_rule]]),
		Err(ContextualPlanError::InvalidRuleRef(rule)) if rule == invalid_rule
	));
	let short_plan = ContextualScannerPlan::build_default(&short, &[vec![]]).unwrap();
	assert!(matches!(
		short_plan.context(&[short_rule]),
		Err(ContextualPlanError::ContextNotAdmitted { .. })
	));
}

#[test]
fn context_relative_never_selected_reports_have_distinct_scope_and_counts() {
	let mut builder = LexicalSpec::builder();
	let identifier = builder.emit_regex("[a-z]+", "ID");
	let single = builder.emit_literal("a", "A");
	builder.dominates(identifier, single);
	let spec = builder.build();
	let global = GlobalScannerPlan::build_default(&spec).unwrap();
	assert!(global.validation().never_selected.iter().any(|entry| entry.rule == single));

	let plan =
		ContextualScannerPlan::build_default(&spec, &[vec![identifier, single], vec![single], vec![]])
			.unwrap();
	let both = plan.context(&[identifier, single]).unwrap();
	let report = plan.context_validation(&both).unwrap();
	assert!(
		report.never_selected.iter().any(|entry| entry.context == both.id() && entry.rule == single)
	);
	assert_eq!(report.selected_rules, vec![identifier]);
	assert_eq!(plan.validation().aggregate.never_selected_rule_context_pairs, 1);
}

#[test]
fn shared_validation_preserves_budget_before_next_level_conflict_and_provenance() {
	let mut builder = LexicalSpec::builder();
	let first = builder.rule_with_provenance(
		Pattern::Literal("é".into()),
		Disposition::Emit(TerminalSymbol::terminal("FIRST")),
		"first authored rule",
	);
	let second = builder.rule_with_provenance(
		Pattern::Literal("é".into()),
		Disposition::Emit(TerminalSymbol::terminal("SECOND")),
		"second authored rule",
	);
	let spec = builder.build();
	let contexts = [vec![], vec![first, second]];

	// Both logical roots fit, but admitting the single next physical state for
	// both contexts would exceed the budget. The old product queue reports the
	// first context whose insertion fails before checking the next-level conflict.
	let limits = ContextualPlanLimits { max_state_context_pairs: 2, ..Default::default() };
	assert!(matches!(
		ContextualScannerPlan::build_with_limits(&spec, &contexts, &Limits::default(), &limits),
		Err(ContextualPlanError::TooManyStateContextPairs { context, limit: 2 })
			if context.index() == 0
	));

	let limits = ContextualPlanLimits::default();
	let error =
		ContextualScannerPlan::build_with_limits(&spec, &contexts, &Limits::default(), &limits)
			.unwrap_err();
	let ContextualPlanError::Conflict(conflict) = error else {
		panic!("fully admitted next level must expose the lexical conflict");
	};
	assert_eq!(conflict.witness, "é");
	assert_eq!(conflict.context.index(), 1);
	assert_eq!(
		conflict.candidates.iter().map(|candidate| candidate.provenance.as_deref()).collect::<Vec<_>>(),
		vec![Some("first authored rule"), Some("second authored rule")]
	);
}

#[test]
fn shared_validator_preserves_context_major_partial_level_failure_index() {
	let mut builder = LexicalSpec::builder();
	let a = builder.emit_literal("a", "A");
	let b = builder.emit_literal("b", "B");
	let spec = builder.build();
	// Canonical order is empty, {a}, {b}; from the start state the next level
	// contains two distinct physical states (K=2). Three roots plus budget six
	// leaves R=3, so floor(R/K)=1 identifies context {a} as the old product
	// traversal's failing insertion.
	let contexts = [vec![], vec![a], vec![b]];
	let limits = ContextualPlanLimits { max_state_context_pairs: 6, ..Default::default() };
	assert!(matches!(
		ContextualScannerPlan::build_with_limits(&spec, &contexts, &Limits::default(), &limits),
		Err(ContextualPlanError::TooManyStateContextPairs { context, limit: 6 })
			if context.index() == 1
	));
}

#[test]
fn empty_context_table_has_zero_logical_and_physical_work() {
	let mut builder = LexicalSpec::builder();
	builder.emit_literal("x", "X");
	let spec = builder.build();
	let limits = ContextualPlanLimits { max_state_context_pairs: 0, ..Default::default() };
	let plan =
		ContextualScannerPlan::build_with_limits(&spec, &[], &Limits::default(), &limits).unwrap();
	assert!(plan.validation().contexts.is_empty());
	assert_eq!(plan.validation().aggregate.context_count, 0);
	assert_eq!(plan.validation().aggregate.reachable_state_context_pairs, 0);
}

#[test]
fn contextual_validation_budgets_are_independent_and_typed() {
	let mut builder = LexicalSpec::builder();
	let a = builder.emit_literal("a", "A");
	let b = builder.emit_literal("b", "B");
	let spec = builder.build();
	let contexts = [vec![a], vec![b]];

	let limits = ContextualPlanLimits { max_contexts: 1, ..ContextualPlanLimits::default() };
	assert!(matches!(
		ContextualScannerPlan::build_with_limits(&spec, &contexts, &Limits::default(), &limits),
		Err(ContextualPlanError::TooManyContexts { count: 2, limit: 1 })
	));

	let limits =
		ContextualPlanLimits { max_state_context_pairs: 0, ..ContextualPlanLimits::default() };
	assert!(matches!(
		ContextualScannerPlan::build_with_limits(&spec, &contexts, &Limits::default(), &limits),
		Err(ContextualPlanError::TooManyStateContextPairs { context, limit: 0 })
			if context.index() == 0
	));
}
