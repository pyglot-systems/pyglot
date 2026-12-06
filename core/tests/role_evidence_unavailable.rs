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
//! below reach the same product with 12,480 children (about 1.2 million cells,
//! a 20% margin over the bound) and 9,216 children below it.
//!
//! Test-suite cost is part of this witness, not an afterthought: the parse of
//! the tripping shape dominates the whole workspace suite in a debug build.
//! The plans and both documents are therefore built once behind `OnceLock`
//! accessors and leaked for `'static` shared use (leaking inside a test binary
//! is acceptable), and all four queries run read-only against that shared
//! preparation. The child count, not the role count, sets the bound: raising
//! the role count lowers the required children one-for-one but raises the
//! projection's per-handle cost, so the same cell product at 192 roles by 32
//! children measured 33.5 s where 96 roles by 130 children measures about 8 s
//! in debug. Fewer roles with more children is the cheaper discriminating
//! shape. The `MAX_ROLE_PRODUCT_CELLS` bound is a private production
//! constant; it is intentionally not parameterized here, so the below/above
//! pair on the production constant is the boundary coverage, and the above
//! shape keeps a margin wide enough that small state-count changes cannot flip
//! it under the bound.
//!
//! The earlier `probe_threshold` and `probe_wide` probes are removed rather than
//! gated: `probe_threshold` printed a whole match vector, which produced hundreds
//! of megabytes of test output and pushed `cargo test --workspace` past 30
//! minutes, and `probe_wide` swept repetition counts that this file now covers
//! with assertions instead of println.

use std::sync::OnceLock;

use pyglot::lex::{GlobalScannerPlan, LexicalSpec};
use pyglot::parser::{ParserPlan, ParserPlanWithRoles};
use pyglot::structural::{
	FieldOutcome, QueryFailureCause, StructuralDocument, StructuralPlan, query_with_budgets,
};

/// Authored roles on the owner production, each lowering to roughly one program
/// state.
const ROLE_COUNT: usize = 96;
/// Children per authored role in the shape that exceeds the cell bound:
/// 96 roles by 130 children gives 12,480 immediate children on one handle,
/// about 1.2 million projection cells — above the bound with a margin that a
/// few program states either way cannot flip.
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

/// Shared immutable preparation. Parsing the tripping shape dominates the
/// suite cost, so the plan and both documents are constructed once. Leaking
/// them keeps the borrow graph simple inside a test binary.
fn plans() -> &'static ParserPlanWithRoles {
	static PLANS: OnceLock<&'static ParserPlanWithRoles> = OnceLock::new();
	PLANS.get_or_init(|| {
		Box::leak(Box::new(
			ParserPlan::build_with_roles(&role_grammar(ROLE_COUNT))
				.expect("role grammar compiles"),
		))
	})
}

fn scanner() -> &'static GlobalScannerPlan {
	static SCANNER: OnceLock<&'static GlobalScannerPlan> = OnceLock::new();
	SCANNER.get_or_init(|| Box::leak(Box::new(scanner_plan(ROLE_COUNT))))
}

fn structural() -> &'static StructuralPlan<'static> {
	static STRUCTURAL: OnceLock<&'static StructuralPlan<'static>> = OnceLock::new();
	STRUCTURAL.get_or_init(|| {
		Box::leak(Box::new(StructuralPlan::with_authored_roles(plans())))
	})
}

/// Document over the shape whose role-product projection exceeds the bound.
fn tripping_document() -> &'static StructuralDocument {
	static DOCUMENT: OnceLock<&'static StructuralDocument> = OnceLock::new();
	DOCUMENT.get_or_init(|| {
		Box::leak(Box::new(
			StructuralDocument::parse(
				structural(),
				scanner(),
				input(ROLE_COUNT, TRIPPING_REPETITIONS),
			)
			.expect("grammar accepts the repetition input"),
		))
	})
}

/// Document over the shape just inside the bound.
fn bounded_document() -> &'static StructuralDocument {
	static DOCUMENT: OnceLock<&'static StructuralDocument> = OnceLock::new();
	DOCUMENT.get_or_init(|| {
		Box::leak(Box::new(
			StructuralDocument::parse(
				structural(),
				scanner(),
				input(ROLE_COUNT, BOUNDED_REPETITIONS),
			)
			.expect("grammar accepts the bounded input"),
		))
	})
}

/// A supported grammar whose handle exceeds the role-product bound with only
/// valid input: the query is role-qualified, so it has no eligibility answer and
/// must report unavailable evidence instead of an empty match set.
#[test]
fn exceeding_the_cell_bound_fails_a_role_query_instead_of_reporting_no_match() {
	let structural = structural();
	let document = tripping_document();
	let query = structural
		.compile_query("(component:Owner r0:(component:C0) @x)")
		.expect("role query compiles");
	let outcome = query_with_budgets(document.tree(), &query, usize::MAX, usize::MAX);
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
		"tripping shape: roles={ROLE_COUNT} repetitions={TRIPPING_REPETITIONS} children={}:{}",
		ROLE_COUNT,
		TRIPPING_REPETITIONS,
	);
}

/// The same production at a smaller child count must still answer with matches,
/// so the failure above cannot be reproduced by a plan that never projects roles.
#[test]
fn the_same_production_below_the_cell_bound_still_returns_matches() {
	let structural = structural();
	let document = bounded_document();
	let query = structural
		.compile_query("(component:Owner r0:(component:C0) @x)")
		.expect("role query compiles");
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
	let structural = structural();
	let document = tripping_document();
	let query = structural
		.compile_query("(component:Owner (component:C0) @x)")
		.expect("unqualified query compiles");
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
	let structural = structural();
	let document = bounded_document();
	let query_text = format!("(component:Owner r{ROLE_INDEX}:(component:C{ROLE_INDEX}) @x)");
	let query = structural.compile_query(&query_text).expect("non-first role query compiles");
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
