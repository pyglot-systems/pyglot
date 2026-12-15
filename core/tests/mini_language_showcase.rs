//! Executed evidence for the concise combined-language showcase.
//!
//! One mini language written in the concise authoring forms the language
//! actually supports today — literal groups, group-to-rule dominance, a native
//! fragment, an explicit skip disposition and authored parser roles — compiled
//! through the ordinary one-call route and then reused for recognition,
//! diagnosis and role projection. This is the executable owner of the example
//! that the README, the tutorial and the figure inventory describe: the point of
//! the file is that the documented showcase *runs*, so a prose drift away from
//! the supported syntax fails a test instead of shipping.
//!
//! What each test pins, and why it discriminates:
//!
//! * the one-call build accepts the reference program and reuses one scanner
//!   plan for every input;
//! * a reserved word wins over an identifier at equal match length because the
//!   authored dominance declaration says so, never because of declaration order,
//!   and the same rule set without that declaration is refused at build time
//!   rather than resolved arbitrarily;
//! * a longer identifier candidate still wins on length, so dominance is a tie
//!   breaker and not a keyword predicate — `letx` is one `NAME`;
//! * skip consumes its match and contributes no token identity and no span;
//! * a rejection names its kind, its byte span and the expectation the failing
//!   coordinate actually admits;
//! * the authored roles projected through the *same* plan distinguish a
//!   non-taken declared field from a name that owner never declared.
//!
//! It also executes the README's first program, so the five-minute route and its
//! recorded `EarlyEof` report cannot drift from the product either.
//!
//! The role syntax in this source is the supported one: `@name` prefixes exactly
//! one reference, sits before the reference it labels, and a role name stays
//! unique within its owning rule. An `@` label cannot be attached to a whole
//! alternative or group, so `Statement` labels its two value positions in the
//! first alternative and its one name position in the second rather than labeling
//! the alternatives themselves.

use pyglot::lexer::{GlobalScanner, LexError};
use pyglot::parser::{ParseFailureKind, RuntimeLookahead};
use pyglot::pilot::token::{TargetSpan, TerminalSymbol};
use pyglot::pilot::types::{NoTokenCause, TokenSource};
use pyglot::structural::{FieldOutcome, StructuralDocument, StructuralPlan};
use pyglot::syntax::environment::{BuildOptions, TextLanguage, TextLanguageBuildError};

/// The showcase source, assembled line by line.
///
/// Section headers must sit at column 0 of the source itself, so the source is
/// joined here rather than written as one indented Rust string literal.
const SHOWCASE_LINES: &[&str] = &[
	"lexer",
	"group Reserved \"let\" \"return\"",
	"group Punctuation \"=\" \";\"",
	"fragment DIGIT = [0-9]",
	"NAME = [A-Za-z_] [A-Za-z_0-9]*",
	"NUMBER = DIGIT+",
	"WS = [\\x20\\t\\r\\n]+ -> skip",
	"Reserved > NAME",
	"parser",
	"axiom Program",
	"Program = Statement*",
	"Statement = \"let\" @name NAME \"=\" @value NUMBER \";\" | \"return\" @result NAME \";\"",
];

/// The same language with the dominance declaration removed.
/// The README's first program and the first-scanner tutorial's language: two
/// decimal number tokens separated by skipped spaces, nothing else.
const FIVE_MINUTE_SOURCE: &str =
	"lexer\nNUMBER = [0-9]+\nWS = [\" \"]+ -> skip\nparser\naxiom Pair\nPair = NUMBER NUMBER\n";

const SHOWCASE_WITHOUT_DOMINANCE: &[&str] = &[
	"lexer",
	"group Reserved \"let\" \"return\"",
	"group Punctuation \"=\" \";\"",
	"fragment DIGIT = [0-9]",
	"NAME = [A-Za-z_] [A-Za-z_0-9]*",
	"NUMBER = DIGIT+",
	"WS = [\\x20\\t\\r\\n]+ -> skip",
	"parser",
	"axiom Program",
	"Program = Statement*",
	"Statement = \"let\" @name NAME \"=\" @value NUMBER \";\" | \"return\" @result NAME \";\"",
];

fn source_of(lines: &[&str]) -> String {
	let mut out = String::new();
	for line in lines {
		out.push_str(line);
		out.push('\n');
	}
	out
}

/// The showcase compiled with authored roles, the ordinary route for a host that
/// wants text in and evidence out.
fn showcase() -> TextLanguage {
	TextLanguage::build_with(
		&source_of(SHOWCASE_LINES),
		BuildOptions { authored_roles: true, diagnostics: false },
	)
	.expect("the concise showcase source compiles")
}

