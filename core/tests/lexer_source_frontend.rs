//! Authored textual lexer-source frontend evidence.
//!
//! This integration test is a separate crate from `pyglot`, so it uses only
//! public API. It proves that authored lexer source lowers into the existing
//! `LexicalSpec` model, compiles into a reusable `GlobalScannerPlan`, and
//! behaves equivalently to an independently constructed `LexicalSpec` built with
//! the programmatic builder API.

use pyglot::lex::{Disposition, GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::lexer_source::{LexerSourceErrorKind, parse};
use pyglot::pilot::types::TokenSource;

/// A small representative lexer-source language: literal, regex, skip, and
/// explicit dominance.
const SAMPLE: &str = r#"
lexer {
    IF = "if";
    ID = /[A-Za-z_][A-Za-z0-9_]*/;
    NUMBER = /[0-9]+/ -> NUM;
    WS = /[ \t\r\n]+/ -> skip;

    IF > ID;
}
"#;

/// The same language authored through the programmatic builder API.
fn sample_builder_spec() -> LexicalSpec {
	let mut b = LexicalSpec::builder();
	let if_ = b.emit_literal("if", "IF");
	let id = b.emit_regex(r"[A-Za-z_][A-Za-z0-9_]*", "ID");
	let _number = b.emit_regex(r"[0-9]+", "NUM");
	let _ws = b.skip_regex(r"[ \t\r\n]+");
	b.dominates(if_, id);
	b.build()
}

fn tokenize(plan: &GlobalScannerPlan, source: &str) -> Vec<(String, usize, usize)> {
	let mut scanner = GlobalScanner::new(source, plan);
	let mut out = Vec::new();
	while let Some(tok) = scanner.peek() {
		let span = scanner.token_span().unwrap();
		out.push((tok.name().to_string(), span.start, span.end));
		scanner.bump();
	}
	out
}

#[test]
fn parses_literal_regex_skip_and_dominance_into_lexical_spec() {
	let spec = parse(SAMPLE).expect("sample lexer source must parse");
	let rules = spec.rules();
	assert_eq!(rules.len(), 4);

	// literal emit rule IF
	assert_eq!(rules[0].pattern.to_pattern_string(), "if");
	assert_eq!(rules[0].disposition.name(), Some("IF"));
	// regex emit rule ID
	assert_eq!(rules[1].pattern.to_pattern_string(), r"[A-Za-z_][A-Za-z0-9_]*");
	assert_eq!(rules[1].disposition.name(), Some("ID"));
	// regex -> explicit terminal NUM
	assert_eq!(rules[2].pattern.to_pattern_string(), r"[0-9]+");
	assert_eq!(rules[2].disposition.name(), Some("NUM"));
	// skip rule
	assert!(matches!(rules[3].disposition, Disposition::Skip));

	// explicit dominance IF > ID
	assert!(spec.dominates(rules[0].id, rules[1].id));
	assert!(!spec.dominates(rules[1].id, rules[0].id), "dominance is directed");
}

#[test]
fn textual_and_builder_specs_are_semantically_equivalent() {
	let from_source = parse(SAMPLE).expect("sample must parse");
	let from_builder = sample_builder_spec();

	let a = from_source.rules();
	let b = from_builder.rules();
	assert_eq!(a.len(), b.len(), "same number of rules");
	for (x, y) in a.iter().zip(b.iter()) {
		assert_eq!(x.pattern.to_pattern_string(), y.pattern.to_pattern_string());
		assert_eq!(x.disposition.name(), y.disposition.name());
	}
	// Same explicit dominance relation (directed).
	for i in 0..a.len() {
		for j in 0..a.len() {
			assert_eq!(from_source.dominates(a[i].id, a[j].id), from_builder.dominates(b[i].id, b[j].id));
		}
	}
}

#[test]
fn scanned_tokenization_is_identical_between_textual_and_builder_specs() {
	let plan_source = GlobalScannerPlan::build_default(&parse(SAMPLE).unwrap()).unwrap();
	let plan_builder = GlobalScannerPlan::build_default(&sample_builder_spec()).unwrap();

	for input in ["if", "iffy", "if x = 42", "else", "42", "a1 b2"] {
		assert_eq!(
			tokenize(&plan_source, input),
			tokenize(&plan_builder, input),
			"tokenization must agree for {input:?}"
		);
	}
}

#[test]
fn scanner_plan_is_reusable_across_target_inputs() {
	let plan = GlobalScannerPlan::build_default(&parse(SAMPLE).unwrap()).unwrap();
	let first = tokenize(&plan, "if x = 42");
	let second = tokenize(&plan, "else 7");
	assert!(!first.is_empty());
	assert!(!second.is_empty());
	assert_eq!(first[0], ("IF".to_string(), 0, 2));
}

#[test]
fn exact_target_spans_are_byte_accurate() {
	let plan = GlobalScannerPlan::build_default(&parse(SAMPLE).unwrap()).unwrap();
	let input = "if x12";
	let tokens = tokenize(&plan, input);
	assert_eq!(tokens[0], ("IF".to_string(), 0, 2));
	assert_eq!(tokens[1], ("ID".to_string(), 3, 6));
}

#[test]
fn malformed_lexer_source_reports_a_structured_error_with_span() {
	// Missing semicolon after a rule.
	let err = parse("lexer { A = \"x\" }").unwrap_err();
	assert!(err.span.start <= err.span.end);
	assert!(matches!(err.kind, LexerSourceErrorKind::ExpectedSemicolon));

	// Unknown rule in a dominance relation.
	let err = parse("lexer { A = \"x\"; A > C; }").unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::UnknownRuleInDominance(name) if name == "C"));

	// Duplicate rule.
	let err = parse("lexer { A = \"x\"; A = \"y\"; }").unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::DuplicateRule(name) if name == "A"));

	// Unterminated string.
	let err = parse("lexer { A = \"x; }").unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::UnterminatedString));

	// Self-dominance.
	let err = parse("lexer { A = \"x\"; A > A; }").unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::SelfDominance(name) if name == "A"));

	// Every structured error carries a source span within the document.
	let src = "lexer { B > C; }";
	let err = parse(src).unwrap_err();
	assert!(err.span.start <= src.len() && err.span.end <= src.len());
}

#[test]
fn invalid_regex_is_reported_at_plan_construction() {
	// The lexer-source frontend parses the declaration; an invalid regex is
	// rejected by scanner-plan construction as a structured LexError.
	let src = "lexer { A = /[a-z/; }";
	let spec = parse(src).expect("declaration syntax parses");
	assert!(GlobalScannerPlan::build_default(&spec).is_err());
}

#[test]
fn explicit_terminal_mapping_lets_rule_identity_differ_from_terminal() {
	// Two rules may emit the same parser terminal (NUMBER), matching the
	// canonical model where LexicalRuleId != parser terminal identity.
	let src = r#"
lexer {
    DEC = /[0-9]+/ -> NUM;
    HEX = /0x[0-9a-fA-F]+/ -> NUM;
}
"#;
	let spec = parse(src).unwrap();
	assert_eq!(spec.rules().len(), 2);
	assert_eq!(spec.rules()[0].disposition.name(), Some("NUM"));
	assert_eq!(spec.rules()[1].disposition.name(), Some("NUM"));

	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	assert_eq!(tokenize(&plan, "0x1f"), vec![("NUM".to_string(), 0, 4)]);
	assert_eq!(tokenize(&plan, "42"), vec![("NUM".to_string(), 0, 2)]);
}
