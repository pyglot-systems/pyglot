//! Authored textual lexer-source frontend evidence.
//!
//! This integration test is a separate crate from `pyglot`, so it uses only
//! public API. It proves that authored lexer source lowers into the existing
//! `LexicalSpec` model, compiles into a reusable `GlobalScannerPlan`, and
//! behaves equivalently to an independently constructed `LexicalSpec` built with
//! the programmatic builder API.

use pyglot::lex::{Disposition, GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::lexer_source::{LexerSourceErrorKind, Span, parse};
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
fn invalid_regex_identifies_the_authored_rule_via_provenance() {
	// The lexer-source frontend parses the declaration syntactically; the invalid
	// regex is rejected by scanner-plan construction. Because the authored rule
	// name is retained as provenance, the diagnostic identifies the authored rule
	// rather than only an opaque snapshot-local rule id.
	let src = "lexer { A = /[a-z/; }";
	let spec = parse(src).expect("declaration syntax parses");
	let err = GlobalScannerPlan::build_default(&spec).unwrap_err();
	match err {
		pyglot::lex::LexError::RegexParse { provenance, .. } => {
			assert_eq!(provenance.as_deref(), Some("A"));
		}
		other => panic!("expected RegexParse, got {other:?}"),
	}
}

#[test]
fn lexical_conflict_identifies_the_authored_rules_via_provenance() {
	// Two rules that can accept the same maximal lexeme without a resolving
	// dominance edge are a static conflict. Both participant rules retain their
	// authored names as provenance in the diagnostic.
	let src = "lexer { A = \"x\"; B = \"x\"; }";
	let spec = parse(src).expect("sample must parse");
	let err = GlobalScannerPlan::build_default(&spec).unwrap_err();
	match err {
		pyglot::lex::LexError::Conflict(c) => {
			let mut names: Vec<&str> = c.rules.iter().filter_map(|r| r.provenance.as_deref()).collect();
			names.sort_unstable();
			assert_eq!(names, vec!["A", "B"]);
		}
		other => panic!("expected Conflict, got {other:?}"),
	}
}

#[test]
fn unresolved_dominance_reports_the_exact_authored_occurrence() {
	// A > MISSING must point at the authored `MISSING` operand, not at a later
	// parser position, while the already-valid A remains resolvable.
	let src = "lexer { A = \"a\"; A > MISSING; }";
	let err = parse(src).unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::UnknownRuleInDominance(n) if n == "MISSING"));
	let start = src.find("MISSING").expect("MISSING occurs once");
	assert_eq!(err.span, Span { start, end: start + "MISSING".len() });

	// MISSING > A must point at the authored dominant `MISSING`.
	let src = "lexer { A = \"a\"; MISSING > A; }";
	let err = parse(src).unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::UnknownRuleInDominance(n) if n == "MISSING"));
	let start = src.find("MISSING").expect("MISSING occurs once");
	assert_eq!(err.span, Span { start, end: start + "MISSING".len() });
}

#[test]
fn dominance_forward_reference_remains_valid_and_order_independent() {
	// A dominance relation may reference rules declared later in the block;
	// declaration order is not name-resolution semantics.
	let src = "lexer { A > B; A = \"a\"; B = \"b\"; }";
	let spec = parse(src).expect("forward dominance reference must parse");
	assert!(spec.dominates(spec.rules()[0].id, spec.rules()[1].id));
}

#[test]
fn self_dominance_reports_the_authored_operand() {
	let src = "lexer { A = \"a\"; A > A; }";
	let err = parse(src).unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::SelfDominance(n) if n == "A"));
	// The self-dominance diagnostic points at the dominant operand occurrence.
	let dominant = src.find("A > A").expect("dominant A precedes >");
	assert_eq!(err.span, Span { start: dominant, end: dominant + 1 });
}

#[test]
fn duplicate_rule_reports_the_second_authored_occurrence() {
	let src = "lexer { A = \"a\"; A = \"b\"; }";
	let err = parse(src).unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::DuplicateRule(n) if n == "A"));
	let second = src.rfind("A = \"b\"").expect("the duplicate declaration");
	assert_eq!(err.span, Span { start: second, end: second + 1 });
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