/// Scans `input` with the showcase's own scanner plan, reporting each emitted
/// token as its terminal identity plus its exact lexeme. Skipped matches are
/// absent by construction, so their absence in the result is the assertion.
fn scan(language: &TextLanguage, input: &str) -> Vec<(TerminalSymbol, String)> {
	let mut scanner = GlobalScanner::new(input, language.scanner_plan());
	let mut observed = Vec::new();
	while let Some(terminal) = scanner.peek() {
		observed.push((terminal, scanner.current_lexeme().unwrap_or_default().to_string()));
		scanner.bump();
	}
	observed
}

#[test]
fn one_call_build_recognizes_the_reference_program() {
	let language = showcase();
	assert!(language.parser().authored_roles().is_some(), "roles were requested");
	// One build, two inputs: `recognize` constructs only a scanner per input.
	assert!(language.recognize("let x = 42; return x;").is_ok());
	assert!(language.recognize("let a = 1;\n\tlet b = 2;\n\treturn a;").is_ok());
	assert!(language.recognize("").is_ok(), "Program is a repetition, so empty input is a program");
}

#[test]
fn reserved_word_beats_identifier_only_at_equal_length() {
	let language = showcase();
	// `let` and `NAME` both match three bytes here: maximal munch cannot decide,
	// and the authored `Reserved > NAME` edge does.
	assert_eq!(scan(&language, "let"), vec![(TerminalSymbol::terminal("let"), "let".to_string())]);
	// `letx` is four bytes for NAME and three for the literal, so length decides
	// and dominance is never consulted: a literal terminal is an identity, not a
	// predicate over an identifier's payload.
	assert_eq!(scan(&language, "letx"), vec![(TerminalSymbol::terminal("NAME"), "letx".to_string())]);
	// Both facts together in one stream: the keyword and the identifier that
	// merely starts with it are different tokens.
	assert_eq!(
		scan(&language, "let letx;"),
		vec![
			(TerminalSymbol::terminal("let"), "let".to_string()),
			(TerminalSymbol::terminal("NAME"), "letx".to_string()),
			(TerminalSymbol::terminal(";"), ";".to_string()),
		]
	);
}

#[test]
fn unresolved_competition_is_refused_at_build_not_resolved_by_declaration_order() {
	// Without the dominance edge the two rules match `let` at equal length and the
	// scanner boundary refuses the plan instead of preferring whichever rule was
	// declared first — which is also the proof that the group members really are
	// ordinary rules in one rule namespace.
	let refusal = TextLanguage::build(&source_of(SHOWCASE_WITHOUT_DOMINANCE))
		.expect_err("equal-length competition cannot build a scanner");
	let TextLanguageBuildError::ScannerGeneration(reason) = refusal else {
		panic!("expected the scanner-generation refusal, got {refusal:?}");
	};
	assert!(matches!(reason, LexError::Conflict { .. }), "conflict is the named cause: {reason:?}");
}

#[test]
fn skip_contributes_no_token_and_no_span() {
	let language = showcase();
	// Layout between the tokens of one statement, including a tab and both
	// terminator kinds: none of it reaches the token stream.
	let observed = scan(&language, "let\tx =\r\n42 ;");
	assert_eq!(
		observed,
		vec![
			(TerminalSymbol::terminal("let"), "let".to_string()),
			(TerminalSymbol::terminal("NAME"), "x".to_string()),
			(TerminalSymbol::terminal("="), "=".to_string()),
			(TerminalSymbol::terminal("NUMBER"), "42".to_string()),
			(TerminalSymbol::terminal(";"), ";".to_string()),
		]
	);
}

#[test]
fn missing_value_is_rejected_at_the_offending_token_with_its_expectation() {
	let language = showcase();
	let failure =
		language.recognize("let x = ;").expect_err("a statement without its number is not a program");
	assert_eq!(failure.kind, ParseFailureKind::UnexpectedToken);
	// UTF-8 byte offsets, half-open: the `;` at offset 8, not a character count.
	let span = failure.span.expect("an offending token exists to point at");
	assert_eq!((span.start, span.end), (8, 9));
	// The name-only view and the complete typed view agree on this coordinate,
	// which admits a NUMBER and nothing else.
	assert_eq!(failure.expected, ["NUMBER"]);
	assert_eq!(failure.expected_atoms, [RuntimeLookahead::Terminal("NUMBER".to_string())]);
}

