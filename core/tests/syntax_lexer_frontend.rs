//! Authored textual lexer-source frontend evidence.
//!
//! This integration test is a separate crate from `pyglot`, so it uses only
//! public API. It proves that authored lexer source lowers into the existing
//! `LexicalSpec` model, compiles into a reusable `GlobalScannerPlan`, and
//! behaves equivalently to an independently constructed `LexicalSpec` built with
//! the programmatic builder API.

use pyglot::lexer::{
	Disposition, ExpressionOwner, GlobalScanner, GlobalScannerPlan, LexError, LexicalSpec, Pattern,
	RegularExpression,
};
use pyglot::pilot::types::TokenSource;
use pyglot::syntax::lexer::{LexerSourceErrorKind, Span, parse};

/// A small representative lexer-source language: literal, regex, skip, and
/// explicit dominance.
const SAMPLE: &str = r#"
IF = "if"
ID = /[A-Za-z_][A-Za-z0-9_]*/
NUMBER = /[0-9]+/ -> NUM
WS = /[ \t\r\n]+/ -> skip

IF > ID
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
	assert_eq!(rules[0].pattern.to_pattern_string().as_deref(), Some("if"));
	assert_eq!(rules[0].disposition.name(), Some("IF"));
	// regex emit rule ID
	assert_eq!(rules[1].pattern.to_pattern_string().as_deref(), Some(r"[A-Za-z_][A-Za-z0-9_]*"));
	assert_eq!(rules[1].disposition.name(), Some("ID"));
	// regex -> explicit terminal NUM
	assert_eq!(rules[2].pattern.to_pattern_string().as_deref(), Some(r"[0-9]+"));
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
fn direct_declarations_are_the_file_contract_and_wrapper_is_rejected() {
	let spec = parse("A = \"a\"\nB = /b+/").expect("direct declaration file must parse");
	assert_eq!(spec.rules().len(), 2);

	let wrapped = "lexer {\nA = \"a\"\n}";
	let err = parse(wrapped).unwrap_err();
	let brace = wrapped.find('{').unwrap();
	assert_eq!(err.kind, LexerSourceErrorKind::InvalidCharacter('{'));
	assert_eq!(err.span, Span { start: brace, end: brace + 1 });
}

#[test]
fn newlines_and_semicolons_separate_declarations_and_trailing_semicolon_is_optional() {
	assert_eq!(parse("A = \"a\"\nB = \"b\"").unwrap().rules().len(), 2);
	assert_eq!(parse("A = \"a\"; B = \"b\"").unwrap().rules().len(), 2);
	assert_eq!(parse("A = \"a\";").unwrap().rules().len(), 1);
	assert_eq!(parse("A = \"a\"").unwrap().rules().len(), 1);
}

#[test]
fn horizontal_whitespace_alone_does_not_separate_declarations() {
	let src = "A = \"a\" \t B = \"b\"";
	let err = parse(src).unwrap_err();
	let second = src.find("B =").unwrap();
	assert_eq!(err.kind, LexerSourceErrorKind::ExpectedDeclarationSeparator);
	assert_eq!(err.span, Span { start: second, end: second + 1 });
}

#[test]
fn logical_newlines_continue_rhs_formatting_without_splitting_headers() {
	let src = r#"A =
"a"
    -> ALPHA
B =
/b+/ -> skip
A > B"#;
	let spec = parse(src).expect("RHS and following-line dispositions continue across newlines");
	assert_eq!(spec.rules().len(), 2);
	assert_eq!(spec.rules()[0].disposition.name(), Some("ALPHA"));
	assert!(matches!(spec.rules()[1].disposition, Disposition::Skip));
	assert!(spec.dominates(spec.rules()[0].id, spec.rules()[1].id));

	for rejected in ["A\n= \"a\"", "A = \"a\" ->\nALPHA", "A >\nB", "A\n> B"] {
		assert!(parse(rejected).is_err(), "token-per-line form unexpectedly accepted: {rejected:?}");
	}
}

#[test]
fn comments_preserve_declaration_and_continuation_boundaries() {
	let src = r#"# leading
A = # after equals
"a" # after pattern
-> ALPHA # declaration boundary
B = /b+/ # another boundary
A > B # trailing"#;
	let spec = parse(src).expect("comments leave their logical newlines in place");
	assert_eq!(spec.rules().len(), 2);
	assert_eq!(spec.rules()[0].disposition.name(), Some("ALPHA"));
	assert!(spec.dominates(spec.rules()[0].id, spec.rules()[1].id));
}

#[test]
fn crlf_and_unicode_newlines_separate_declarations_without_changing_offsets() {
	for newline in
		["\r\n", "\u{000A}", "\u{000B}", "\u{000C}", "\u{000D}", "\u{0085}", "\u{2028}", "\u{2029}"]
	{
		let src = format!("A = \"a\"{newline}B = \"b\"");
		let spec = parse(&src).unwrap_or_else(|e| {
			panic!("newline {newline:?} failed: {e:?}");
		});
		assert_eq!(spec.rules().len(), 2, "newline {newline:?}");
	}

	let src = "# λλ ☃\r\nA = \"a\"\u{2028}B = \"b\"   C = \"c\"";
	let err = parse(src).unwrap_err();
	let third = src.find("C =").unwrap();
	assert_eq!(err.kind, LexerSourceErrorKind::ExpectedDeclarationSeparator);
	assert_eq!(err.span, Span { start: third, end: third + 1 });
}