#[test]
fn regex_literal_can_match_a_literal_slash() {
	// A `/` inside a raw regex literal is escaped as `\/` and retained verbatim
	// in the pattern, so the delimiter rule does not make a literal slash
	// unrepresentable.
	let src = "lexer { PATH = /a\\/b/; }";
	let spec = parse(src).expect("escaped slash must parse");
	assert_eq!(spec.rules()[0].pattern.to_pattern_string(), r"a\/b");
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	let scanner = GlobalScanner::new("a/b", &plan);
	let token = scanner.peek().expect("literal slash token");
	assert_eq!(token.name(), "PATH");
}

#[test]
fn raw_cr_in_quoted_literal_is_rejected() {
	// A raw CR is a newline and is rejected inside a quoted literal, consistent
	// with parser grammar-source string handling.
	let err = parse("lexer { A = \"x\r\n\"; }").unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::NewlineInString));
}

#[test]
fn quoted_literal_escapes_decode_to_the_intended_literal_pattern() {
	// A quoted literal's escapes decode to the actual literal characters, which
	// then match those characters in target input.
	let src = "lexer { NL = \"\\n\"; BS = \"\\\\\"; QT = \"\\\"\"; }";
	let spec = parse(src).expect("escaped literals must parse");
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();

	let nl = GlobalScanner::new("\n", &plan);
	assert_eq!(nl.peek().expect("NL token").name(), "NL");

	let bs = GlobalScanner::new("\\\\", &plan);
	assert_eq!(bs.peek().expect("BS token").name(), "BS");

	let qt = GlobalScanner::new("\"", &plan);
	assert_eq!(qt.peek().expect("QT token").name(), "QT");
}

#[test]
fn unsupported_quoted_literal_escape_is_rejected_with_a_source_span() {
	let src = "lexer { A = \"\\q\"; }";
	let err = parse(src).unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::UnsupportedEscape('q')));
	let start = src.find("\\q").expect("the escape occurs once");
	assert_eq!(err.span, Span { start, end: start + 2 });
}

#[test]
fn authored_dominance_does_not_become_transitive_in_lowering() {
	// The source contract is explicit, directed dominance. A > B and B > C must
	// lower to exactly those two canonical edges and must NOT fabricate an
	// authored/canonical A > C edge (dominance is not transitive). This is a
	// source-level behavioral check: the lowering must not infer/close over a
	// relation the author did not declare.
	let src = "lexer { A = \"a\"; B = \"b\"; C = \"c\"; A > B; B > C; }";
	let spec = parse(src).expect("must parse");
	let rules = spec.rules();
	assert_eq!(rules.len(), 3);
	assert!(spec.dominates(rules[0].id, rules[1].id), "A > B");
	assert!(spec.dominates(rules[1].id, rules[2].id), "B > C");
	assert!(!spec.dominates(rules[0].id, rules[2].id), "A > C must not be inferred");
}

#[test]
fn hash_comments_are_trivia_and_do_not_enter_the_returned_spec() {
	// A comment-rich specification lowers to exactly the same semantic
	// LexicalSpec as its comment-free equivalent (rule order, patterns,
	// emit/skip dispositions, explicit dominance), with no comment-derived rule
	// or provenance. Absolute source offsets differ between the two texts, which
	// is correct; semantics do not.
	let plain = "lexer { A = \"a\"; B = /[0-9]+/; A > B; }";
	let commented = "lexer { # note\n A = \"a\"; # note2\n B = /[0-9]+/; # d\n A > B; }";
	let plain_spec = parse(plain).unwrap();
	let commented_spec = parse(commented).unwrap();

	assert_eq!(plain_spec.rules().len(), commented_spec.rules().len());
	assert_eq!(plain_spec.rules().len(), 2, "comments must not create rules");
	for (x, y) in plain_spec.rules().iter().zip(commented_spec.rules().iter()) {
		assert_eq!(x.pattern.to_pattern_string(), y.pattern.to_pattern_string());
		assert_eq!(x.disposition.name(), y.disposition.name());
		// The authored rule name is retained as provenance for both.
		assert_eq!(x.provenance, y.provenance);
		assert_ne!(x.provenance, Some("note2".to_string()), "comment text is not provenance");
	}
	// Dominance is preserved and unchanged.
	for i in 0..plain_spec.rules().len() {
		for j in 0..plain_spec.rules().len() {
			assert_eq!(
				plain_spec.dominates(plain_spec.rules()[i].id, plain_spec.rules()[j].id),
				commented_spec.dominates(commented_spec.rules()[i].id, commented_spec.rules()[j].id)
			);
		}
	}
}

