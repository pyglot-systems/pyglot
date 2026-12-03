//! Witness for the bounded role-product projection and for how a role-qualified
//! query reports evidence that the bound withheld.
//!
//! The projection cost of one completed handle is
//! `(immediate children + 1) * owner program states`, capped at
//! `MAX_ROLE_PRODUCT_CELLS` in `core/src/roles.rs`, so the tripping shape is a
//! product of two authored factors. Each authored role here lowers to roughly one
//! program state, and each `+` repetition contributes children on top of those
//! states, which is what pushes the cell count past the bound.
//!
//! Repetition alone cannot reach the bound at any cheap size. Measured on
//! `Items = @item Item+`, 400,000 children did not complete inside a 300-second
//! release run, and a separate measurement at 500,000 children returned about
//! 250,000 matches in 22 seconds without ever withholding evidence: a single
//! authored role supplies one program state, so the product only reaches the
//! bound at roughly one million children, where parsing dominates. The shapes
//! below reach the same product with 18,432 children and cost about 1.5 seconds
//! in release and well under a second below the bound.
//!
//! The earlier `probe_threshold` and `probe_wide` probes are removed rather than
//! gated: `probe_threshold` printed a whole match vector, which produced hundreds
//! of megabytes of test output and pushed `cargo test --workspace` past 30
//! minutes, and `probe_wide` swept repetition counts that this file now covers
//! with assertions instead of println.

use std::time::Instant;

use pyglot::lex::{GlobalScannerPlan, LexicalSpec};
use pyglot::parser::ParserPlan;
use pyglot::structural::{
	FieldOutcome, QueryFailureCause, StructuralDocument, StructuralPlan, query_with_budgets,
};

/// Authored roles on the owner production, each lowering to roughly one program
/// state.
const ROLE_COUNT: usize = 96;
/// Children per authored role in the shape that exceeds the cell bound:
/// 96 roles by 192 children gives 18,432 immediate children on one handle.
const TRIPPING_REPETITIONS: usize = 192;
/// Children per authored role in the shape just below the cell bound: 96 roles
/// by 96 children gives 9,216 immediate children on the same production.
const BOUNDED_REPETITIONS: usize = 96;

/// One flat owner production whose every role annotates a `+` repetition of a
/// distinct terminal, so the handle carries `role_count * repetitions` children.
fn role_grammar(role_count: usize) -> String {
	let mut source = String::from("axiom Owner;\nOwner =");
	let mut rules = String::new();
	for index in 0..role_count {
		source.push_str(&format!(" @r{index} C{index}+"));
		rules.push_str(&format!("C{index} = \"t{index}\";\n"));
	}
	source.push_str(";\n");
	source.push_str(&rules);
	source
}

fn scanner_plan(role_count: usize) -> GlobalScannerPlan {
	let mut spec = LexicalSpec::builder();
	for index in 0..role_count {
		let token = format!("t{index}");
		spec.emit_literal(&token, token.clone());
	}
	spec.skip_regex(r"\s+");
	GlobalScannerPlan::build_default(&spec.build()).expect("scanner compiles")
}

/// `role_count * repetitions` tokens, grouped by role in production order.
fn input(role_count: usize, repetitions: usize) -> String {
	let mut input = String::new();
	for index in 0..role_count {
		input.push_str(&format!("{} ", format!("t{index}").repeat(repetitions)));
	}
	input
}

/// A supported grammar whose handle exceeds the role-product bound with only
/// valid input: the query is role-qualified, so it has no eligibility answer and
/// must report unavailable evidence instead of an empty match set.
#[test]
fn exceeding_the_cell_bound_fails_a_role_query_instead_of_reporting_no_match() {
	let source = role_grammar(ROLE_COUNT);
	let parser = ParserPlan::build_with_roles(&source).expect("role grammar compiles");
	let structural = StructuralPlan::with_authored_roles(&parser);
	let scanner = scanner_plan(ROLE_COUNT);
	let query = structural
		.compile_query("(component:Owner r0:(component:C0) @x)")
		.expect("role query compiles");
	let start = Instant::now();
	let document =
		StructuralDocument::parse(&structural, &scanner, input(ROLE_COUNT, TRIPPING_REPETITIONS))
			.expect("grammar accepts the repetition input");
	let parse = start.elapsed();
	let start = Instant::now();
	let outcome = query_with_budgets(document.tree(), &query, usize::MAX, usize::MAX);
	let query_time = start.elapsed();
	// The withheld projection is visible through the field API on the same handle.
	assert!(matches!(document.root_node().field("r0"), FieldOutcome::Unavailable));
	let cause = match outcome {
		Err(error) => error.cause(),
		Ok(matches) => panic!(
			"{} roles by {TRIPPING_REPETITIONS} repetitions returned {} matches, expected the cell bound to withhold role evidence",
			ROLE_COUNT,
			matches.len()
		),
	};
	assert_eq!(cause, QueryFailureCause::RoleEvidenceUnavailable);
	println!(
		"tripping shape: roles={ROLE_COUNT} repetitions={TRIPPING_REPETITIONS} children={}:{} grammar_bytes={} parse={parse:?} query={query_time:?}",
		ROLE_COUNT,
		TRIPPING_REPETITIONS,
		source.len()
	);
}