#[test]
fn malformed_lexer_source_reports_a_structured_error_with_span() {
	// Horizontal whitespace does not separate otherwise complete declarations.
	let err = parse("A = \"x\" B = \"y\"").unwrap_err();
	assert!(err.span.start <= err.span.end);
	assert!(matches!(err.kind, LexerSourceErrorKind::ExpectedDeclarationSeparator));

	// Unknown rule in a dominance relation.
	let err = parse("A = \"x\"\nA > C").unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::UnknownRuleInDominance(name) if name == "C"));

	// Duplicate rule.
	let err = parse("A = \"x\"\nA = \"y\"").unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::DuplicateRule(name) if name == "A"));

	// Unterminated string.
	let err = parse("A = \"x").unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::UnterminatedString));

	// Self-dominance.
	let err = parse("A = \"x\"\nA > A").unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::SelfDominance(name) if name == "A"));

	// Every structured error carries a source span within the document.
	let src = "B > C";
	let err = parse(src).unwrap_err();
	assert!(err.span.start <= src.len() && err.span.end <= src.len());
}

#[test]
fn invalid_regex_identifies_the_authored_rule_via_provenance() {
	// The lexer-source frontend parses the declaration syntactically; the invalid
	// regex is rejected by scanner-plan construction. Because the authored rule
	// name is retained as provenance, the diagnostic identifies the authored rule
	// rather than only an opaque snapshot-local rule id.
	let src = "A = /[a-z/";
	let spec = parse(src).expect("declaration syntax parses");
	let err = GlobalScannerPlan::build_default(&spec).unwrap_err();
	match err {
		pyglot::lexer::LexError::RegexParse { provenance, .. } => {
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
	let src = "A = \"x\"\nB = \"x\"";
	let spec = parse(src).expect("sample must parse");
	let err = GlobalScannerPlan::build_default(&spec).unwrap_err();
	match err {
		pyglot::lexer::LexError::Conflict(c) => {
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
	let src = "A = \"a\"\nA > MISSING";
	let err = parse(src).unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::UnknownRuleInDominance(n) if n == "MISSING"));
	let start = src.find("MISSING").expect("MISSING occurs once");
	assert_eq!(err.span, Span { start, end: start + "MISSING".len() });

	// MISSING > A must point at the authored dominant `MISSING`.
	let src = "A = \"a\"\nMISSING > A";
	let err = parse(src).unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::UnknownRuleInDominance(n) if n == "MISSING"));
	let start = src.find("MISSING").expect("MISSING occurs once");
	assert_eq!(err.span, Span { start, end: start + "MISSING".len() });
}

#[test]
fn dominance_forward_reference_remains_valid_and_order_independent() {
	// A dominance relation may reference rules declared later in the file;
	// declaration order is not name-resolution semantics.
	let src = "A > B\nA = \"a\"\nB = \"b\"";
	let spec = parse(src).expect("forward dominance reference must parse");
	assert!(spec.dominates(spec.rules()[0].id, spec.rules()[1].id));
}

#[test]
fn interleaved_source_declarations_lower_by_typed_correspondence() {
	let src = r#"
fragment DIGIT = [0-9]
WORD = "word" -> TOKEN
WORD > NUMBER
fragment LETTER = [A-Za-z]
NUMBER = DIGIT+ -> skip
IDENT = LETTER+ -> TOKEN
"#;
	let spec = parse(src).unwrap();

	let definitions: Vec<&str> = spec.definitions().iter().map(|d| d.name.as_str()).collect();
	assert_eq!(definitions, ["DIGIT", "LETTER"]);
	let rules = spec.rules();
	let provenance: Vec<Option<&str>> = rules.iter().map(|r| r.provenance.as_deref()).collect();
	assert_eq!(provenance, [Some("WORD"), Some("NUMBER"), Some("IDENT")]);
	assert_eq!(rules[0].disposition.name(), Some("TOKEN"));
	assert!(matches!(rules[1].disposition, Disposition::Skip));
	assert_eq!(rules[2].disposition.name(), Some("TOKEN"));
	assert!(spec.dominates(rules[0].id, rules[1].id));
	assert_eq!(spec.dominance().len(), 1);
}

#[test]
fn self_dominance_reports_the_authored_operand() {
	let src = "A = \"a\"\nA > A";
	let err = parse(src).unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::SelfDominance(n) if n == "A"));
	// The self-dominance diagnostic points at the dominant operand occurrence.
	let dominant = src.find("A > A").expect("dominant A precedes >");
	assert_eq!(err.span, Span { start: dominant, end: dominant + 1 });
}

#[test]
fn duplicate_rule_reports_the_second_authored_occurrence() {
	let src = "A = \"a\"\nA = \"b\"";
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
DEC = /[0-9]+/ -> NUM
HEX = /0x[0-9a-fA-F]+/ -> NUM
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
	let src = "PATH = /a\\/b/";
	let spec = parse(src).expect("escaped slash must parse");
	assert_eq!(spec.rules()[0].pattern.to_pattern_string().as_deref(), Some(r"a\/b"));
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	let scanner = GlobalScanner::new("a/b", &plan);
	let token = scanner.peek().expect("literal slash token");
	assert_eq!(token.name(), "PATH");
}