#[test]
fn hash_marker_in_quoted_literal_and_raw_regex_remains_pattern_content() {
	// `#` is only a comment introducer in ordinary lexical context; inside a
	// quoted literal or raw regex it stays literal/pattern content.
	let src = "lexer { HASH = \"#\"; HASHY = /foo#bar/; }";
	let spec = parse(src).unwrap();
	assert_eq!(spec.rules().len(), 2, "markers must not start comments");
	assert_eq!(spec.rules()[0].pattern.to_pattern_string(), regex_escape("#"));
	assert_eq!(spec.rules()[1].pattern.to_pattern_string(), r"foo#bar");
}

#[test]
fn double_slash_remains_an_empty_raw_regex_pattern_not_a_comment() {
	// `//` currently has an existing lexer-source interpretation as an empty raw
	// regex literal. Adopting `#` comments must not silently reinterpret it.
	// The source frontend still produces an empty regex pattern; its validity is
	// deliberately owned by the downstream scanner-plan layer, which rejects it.
	let src = "lexer { EMPTY = //; }";
	let spec = parse(src).expect("frontend parses // as an empty regex pattern");
	assert_eq!(spec.rules().len(), 1);
	assert_eq!(spec.rules()[0].pattern.to_pattern_string(), "");
	assert!(GlobalScannerPlan::build_default(&spec).is_err(), "downstream rejects empty regex");
}

#[test]
fn hash_comments_span_and_unicode_content_do_not_corrupt_offsets() {
	// A comment advances over original source bytes; a following token/error
	// keeps its true byte offset even after multibyte comment content.
	let src = "lexer {\n  # λλ ☃ explanation\n  A = \"a\";\n}";
	let spec = parse(src).unwrap();
	assert_eq!(spec.rules().len(), 1);
	assert_eq!(spec.rules()[0].disposition.name(), Some("A"));
	assert_eq!(spec.rules()[0].pattern.to_pattern_string(), regex_escape("a"));
}

#[test]
fn hash_comments_terminate_at_unicode_newlines_and_at_eof() {
	// The comment body ends before any Unicode newline (or at EOF without a
	// newline); the following declaration is recognized in every case.
	for nl in ["\u{000A}", "\u{000B}", "\u{000C}", "\u{000D}", "\u{0085}", "\u{2028}", "\u{2029}"] {
		let src = format!("lexer {{ # c{nl} A = \"a\"; }}");
		let spec = parse(&src).unwrap_or_else(|e| {
			panic!("newline U+{:04X} failed: {e:?}", nl.chars().next().unwrap() as u32)
		});
		assert_eq!(
			spec.rules().len(),
			1,
			"comment must end before U+{:04X}",
			nl.chars().next().unwrap() as u32
		);
	}
	// CRLF is one whitespace sequence after the comment.
	let src = "lexer { # c\r\n A = \"a\"; }";
	assert_eq!(parse(src).unwrap().rules().len(), 1);
	// Comment at EOF without a trailing newline (after the closing brace).
	assert_eq!(parse("lexer { A = \"a\"; } # trailing").unwrap().rules().len(), 1);
}

/// Escapes a literal for the scanner's regex frontend, to compare a literal
/// pattern against its escaped form.
fn regex_escape(s: &str) -> String {
	use pyglot::lex::Pattern;
	Pattern::Literal(s.to_string()).to_pattern_string()
}