#[test]
fn role_projection_names_fields_through_the_same_plan() {
	let language = showcase();
	let structural = StructuralPlan::new(language.parser());
	let document =
		StructuralDocument::parse(&structural, language.scanner_plan(), "let x = 42; return x;")
			.expect("the accepted program projects a tree");
	let statements: Vec<_> = document.root_node().children().collect();
	assert_eq!(
		statements.iter().map(|node| node.kind()).collect::<Vec<_>>(),
		["Statement", "Statement"]
	);
	let FieldOutcome::Present(name) = statements[0].field("name") else { panic!("name present") };
	let FieldOutcome::Present(value) = statements[0].field("value") else { panic!("value present") };
	assert_eq!(name.text(), Some("x"));
	assert_eq!(value.text(), Some("42"));
	// The first alternative never takes the `result` position, yet the author did
	// declare it for this owner: absence is a fact about this document.
	assert_eq!(statements[0].field("result"), FieldOutcome::Absent);
	let FieldOutcome::Present(result) = statements[1].field("result") else {
		panic!("result present");
	};
	assert_eq!(result.text(), Some("x"));
	assert_eq!(statements[1].field("name"), FieldOutcome::Absent);
	// A name this owner never declared stays distinguishable from both.
	assert_eq!(statements[0].field("never_authored"), FieldOutcome::Unavailable);
}

#[test]
fn counted_repetition_bounds_the_fragment_run_without_backtracking() {
	// The counted form of the same concise authoring: `{m,n}` bounds a fragment
	// reference, and the scanner decides tokens before the parser is consulted, so
	// a maximal match that strands an unusable remainder is a rejection rather
	// than a cue to re-tokenize shorter.
	let source = source_of(&[
		"lexer",
		"fragment DIGIT = [0-9]",
		"NUM = DIGIT{2,4}",
		"WS = [\\x20]+ -> skip",
		"parser",
		"axiom Program",
		"Program = NUM+",
	]);
	let language = TextLanguage::build(&source).expect("counted repetition compiles");
	assert!(language.recognize("12").is_ok());
	assert!(language.recognize("12 345 6789").is_ok(), "each run is bounded independently");
	assert!(
		language.recognize("1").is_err(),
		"a one-digit run is below the authored lower bound and nothing else can match it"
	);
	// The scanner takes the longest admissible run, then stops at the stranded digit:
	// `peek` yields no token there and the typed cause says *why* — a position no rule
	// can start at, which is not the same answer as the end of the input.
	let mut scanner = GlobalScanner::new("12345", language.scanner_plan());
	assert_eq!(
		scanner.peek().map(|terminal| (terminal, scanner.current_lexeme().unwrap_or_default())),
		Some((TerminalSymbol::terminal("NUM"), "1234"))
	);
	scanner.bump();
	assert_eq!(scanner.peek(), None);
	assert_eq!(
		scanner.no_token_cause(),
		NoTokenCause::LexicalFailure { span: Some(TargetSpan::new(4, 5)) }
	);
	let failure = language
		.recognize("12345")
		.expect_err("the stranded digit is not rescued by re-scanning the prefix shorter");
	assert_eq!(failure.kind, ParseFailureKind::LexicalFailure);
}

#[test]
fn the_documented_five_minute_program_builds_recognizes_and_reports_early_eof() {
	// The README's first program and the first-scanner tutorial's source, executed:
	// one combined file section pair, one call, recognition membership, and a
	// rejection that names its layer, its row and its byte position.
	let language = TextLanguage::build(FIVE_MINUTE_SOURCE)
		.expect("the documented source compiles and its scanner validates");
	assert!(language.recognize("12 34").is_ok());
	assert!(language.recognize("7 89").is_ok(), "recognition is membership, not a fixed input");

	let early = language.recognize("12").expect_err("a lone number is not a pair");
	assert_eq!(early.kind, ParseFailureKind::EarlyEof);
	assert_eq!(early.expected, vec!["NUMBER".to_string()], "the row still requires a NUMBER");
	assert_eq!(early.span, Some(TargetSpan::point(2)), "the report points at end of input");

	let lexical = language.recognize("12 x").expect_err("no rule covers `x`");
	assert_eq!(lexical.kind, ParseFailureKind::LexicalFailure);
	assert_eq!(lexical.span, Some(TargetSpan::new(3, 4)), "the offending scalar's byte range");
	assert!(lexical.expected.is_empty(), "no token exists there, so nothing was expected");
}