#[test]
fn every_logical_newline_is_rejected_inside_quoted_literals_with_exact_spans() {
	// Rejecting all logical newlines (not just LF/CR) inside quoted literals is
	// a deliberate lexer-source decision matching grammar source: a literal must
	// never cross a declaration boundary. CRLF is one logical newline whose span
	// covers both original bytes.
	let start = "A = \"x".len(); // byte offset of the newline
	for (newline, end) in [
		("\n", 7),
		("\u{000b}", 7),
		("\u{000c}", 7),
		("\r", 7),
		("\u{0085}", 8),
		("\u{2028}", 9),
		("\u{2029}", 9),
		("\r\n", 8),
	] {
		let src = format!("A = \"x{newline}y\"");
		let err = parse(&src).unwrap_err();
		assert_eq!(err.kind, LexerSourceErrorKind::NewlineInString, "{newline:?}");
		assert_eq!(err.span, Span { start, end }, "{newline:?}");
	}
}

#[test]
fn a_raw_regex_swallows_every_logical_terminator_as_token_content() {
	// The deliberate asymmetry with quoted literals above: a literal must not
	// cross a declaration boundary, while a raw regex is opaque — scanned from
	// `/` to an unescaped `/` — so every logical terminator inside it is
	// pattern content, not a declaration boundary. No form ends the token or
	// the line at this front end: the declaration containing the literal is
	// exactly one rule even though its pattern carries terminators and the
	// word `parser` on continuation columns, and the lowered pattern retains
	// the terminators verbatim as opaque regex source (the
	// `Pattern::Regex` interop path, not parsed native structure).
	for term in ["\n", "\u{000B}", "\u{000C}", "\r", "\u{0085}", "\u{2028}", "\u{2029}", "\r\n"] {
		let source = format!("A = /a{term}parser{term}b/\nB = \"x\"\n");
		let spec = parse(&source).unwrap_or_else(|error| panic!("{term:?} must parse: {error:?}"));
		assert_eq!(spec.rules().len(), 2, "{term:?}: the terminator runs stay inside the regex");
		let pattern = format!("a{term}parser{term}b");
		let rule = &spec.rules()[0];
		assert!(matches!(rule.pattern, Pattern::Regex(_)), "{term:?}: the rule stays opaque raw");
		assert_eq!(rule.pattern.to_pattern_string().as_deref(), Some(pattern.as_str()), "{term:?}");
		// The closing `/` ends the token: the declaration after it is the
		// ordinary next rule, not part of the pattern.
		assert_eq!(spec.rules()[1].pattern.to_pattern_string().as_deref(), Some("x"), "{term:?}");
	}
}

