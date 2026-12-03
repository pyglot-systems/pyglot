//! The typed failure cause is the classification channel for query failures.
//!
//! These tests drive real exhaustion through the public query entry points in a
//! separate crate, so they also prove the cause crosses the public boundary and
//! is not an internal detail. A second consumer repository used to classify
//! these two failures by comparing the rendered message; that comparison is
//! replaced by [`QueryError::cause`], which is what the assertions below pin.

use pyglot::lex::{GlobalScannerPlan, LexicalSpec};
use pyglot::parser::ParserPlan;
use pyglot::structural::{
	QueryError, QueryFailureCause, StructuralDocument, StructuralPlan, compile_query,
	query_with_budgets, query_with_limit, validate_query,
};

const GRAMMAR: &str = r#"
axiom Document;
terminal STRING;
terminal NUMBER;
terminal LBRACE;
terminal RBRACE;
terminal COLON;
terminal COMMA;
Document = Object;
Object = LBRACE Members RBRACE;
Members = Member (COMMA Member)*;
Member = STRING COLON Value;
Value = STRING | NUMBER;
"#;

fn document() -> (StructuralPlan, StructuralDocument) {
	let parser = ParserPlan::build(GRAMMAR).expect("grammar compiles");
	let mut spec = LexicalSpec::builder();
	spec.emit_regex(r#""([^"\\]|\\.)*""#, "STRING");
	spec.emit_regex(r"[0-9]+", "NUMBER");
	spec.emit_literal("{", "LBRACE");
	spec.emit_literal("}", "RBRACE");
	spec.emit_literal(":", "COLON");
	spec.emit_literal(",", "COMMA");
	spec.skip_regex(r"\s+");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).expect("scanner compiles");
	let structural = StructuralPlan::new(&parser);
	let source = format!(
		"{{{}}}",
		(0..8).map(|index| format!("\"k{index}\": {index}")).collect::<Vec<_>>().join(", ")
	);
	let doc = StructuralDocument::parse(&structural, &scanner, &source).expect("valid input");
	(structural, doc)
}

/// Asserts the typed cause and the byte-exact rendered message together. The
/// message assertion documents the stability guarantee; the cause assertion is
/// the contract a consumer branches on, so a hard-coded cause of any single
/// variant fails at least one of the three exhaustion tests below.
fn assert_cause(error: &QueryError, cause: QueryFailureCause, message: &str) {
	assert_eq!(error.cause(), cause, "typed cause: {error:?}");
	assert_eq!(error.message(), message, "message text: {error:?}");
	assert_eq!(error.to_string(), message, "rendering must stay the message alone");
}

#[test]
fn work_budget_exhaustion_carries_its_own_cause() {
	let (structural, doc) = document();
	let pattern = structural.compile_query("(component:Member (terminal:STRING) @key)").unwrap();
	let exhausted = query_with_budgets(doc.tree(), &pattern, 100, 1).unwrap_err();
	assert_cause(
		&exhausted,
		QueryFailureCause::SearchWorkBudgetExhausted,
		"query search-work budget exceeded",
	);
}

#[test]
fn completed_match_limit_carries_its_own_cause() {
	let (structural, doc) = document();
	let pattern = structural
		.compile_query("(component:Member (terminal:STRING) @key (component:Value))")
		.unwrap();
	// Eight members exist, so a cap of two is a genuine truncation and not a
	// pattern that simply matches nothing.
	let limited = query_with_limit(doc.tree(), &pattern, 2).unwrap_err();
	assert_cause(
		&limited,
		QueryFailureCause::CompletedMatchLimitExceeded,
		"query completed-match limit exceeded",
	);
}

#[test]
fn the_two_exhaustion_causes_distinguish_from_each_other() {
	let (structural, doc) = document();
	let pattern = structural.compile_query("(component:Member (terminal:STRING) @key)").unwrap();
	let work = query_with_budgets(doc.tree(), &pattern, 100, 1).unwrap_err();
	let capped = query_with_limit(doc.tree(), &pattern, 2).unwrap_err();
	assert_ne!(work.cause(), capped.cause());
	// Under a budget large enough to finish, the same cap hit is still the limit
	// cause, so the two channels are not selected by the call site shape.
	let capped_under_budget =
		query_with_budgets(doc.tree(), &pattern, 2, 100_000).unwrap_err();
	assert_eq!(capped_under_budget.cause(), QueryFailureCause::CompletedMatchLimitExceeded);
}

#[test]
fn a_pattern_rejection_carries_neither_exhaustion_cause() {
	let (structural, doc) = document();
	// Compiles fine: kind checking is a validation step against the schema.
	let pattern = compile_query("(component:Nope)").unwrap();
	let rejected = validate_query(doc.schema(), &pattern).unwrap_err();
	assert_eq!(rejected.cause(), QueryFailureCause::Other, "not a limit failure: {rejected:?}");
	assert!(!matches!(
		rejected.cause(),
		QueryFailureCause::SearchWorkBudgetExhausted | QueryFailureCause::CompletedMatchLimitExceeded
	));
}

#[test]
fn a_cross_schema_query_carries_neither_exhaustion_cause() {
	let (structural, doc) = document();
	let other_parser = ParserPlan::build(GRAMMAR).expect("second grammar compiles");
	let other_structural = StructuralPlan::new(&other_parser);
	let foreign = other_structural.compile_query("(component:Member)").unwrap();
	let mismatched = query_with_limit(doc.tree(), &foreign, 100).unwrap_err();
	assert_eq!(mismatched.cause(), QueryFailureCause::Other, "schema mismatch: {mismatched:?}");
}

#[test]
fn the_cause_survives_the_std_error_boundary_without_a_source() {
	let (structural, doc) = document();
	let pattern = structural.compile_query("(component:Member (terminal:STRING) @key)").unwrap();
	let error = query_with_budgets(doc.tree(), &pattern, 100, 1).unwrap_err();
	let erased: &dyn std::error::Error = &error;
	// The cause is a category, not a nested error, so no source is chained:
	// consumers classify with `cause` and only render the erased display.
	assert!(erased.source().is_none(), "the cause is not an underlying error");
	assert_eq!(erased.to_string(), "query search-work budget exceeded");
}