/// The same production at a smaller child count must still answer with matches,
/// so the failure above cannot be reproduced by a plan that never projects roles.
#[test]
fn the_same_production_below_the_cell_bound_still_returns_matches() {
	let source = role_grammar(ROLE_COUNT);
	let parser = ParserPlan::build_with_roles(&source).expect("role grammar compiles");
	let structural = StructuralPlan::with_authored_roles(&parser);
	let scanner = scanner_plan(ROLE_COUNT);
	let query = structural
		.compile_query("(component:Owner r0:(component:C0) @x)")
		.expect("role query compiles");
	let document =
		StructuralDocument::parse(&structural, &scanner, input(ROLE_COUNT, BOUNDED_REPETITIONS))
			.expect("grammar accepts the repetition input");
	let matches =
		query_with_budgets(document.tree(), &query, usize::MAX, usize::MAX).unwrap_or_else(|error| {
			panic!(
				"{} roles by {BOUNDED_REPETITIONS} repetitions is inside the cell bound, got {:?}",
				ROLE_COUNT,
				error.cause()
			)
		});
	assert_eq!(matches.len(), BOUNDED_REPETITIONS);
	assert!(matches!(document.root_node().field("r0"), FieldOutcome::Many(_)));
}

/// Withholding role evidence must not disturb recognition or an unqualified
/// traversal of the very handle that exceeded the bound.
#[test]
fn the_unqualified_query_still_answers_on_the_shape_that_trips_the_bound() {
	let source = role_grammar(ROLE_COUNT);
	let parser = ParserPlan::build_with_roles(&source).expect("role grammar compiles");
	let structural = StructuralPlan::with_authored_roles(&parser);
	let scanner = scanner_plan(ROLE_COUNT);
	let query = structural
		.compile_query("(component:Owner (component:C0) @x)")
		.expect("unqualified query compiles");
	let document =
		StructuralDocument::parse(&structural, &scanner, input(ROLE_COUNT, TRIPPING_REPETITIONS))
			.expect("grammar accepts the repetition input");
	let matches =
		query_with_budgets(document.tree(), &query, usize::MAX, usize::MAX).unwrap_or_else(|error| {
			panic!("an unqualified query does not need role evidence, got {:?}", error.cause())
		});
	assert_eq!(matches.len(), TRIPPING_REPETITIONS);
}

/// The bound tests above all bind `r0` to `C0`, so an eligibility oracle that
/// resolves every role-qualified query against the first child of the handle
/// would answer them identically. This query names a middle authored role and the
/// child kind of the same index, neither of them first, on the bounded shape whose
/// projection completes, and requires the matches carried by that role.
#[test]
fn a_beyond_first_role_query_returns_its_matches_below_the_cell_bound() {
	// Middle index: not the first authored role and not the last, so an oracle
	// keyed on either end of the child list is caught.
	const ROLE_INDEX: usize = 47;
	let source = role_grammar(ROLE_COUNT);
	let parser = ParserPlan::build_with_roles(&source).expect("role grammar compiles");
	let structural = StructuralPlan::with_authored_roles(&parser);
	let scanner = scanner_plan(ROLE_COUNT);
	let query_text = format!("(component:Owner r{ROLE_INDEX}:(component:C{ROLE_INDEX}) @x)");
	let query = structural.compile_query(&query_text).expect("non-first role query compiles");
	let document =
		StructuralDocument::parse(&structural, &scanner, input(ROLE_COUNT, BOUNDED_REPETITIONS))
			.expect("grammar accepts the repetition input");
	let matches =
		query_with_budgets(document.tree(), &query, usize::MAX, usize::MAX).unwrap_or_else(|error| {
			panic!(
				"role r{ROLE_INDEX} bound to C{ROLE_INDEX} is inside the cell bound, got {:?}",
				error.cause()
			)
		});
	assert_eq!(matches.len(), BOUNDED_REPETITIONS);
	assert!(matches!(document.root_node().field(&format!("r{ROLE_INDEX}")), FieldOutcome::Many(_)));
}