#[test]
fn raw_regex_extent_is_owned_by_the_delimiters_not_by_line_terminators() {
	// Escape-parity and extent controls for the raw regex delimiter rule.
	// An escaped slash does not close (pinned by the literal-slash test
	// above); an even backslash run before the closing slash leaves the slash
	// unescaped, so the pattern `a\\` — regex text for a literal backslash —
	// closes at it.
	let spec = parse(r#"A = /a\\/"#).expect("even escape parity closes the regex");
	assert_eq!(spec.rules()[0].pattern.to_pattern_string().as_deref(), Some(r"a\\"));
	// An unclosed delimiter's `UnterminatedRegex` span runs from the opening
	// slash to the end of the source *across* line terminators: the scan is
	// not stopped by a newline, which is exactly why the combined-source
	// section splitter can see a header spelling on a continuation line of a
	// multi-line raw regex (pinned in `syntax::environment`'s tests).
	let source = "A = /a\nb\n";
	let err = parse(source).expect_err("no closing slash exists");
	assert_eq!(err.kind, LexerSourceErrorKind::UnterminatedRegex);
	assert_eq!(err.span, Span { start: source.find('/').unwrap(), end: source.len() });
	let multibyte = "A = /a\u{2028}b";
	let err = parse(multibyte).expect_err("the LS does not close or stop the regex");
	assert_eq!(err.kind, LexerSourceErrorKind::UnterminatedRegex);
	assert_eq!(err.span, Span { start: multibyte.find('/').unwrap(), end: multibyte.len() });
}

#[test]
fn quoted_literal_escapes_decode_to_the_intended_literal_pattern() {
	// A quoted literal's escapes decode to the actual literal characters, which
	// then match those characters in target input.
	let src = "NL = \"\\n\"\nBS = \"\\\\\"\nQT = \"\\\"\"";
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
	let src = "A = \"\\q\"";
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
	let src = "A = \"a\"\nB = \"b\"\nC = \"c\"\nA > B\nB > C";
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
	let plain = "A = \"a\"\nB = /[0-9]+/\nA > B";
	let commented = "# note\nA = \"a\" # note2\nB = /[0-9]+/ # d\nA > B";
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
	let src = "HASH = \"#\"\nHASHY = /foo#bar/";
	let spec = parse(src).unwrap();
	assert_eq!(spec.rules().len(), 2, "markers must not start comments");
	assert_eq!(spec.rules()[0].pattern.to_pattern_string(), Some(regex_escape("#")));
	assert_eq!(spec.rules()[1].pattern.to_pattern_string().as_deref(), Some(r"foo#bar"));
}

#[test]
fn double_slash_remains_an_empty_raw_regex_pattern_not_a_comment() {
	// `//` currently has an existing lexer-source interpretation as an empty raw
	// regex literal. Adopting `#` comments must not silently reinterpret it.
	// The source frontend still produces an empty regex pattern; its validity is
	// deliberately owned by the downstream scanner-plan layer, which rejects it.
	let src = "EMPTY = //";
	let spec = parse(src).expect("frontend parses // as an empty regex pattern");
	assert_eq!(spec.rules().len(), 1);
	assert_eq!(spec.rules()[0].pattern.to_pattern_string().as_deref(), Some(""));
	assert!(GlobalScannerPlan::build_default(&spec).is_err(), "downstream rejects empty regex");
}

#[test]
fn hash_comments_span_and_unicode_content_do_not_corrupt_offsets() {
	// A comment advances over original source bytes; a following token/error
	// keeps its true byte offset even after multibyte comment content.
	let src = "# λλ ☃ explanation\nA = \"a\"";
	let spec = parse(src).unwrap();
	assert_eq!(spec.rules().len(), 1);
	assert_eq!(spec.rules()[0].disposition.name(), Some("A"));
	assert_eq!(spec.rules()[0].pattern.to_pattern_string(), Some(regex_escape("a")));
}

#[test]
fn hash_comments_terminate_at_unicode_newlines_and_at_eof() {
	// The comment body ends before any Unicode newline (or at EOF without a
	// newline); the following declaration is recognized in every case.
	for nl in ["\u{000A}", "\u{000B}", "\u{000C}", "\u{000D}", "\u{0085}", "\u{2028}", "\u{2029}"] {
		let src = format!("# c{nl}A = \"a\"");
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
	// CRLF is one logical newline after the comment.
	let src = "# c\r\nA = \"a\"";
	assert_eq!(parse(src).unwrap().rules().len(), 1);
	// Comment at EOF without a trailing newline.
	assert_eq!(parse("A = \"a\" # trailing").unwrap().rules().len(), 1);
}

/// Escapes a literal for the scanner's regex frontend, to compare a literal
/// pattern against its escaped form.
fn regex_escape(s: &str) -> String {
	use pyglot::lexer::Pattern;
	Pattern::Literal(s.to_string()).to_pattern_string().expect("a literal has a regex rendering")
}

#[test]
fn native_fragments_and_expressions_lower_and_scan_end_to_end() {
	// Reusable fragments (never scanner competitors) composed into rules via
	// references, classes, and postfix; several constructs in one authored unit.
	let src = r#"
fragment DIGIT = [0-9]
fragment LETTER = [A-Za-z]
fragment ALNUM = LETTER | DIGIT | "_"

NUMBER = DIGIT DIGIT* -> NUM
IDENT = LETTER ALNUM* -> ID
WS = [" " \t \r \n]+ -> skip
"#;
	let spec = parse(src).expect("authored native lexer source must parse");
	// Fragments are reusable definitions, not scanner rules and not competitors.
	assert_eq!(spec.definitions().len(), 3);
	assert_eq!(spec.rules().len(), 3);

	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	assert_eq!(tokenize(&plan, "42"), vec![("NUM".to_string(), 0, 2)]);
	assert_eq!(tokenize(&plan, "abc_1"), vec![("ID".to_string(), 0, 5)]);
	assert_eq!(tokenize(&plan, "x"), vec![("ID".to_string(), 0, 1)]);
	assert_eq!(tokenize(&plan, "7 7"), vec![("NUM".to_string(), 0, 1), ("NUM".to_string(), 2, 3)]);
}

#[test]
fn fragments_are_not_scanner_competitors_or_backend_patterns() {
	// A fragment is referenced by a rule and must not itself become a competing
	// scanner rule / backend pattern.
	let src = "fragment DIGIT = [0-9]\nNUMBER = DIGIT+\nHEX = \"0x\" [0-9a-fA-F]+ -> NUM\nWS = [\" \"]+ -> skip";
	let spec = parse(src).unwrap();
	assert_eq!(spec.definitions().len(), 1);
	assert_eq!(spec.rules().len(), 3);
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	// `fragment DIGIT` contributes no rule/pattern; NUMBER resolves through it.
	assert_eq!(tokenize(&plan, "42"), vec![("NUMBER".to_string(), 0, 2)]);
	assert_eq!(tokenize(&plan, "0x1f"), vec![("NUM".to_string(), 0, 4)]);
}

#[test]
fn native_expression_precedence_and_grouping() {
	let src = r#"
fragment A = "a" | "b"*
fragment B = ("a" | "b")*
fragment C = "x" "y"?
fragment D = "a" "b"+
fragment E = ("a" "b")+
"#;
	let spec = parse(src).unwrap();
	let defs = &spec.definitions();
	assert_eq!(defs.len(), 5);

	// postfix binds tighter than alternation: "a" | "b"*
	match &defs[0].expression {
		RegularExpression::Alternation(parts) => {
			assert!(matches!(&parts[0], RegularExpression::Literal(l) if l == "a"));
			assert!(matches!(&parts[1], RegularExpression::ZeroOrMore(_)));
		}
		other => panic!("expected alternation, got {other:?}"),
	}
	// grouping: ("a" | "b")*
	match &defs[1].expression {
		RegularExpression::ZeroOrMore(inner) => {
			assert!(matches!(**inner, RegularExpression::Alternation(_)));
		}
		other => panic!("expected zero-or-more, got {other:?}"),
	}
	// sequence binds tighter than alternation; postfix binds to the atom.
	match &defs[2].expression {
		RegularExpression::Sequence(parts) => {
			assert_eq!(parts.len(), 2);
			assert!(matches!(&parts[0], RegularExpression::Literal(l) if l == "x"));
			assert!(matches!(&parts[1], RegularExpression::Optional(_)));
		}
		other => panic!("expected sequence, got {other:?}"),
	}
	// "a" "b"+ => a followed by b+ (postfix binds to the atom, not the sequence)
	match &defs[3].expression {
		RegularExpression::Sequence(parts) => {
			assert_eq!(parts.len(), 2);
			assert!(matches!(&parts[0], RegularExpression::Literal(l) if l == "a"));
			assert!(matches!(&parts[1], RegularExpression::OneOrMore(_)));
		}
		other => panic!("expected sequence, got {other:?}"),
	}
	// ("a" "b")+ => the whole group repeated
	assert!(matches!(&defs[4].expression, RegularExpression::OneOrMore(_)));
}

#[test]
fn chained_postfix_is_a_source_error() {
	for src in ["fragment A = \"a\"*?", "fragment B = [0-9]?*", "A = \"a\"++"] {
		let err = parse(src).unwrap_err();
		assert!(matches!(err.kind, LexerSourceErrorKind::ChainedPostfix), "{src:?}: {err:?}");
	}
}

#[test]
fn class_whitespace_separates_elements_and_literal_space_is_explicit() {
	// Whitespace separates class elements, so a bare U+0020 is a separator, not
	// a member; a literal space must be written as a quoted scalar `" "`. This
	// pins the policy that a playground migration accidentally lost (it wrote
	// `[ \t\r\n]` and dropped the space), so a regression here is caught at the
	// frontend rather than only by the external consumer.

	// 1) `[" " \t \r \n]+` skips a literal space (and tab/CR/LF) as a skip rule.
	let spec = parse("WS = [\" \" \\t \\r \\n]+ -> skip\nX = \"x\"").unwrap();
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	assert_eq!(tokenize(&plan, " x "), vec![("X".to_string(), 1, 2)]);
	assert_eq!(tokenize(&plan, "\t\r\nx"), vec![("X".to_string(), 3, 4)]);

	// 2) `[ \t\r\n]` (a bare leading space) does NOT include the space: tab/CR/LF
	// are members, but a literal space is a separator and so is not skipped.
	let spec = parse("WS = [ \\t\\r\\n]+ -> skip\nX = \"x\"").unwrap();
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	assert_eq!(tokenize(&plan, "\tx"), vec![("X".to_string(), 1, 2)]);
	assert_eq!(tokenize(&plan, " x"), Vec::<(String, usize, usize)>::new());

	// 3) `[a b]` = {a, b}: the bare space is a separator, not a member, so `a b`
	// tokenizes the leading `a` and stops at the space (the `b` is not reached).
	let spec = parse("C = [a b]+ -> C").unwrap();
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	assert_eq!(tokenize(&plan, "ab"), vec![("C".to_string(), 0, 2)]);
	assert_eq!(tokenize(&plan, "a b"), vec![("C".to_string(), 0, 1)]);
}

#[test]
fn optional_suffix_binds_to_the_immediately_preceding_atom() {
	// regex `tests?` is "test" followed by optional "s". Its native equivalent is
	// `"test" "s"?` (the `?` binds to the trailing "s" atom), which is NOT the
	// same as `" tests"?` (making the whole two-character literal optional). This
	// pins the distinction discovered while migrating the playground's RUNNING
	// rule (`/running [0-9]+ tests?/`).
	let src = "fragment A = \"test\" \"s\"?\nfragment B = \" tests\"?\nX = \"x\"";
	let spec = parse(src).unwrap();
	let defs = &spec.definitions();
	match &defs[0].expression {
		RegularExpression::Sequence(parts) => {
			assert_eq!(parts.len(), 2);
			assert!(matches!(&parts[0], RegularExpression::Literal(l) if l == "test"));
			assert!(matches!(&parts[1], RegularExpression::Optional(_)));
		}
		other => panic!("expected sequence of literal + optional, got {other:?}"),
	}
	match &defs[1].expression {
		RegularExpression::Optional(inner) => {
			assert!(matches!(&**inner, RegularExpression::Literal(l) if l == " tests"));
		}
		other => panic!("expected optional whole literal, got {other:?}"),
	}
}

#[test]
fn authored_native_expression_matches_equivalent_raw_regex() {
	// Independent oracle: the authored NATIVE expression path must produce the
	// same consuming languages as an equivalent authored RAW-regex path, over
	// the same target inputs. The raw-regex rules go through a token/pattern
	// path that is independent of the native expression parsing and lowering, so
	// agreement is evidence that the native syntax (classes, references,
	// precedence, postfix) lowers to the intended regular languages.
	let native = r#"
fragment DIGIT = [0-9]
fragment LETTER = [A-Za-z]
fragment ALNUM = LETTER | DIGIT | "_"
ID = LETTER ALNUM* -> ID
NUM = DIGIT+ -> NUM
HEX = "0x" [0-9a-fA-F]+ -> HEX
WS = [" " \t \r \n]+ -> skip
"#;
	let raw = r#"
ID = /[A-Za-z][A-Za-z0-9_]*/ -> ID
NUM = /[0-9]+/ -> NUM
HEX = /0x[0-9a-fA-F]+/ -> HEX
WS = /[ \t\r\n]+/ -> skip
"#;
	let plan_native = GlobalScannerPlan::build_default(&parse(native).unwrap()).unwrap();
	let plan_raw = GlobalScannerPlan::build_default(&parse(raw).unwrap()).unwrap();
	for input in ["abc_1", "42", "0x1f", "x", "a1 b2", "42 0x2a", "test"] {
		assert_eq!(
			tokenize(&plan_native, input),
			tokenize(&plan_raw, input),
			"native vs raw mismatch for {input:?}"
		);
	}
}

#[test]
fn references_are_exact_case_sensitive_and_forward() {
	// Forward and nested references, case-sensitive names, across namespace.
	let src = r#"
fragment IDENT = LETTER (LETTER | DIGIT | "_")*
fragment LETTER = [A-Za-z]
fragment DIGIT = [0-9]
IDENT = IDENT
"#;
	let spec = parse(src).unwrap();
	// "IDENT" is both a fragment (referenced) and a rule; namespaces are typed
	// and separate, so equal spellings coexist.
	assert_eq!(spec.definitions().len(), 3);
	assert_eq!(spec.rules().len(), 1);
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	assert_eq!(tokenize(&plan, "a1_"), vec![("IDENT".to_string(), 0, 3)]);
}

#[test]
fn unknown_fragment_reference_is_a_semantic_error_named_by_rule_provenance() {
	let src = "N = MISSING+ -> NUM";
	let spec = parse(src).unwrap();
	let err = GlobalScannerPlan::build_default(&spec).unwrap_err();
	match err {
		LexError::UnknownDefinition { name, owner, .. } => {
			assert_eq!(name, "MISSING");
			match owner {
				ExpressionOwner::Rule(_, Some(prov)) => assert_eq!(prov, "N"),
				other => panic!("expected rule owner with provenance, got {other:?}"),
			}
		}
		other => panic!("expected unknown definition, got {other:?}"),
	}
}

#[test]
fn reversed_class_range_diagnostic_names_the_authored_fragment() {
	let src = "fragment BAD = [z-a]\nOK = [0-9]";
	let spec = parse(src).unwrap();
	let err = GlobalScannerPlan::build_default(&spec).unwrap_err();
	match err {
		LexError::InvalidCharacterRange { owner, start, end, .. } => {
			assert_eq!((start, end), ('z', 'a'));
			match owner {
				ExpressionOwner::Definition(_, name) => assert_eq!(name, "BAD"),
				other => panic!("expected definition owner naming the fragment, got {other:?}"),
			}
		}
		other => panic!("expected invalid range, got {other:?}"),
	}
}

#[test]
fn native_classes_cover_quoted_scalars_ranges_and_unicode() {
	let src = r#"
fragment OP = ["+" "-" "*" "/"]
fragment WS = [" " \t \r \n]
fragment GRK = [α-ω]
OP = OP+
WS = WS+ -> skip
GRK = GRK+
"#;
	let spec = parse(src).unwrap();
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	assert_eq!(tokenize(&plan, "+-*/"), vec![("OP".to_string(), 0, 4)]);
	assert_eq!(tokenize(&plan, "αω"), vec![("GRK".to_string(), 0, 4)]);
}

#[test]
fn native_classes_accept_escaped_range_endpoints() {
	let spec = parse(r"CONTROL = [\t-\r]+").unwrap();
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	assert_eq!(tokenize(&plan, "\t\n\r"), vec![("CONTROL".to_string(), 0, 3)]);
}

#[test]
fn empty_native_class_lowers_to_the_semantic_empty_language() {
	let spec = parse("fragment NEVER = []\nEMPTY = NEVER").unwrap();
	assert!(matches!(
		&spec.definitions()[0].expression,
		RegularExpression::CharacterClass(ranges) if ranges.is_empty()
	));
	assert!(matches!(GlobalScannerPlan::build_default(&spec), Err(LexError::EmptyLanguage(_))));
}

#[test]
fn negated_native_class_preserves_the_authored_spelling() {
	// Source fidelity: `[^\n]` keeps `negated` at the source-facing phase and
	// lowers to a first-class NegatedCharacterClass, not a precomputed positive
	// complement (range arithmetic lives in the semantic model).
	let spec = parse("NOTNL = [^\\n]+\nX = \"x\"\nX > NOTNL").unwrap();
	// `[^\n]+` lowers to OneOrMore over a first-class NegatedCharacterClass; the
	// semantic model retains the negation rather than a precomputed complement.
	assert!(matches!(
		&spec.rules()[0].pattern,
		pyglot::lexer::Pattern::Regular(RegularExpression::OneOrMore(inner))
			if matches!(**inner, RegularExpression::NegatedCharacterClass(_))
	));
}

#[test]
fn negated_native_class_matches_equivalent_raw_regex() {
	// Independent oracle: authored NATIVE `[^\n]` must behave like the equivalent
	// authored RAW regex `[^\n]` over the same inputs.
	let native = "NOTNL = [^\\n]+\nX = \"x\"\nX > NOTNL";
	let raw = "NOTNL = /[^\\n]+/\nX = \"x\"\nX > NOTNL";
	let plan_native = GlobalScannerPlan::build_default(&parse(native).unwrap()).unwrap();
	let plan_raw = GlobalScannerPlan::build_default(&parse(raw).unwrap()).unwrap();
	for input in ["hello", "a b", "αβ", "x", "ab\ncd", "line"] {
		assert_eq!(
			tokenize(&plan_native, input),
			tokenize(&plan_raw, input),
			"native vs raw negated-class mismatch for {input:?}"
		);
	}
}

#[test]
fn native_expression_newline_continuation_follows_structure() {
	let src = "N = [0-9]\n    [0-9]\n    | \"x\"";
	let spec = parse(src).unwrap();
	// [0-9][0-9] | "x" (sequence continuation, then leading |)
	let rule = &spec.rules()[0];
	match &rule.pattern {
		pyglot::lexer::Pattern::Regular(expr) => match expr {
			RegularExpression::Alternation(parts) => {
				assert_eq!(parts.len(), 2);
				assert!(matches!(&parts[0], RegularExpression::Sequence(_)));
				assert!(matches!(&parts[1], RegularExpression::Literal(l) if l == "x"));
			}
			other => panic!("expected alternation, got {other:?}"),
		},
		other => panic!("expected native regular pattern, got {other:?}"),
	}
}

#[test]
fn hard_semicolon_separates_native_declarations_on_one_line() {
	let src = "A = \"a\"; fragment B = [0-9]; C = B+ -> C";
	let spec = parse(src).unwrap();
	assert_eq!(spec.rules().len(), 2);
	assert_eq!(spec.definitions().len(), 1);
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	assert_eq!(tokenize(&plan, "1"), vec![("C".to_string(), 0, 1)]);
}

#[test]
fn several_native_rules_may_emit_one_terminal() {
	let src = r#"
DEC = [0-9]+ -> NUM
HEX = "0x" [0-9a-fA-F]+ -> NUM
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
fn raw_regex_and_native_expression_coexist_in_one_spec() {
	let src = r#"
fragment DIGIT = [0-9]
RAW = /[a-z]+/
NATIVE = DIGIT+
"#;
	let spec = parse(src).unwrap();
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	assert_eq!(tokenize(&plan, "abc"), vec![("RAW".to_string(), 0, 3)]);
	assert_eq!(tokenize(&plan, "12"), vec![("NATIVE".to_string(), 0, 2)]);
}

#[test]
fn raw_regex_combined_with_native_atoms_is_a_source_error() {
	for src in [
		"A = /a/ \"b\"",
		"A = /a/ | \"b\"",
		"A = /a/*",
		"A = \"a\" /b/",
		"A = \"a\" | /b/",
		"A = (/a/)",
		"fragment F = /a/",
		"fragment F = \"a\" /b/",
		"fragment F = (\"a\" | /b/)",
	] {
		let err = parse(src).unwrap_err();
		assert!(matches!(err.kind, LexerSourceErrorKind::RawRegexInExpression), "{src:?}: {err:?}");
	}

	let src = "A = \"a\" | /b/";
	let err = parse(src).unwrap_err();
	let start = src.find("/b/").unwrap();
	assert_eq!(err.span, Span { start, end: start + 3 });
}

#[test]
fn fragment_and_rule_may_share_a_name_without_conflation() {
	// One textual spelling `NUM` simultaneously denotes a fragment (resolved by
	// the expression reference in the NUM rule's RHS), a scanner rule (the
	// dominance operand in `NUM > OTHER`), and a separately chosen emitted
	// parser terminal (NUMBER). The three namespaces are typed and distinct.
	let src = "fragment NUM = [0-9]\nNUM = NUM+ -> NUMBER\nOTHER = [a-z]+\nNUM > OTHER";
	let spec = parse(src).unwrap();
	assert_eq!(spec.definitions().len(), 1);
	assert_eq!(spec.rules().len(), 2);
	assert!(
		spec.dominates(spec.rules()[0].id, spec.rules()[1].id),
		"dominance resolves to the rule NUM"
	);
	assert_eq!(spec.rules()[0].disposition.name(), Some("NUMBER"), "terminal identity is distinct");
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	assert_eq!(tokenize(&plan, "12"), vec![("NUMBER".to_string(), 0, 2)]);
}

#[test]
fn expression_references_resolve_only_in_the_fragment_namespace() {
	// A reference in a native expression resolves only in the fragment
	// namespace: a scanner-rule name is NOT a fragment, so referencing it from
	// another rule's expression is an unknown-fragment error, not a fallback to
	// the rule namespace.
	let src = "A = [0-9]\nB = A -> B";
	let spec = parse(src).unwrap();
	let err = GlobalScannerPlan::build_default(&spec).unwrap_err();
	match err {
		LexError::UnknownDefinition { name, .. } => assert_eq!(name, "A"),
		other => panic!("expected unknown fragment, got {other:?}"),
	}
}

#[test]
fn dominance_operands_resolve_only_in_the_rule_namespace() {
	// A dominance operand resolves only in the rule namespace: a fragment name
	// (declared, but not a scanner rule) is rejected as an unknown rule, keeping
	// fragments out of scanner arbitration.
	let src = "fragment F = [0-9]\nA = [a-z]\nA > F";
	let err = parse(src).unwrap_err();
	assert!(matches!(err.kind, LexerSourceErrorKind::UnknownRuleInDominance(n) if n == "F"));
}

#[test]
fn bare_and_grouped_literals_converge_to_one_semantic_literal_pattern() {
	// Grouping is source-only structure: the source snapshot distinguishes
	// `"a"` (a bare Literal occurrence) from `("a")` (a Group occurrence), but
	// semantic lowering quotients both to the same exact literal language and
	// the same `Pattern::Literal` specialization. A source-only distinction may
	// be erased at the lowering boundary because the semantic layer does not
	// observe grouping — not because the languages happen to be equal.
	let bare = parse("A = \"a\"").unwrap();
	let grouped = parse("A = (\"a\")").unwrap();
	assert!(matches!(bare.rules()[0].pattern, pyglot::lexer::Pattern::Literal(_)));
	assert!(matches!(grouped.rules()[0].pattern, pyglot::lexer::Pattern::Literal(_)));
	assert_eq!(
		bare.rules()[0].pattern.to_pattern_string(),
		grouped.rules()[0].pattern.to_pattern_string()
	);

	// A grouped non-literal stays a native Regular expression.
	let compound = parse("A = (\"a\" | \"b\")").unwrap();
	assert!(matches!(compound.rules()[0].pattern, pyglot::lexer::Pattern::Regular(_)));
}

#[test]
fn malformed_native_class_reports_a_source_span() {
	for (src, kind) in [
		("A = [0-9", LexerSourceErrorKind::UnterminatedClass),
		("A = [a-]", LexerSourceErrorKind::InvalidClass('-')),
		("A = [\"\"]", LexerSourceErrorKind::ClassScalarNotSingle),
		("A = [\"ab\"]", LexerSourceErrorKind::ClassScalarNotSingle),
		("A = [0-9\n1]", LexerSourceErrorKind::NewlineInClass),
	] {
		let err = parse(src).unwrap_err();
		assert!(std::mem::discriminant(&err.kind) == std::mem::discriminant(&kind), "{src:?}: {err:?}");
	}
}

#[test]
fn an_unclosed_quoted_class_element_is_reported_at_its_quote() {
	// A class element left open swallows the rest of the line, and a class cannot cross
	// a line end, so the two candidate complaints are the newline and the missing
	// closing quote. The honest primary is the quote: it is what the author has to
	// write, and reporting the line terminator sends them hunting for a stray line
	// ending in a rule they typed on one line. The class opening travels with the
	// refusal so a renderer can name both places at once.
	let unclosed = concat!(r##"T = [^" \\] -> T"##, "\n");
	let err = parse(unclosed).unwrap_err();
	let quote = unclosed.find('"').unwrap();
	let class = unclosed.find('[').unwrap();
	assert_eq!(
		err.kind,
		LexerSourceErrorKind::UnterminatedClassQuote { class: Span { start: class, end: class + 1 } },
		"the unclosed element names its quote and its class: {err:?}"
	);
	assert_eq!(err.span, Span { start: quote, end: quote + 1 }, "the opening quote is the fix site");

	let at_eof = "T = [\"ab";
	let err = parse(at_eof).unwrap_err();
	assert!(
		matches!(err.kind, LexerSourceErrorKind::UnterminatedClassQuote { .. }),
		"end of input inside a quoted element is the same missing quote: {err:?}"
	);

	// A genuine raw newline between closed elements keeps its own diagnostic, and a
	// quoted element that is closed on the line is unaffected.
	let newline = "A = [0-9\n1]";
	let err = parse(newline).unwrap_err();
	assert_eq!(err.kind, LexerSourceErrorKind::NewlineInClass);
	assert_eq!(
		err.span,
		Span { start: newline.find('\n').unwrap(), end: newline.find('\n').unwrap() + 1 }
	);
	let quote_member = parse(r#"T = ["\""] -> T"#);
	assert!(
		quote_member.is_ok(),
		"a literal double quote member is backslash-escaped, not written bare"
	);
}

#[test]
fn escaped_crlf_in_a_native_class_reports_the_complete_logical_newline_span() {
	let src = "A = [a\\\r\n]";
	let err = parse(src).unwrap_err();
	let start = src.find('\r').unwrap();
	assert_eq!(err.kind, LexerSourceErrorKind::NewlineInClass);
	assert_eq!(err.span, Span { start, end: start + 2 });
}
