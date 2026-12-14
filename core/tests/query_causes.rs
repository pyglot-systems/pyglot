//! The typed failure cause is the classification channel for query failures.
//!
//! These tests drive real exhaustion through the public query entry points from a
//! separate crate, so they also prove the cause crosses the public boundary and is
//! not an internal detail. Another consumer repository used to classify these two
//! failures by comparing the rendered message; that comparison is replaced by
//! QueryError::cause, which is what the assertions below pin.

use pyglot::lexer::{GlobalScannerPlan, LexicalSpec};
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

const SOURCE: &str = r#"{"k0": 0, "k1": 1, "k2": 2, "k3": 3, "k4": 4, "k5": 5, "k6": 6, "k7": 7}"#;

fn plans() -> (ParserPlan, GlobalScannerPlan) {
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
	(parser, scanner)
}

/// Asserts the typed cause and the byte-exact rendering together. The message
/// assertion records the stability guarantee for renderers; the cause assertion is
/// the contract a consumer branches on, so a cause hard-coded to any single variant
/// fails at least one of the tests below rather than the whole file vacuously.
fn assert_cause(error: &QueryError, cause: QueryFailureCause, message: &str) {
	assert_eq!(error.cause(), cause, "typed cause: {error:?}");
	assert_eq!(error.message(), message, "message text: {error:?}");
	assert_eq!(error.to_string(), message, "rendering is the message alone");
}

#[test]
fn work_budget_exhaustion_carries_its_own_cause() {
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&structural, &scanner, SOURCE).expect("valid input");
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
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&structural, &scanner, SOURCE).expect("valid input");
	let pattern =
		structural.compile_query("(component:Member (terminal:STRING) (component:Value))").unwrap();
	// Eight members exist, so a cap of two truncates a real answer set instead of
	// rejecting a pattern that could not match at all.
	let limited = query_with_limit(doc.tree(), &pattern, 2).unwrap_err();
	assert_cause(
		&limited,
		QueryFailureCause::CompletedMatchLimitExceeded,
		"query completed-match limit exceeded",
	);
}

#[test]
fn the_two_exhaustion_causes_distinguish_from_each_other() {
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&structural, &scanner, SOURCE).expect("valid input");
	let pattern = structural.compile_query("(component:Member (terminal:STRING) @key)").unwrap();
	let work = query_with_budgets(doc.tree(), &pattern, 100, 1).unwrap_err();
	let capped = query_with_limit(doc.tree(), &pattern, 2).unwrap_err();
	assert_ne!(work.cause(), capped.cause());
	// The same cap hit under a work budget large enough to finish selects the limit
	// cause as well, so the causes are not a re-encoding of which entry point ran.
	let capped_under_budget = query_with_budgets(doc.tree(), &pattern, 2, 100_000).unwrap_err();
	assert_eq!(capped_under_budget.cause(), QueryFailureCause::CompletedMatchLimitExceeded);
}

#[test]
fn a_pattern_rejection_carries_neither_exhaustion_cause() {
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&structural, &scanner, SOURCE).expect("valid input");
	// The pattern compiles; kind checking is the separate validation step.
	let pattern = compile_query("(component:Nope)").unwrap();
	let rejected = validate_query(doc.schema(), &pattern).unwrap_err();
	assert_eq!(rejected.cause(), QueryFailureCause::Other, "not a limit failure: {rejected:?}");
	assert!(!matches!(
		rejected.cause(),
		QueryFailureCause::SearchWorkBudgetExhausted | QueryFailureCause::CompletedMatchLimitExceeded
	));
}

#[test]
fn an_uncompilable_pattern_carries_neither_exhaustion_cause() {
	let (parser, _) = plans();
	let structural = StructuralPlan::new(&parser);
	// An unclosed pattern never reaches search at all, so it is a third failure family
	// that the contract must not fold into either limit cause.
	let rejected = structural.compile_query("(component:Member (terminal:STRING)").unwrap_err();
	assert_eq!(
		rejected.cause(),
		QueryFailureCause::Other,
		"a pattern rejection is not a limit failure: {rejected:?}"
	);
}

#[test]
fn a_cross_schema_query_carries_neither_exhaustion_cause() {
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&structural, &scanner, SOURCE).expect("valid input");
	let other_parser = ParserPlan::build(GRAMMAR).expect("second grammar compiles");
	let other_structural = StructuralPlan::new(&other_parser);
	let foreign = other_structural.compile_query("(component:Member)").unwrap();
	let mismatched = query_with_limit(doc.tree(), &foreign, 100).unwrap_err();
	assert_eq!(mismatched.cause(), QueryFailureCause::Other, "schema mismatch: {mismatched:?}");
}

#[test]
fn the_cause_survives_the_std_error_boundary_without_a_source() {
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&structural, &scanner, SOURCE).expect("valid input");
	let pattern = structural.compile_query("(component:Member (terminal:STRING) @key)").unwrap();
	let error = query_with_budgets(doc.tree(), &pattern, 100, 1).unwrap_err();
	let erased: &dyn std::error::Error = &error;
	// The cause is a category and not a nested error, so nothing is chained as a
	// source: a consumer that only holds the erased value can still render it, and
	// must hold the concrete error to classify it.
	assert!(erased.source().is_none(), "the cause is not an underlying error");
	assert_eq!(erased.to_string(), "query search-work budget exceeded");
	assert_eq!(error.cause(), QueryFailureCause::SearchWorkBudgetExhausted);
}
