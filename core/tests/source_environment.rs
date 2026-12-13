//! Combined source environment evidence: `lexer`/`parser` sections in one
//! `.pyglot` source, with linkage solved once against the resolved visible
//! terminal environment.
//!
//! This integration test is a separate crate from `pyglot`, so it uses only
//! public API. It pins the combined-source discriminators: a quoted literal
//! names a terminal identity and finds a producer only through emission or
//! declaration (a text match is not a producer); two rules emitting one
//! terminal stay distinct rules behind one shared identity; linkage and
//! resolution diagnostics report original combined-source coordinates; a
//! parser-only combined source keeps literals external; and the separate-unit
//! and combined projections agree by canonical grammar bytes and identical
//! scanning behavior.

use pyglot::grammar_source::GrammarSourceErrorKind;
use pyglot::lex::{Disposition, GlobalScanner, GlobalScannerPlan, LexError, LexicalSpec};
use pyglot::lexer_source::{LexerSourceErrorKind, parse as parse_lexical_unit};
use pyglot::parser::{ParseFailureKind, ParserPlan};
use pyglot::pilot::token::TerminalSymbol;
use pyglot::pilot::types::TokenSource;
use pyglot::source_environment::{CombinedSourceErrorKind, RecognitionError, compile};

/// Joins source lines into one LF-terminated combined source.
///
/// Section headers must sit at column 0 of the *source*, so test sources are
/// assembled from line lists rather than indented string literals (a Rust
/// `"\`-continuation would strip the leading whitespace the headers depend on).
fn source_of(lines: &[&str]) -> String {
	let mut out = String::new();
	for line in lines {
		out.push_str(line);
		out.push('\n');
	}
	out
}

/// A token source over a precomputed stream of terminal identities.
///
/// It stands in for both a scanner and a host-provided token stream: the
/// parser plan consumes identities only, so a test supplies exactly the
/// terminals it intends the grammar to see.
struct FixedTokens {
	tokens: Vec<TerminalSymbol>,
	at: usize,
}

impl FixedTokens {
	fn new(names: &[&str]) -> Self {
		Self { tokens: names.iter().copied().map(TerminalSymbol::terminal).collect(), at: 0 }
	}

	fn from_symbols(tokens: Vec<TerminalSymbol>) -> Self { Self { tokens, at: 0 } }
}

impl TokenSource for FixedTokens {
	fn peek(&self) -> Option<TerminalSymbol> { self.tokens.get(self.at).cloned() }
	fn bump(&mut self) { self.at += 1; }
}

/// Scans `input` with the spec's default compiled plan, reporting each token's
/// terminal identity and exact lexeme.
fn scan(spec: &LexicalSpec, input: &str) -> Vec<(TerminalSymbol, String)> {
	let plan =
		GlobalScannerPlan::build_default(spec).expect("a compiled spec must build a scanner plan");
	let mut scanner = GlobalScanner::new(input, &plan);
	let mut observed = Vec::new();
	while let Some(terminal) = scanner.peek() {
		observed.push((terminal, scanner.current_lexeme().unwrap_or_default().to_string()));
		scanner.bump();
	}
	observed
}

#[test]
fn linked_combined_source_executes_end_to_end() {
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"\"(\"",
		"\")\"",
		"\"+\"",
		"\"-\"",
		"\"*\"",
		"\"/\"",
		"WS = [\\x20\\t]+ -> skip",
		"parser",
		"axiom E",
		"E = NUMBER | \"(\" E Op E \")\"",
		"Op = \"+\" | \"-\" | \"*\" | \"/\"",
	]);
	let language = compile(&source).expect("linked combined source must compile");
	// Only emitting rules contribute linkage evidence; WS is skipped.
	assert_eq!(language.emitted_terminals(), ["NUMBER", "(", ")", "+", "-", "*", "/"]);
	assert!(language.declared_terminals().is_empty());
	let spec = language.lexical_spec().expect("the lexer section lowers a spec");
	// The scanner produces exactly the identities the parser section references.
	let observed = scan(spec, "((12+3)*4)");
	assert_eq!(
		observed,
		vec![
			(TerminalSymbol::terminal("("), "(".to_string()),
			(TerminalSymbol::terminal("("), "(".to_string()),
			(TerminalSymbol::terminal("NUMBER"), "12".to_string()),
			(TerminalSymbol::terminal("+"), "+".to_string()),
			(TerminalSymbol::terminal("NUMBER"), "3".to_string()),
			(TerminalSymbol::terminal(")"), ")".to_string()),
			(TerminalSymbol::terminal("*"), "*".to_string()),
			(TerminalSymbol::terminal("NUMBER"), "4".to_string()),
			(TerminalSymbol::terminal(")"), ")".to_string()),
		]
	);
	// The same identities drive recognition: the plan parses the scanner's stream.
	let symbols: Vec<TerminalSymbol> = observed.into_iter().map(|(terminal, _)| terminal).collect();
	let mut stream = FixedTokens::from_symbols(symbols);
	language.parser().parse(&mut stream).expect("the scanner stream must parse");
}

#[test]
fn parser_only_combined_source_compiles_with_external_literals() {
	let source = source_of(&[
		"parser",
		"axiom E",
		"terminal NUMBER",
		"E = NUMBER | \"(\" E Op E \")\"",
		"Op = \"+\" | \"-\" | \"*\" | \"/\"",
	]);
	let language = compile(&source).expect("parser-only combined source must compile");
	assert!(language.lexical_spec().is_none(), "no lexer section means no lowered spec");
	assert!(language.emitted_terminals().is_empty(), "nothing is emitted; literals stay external");
	assert_eq!(language.declared_terminals(), ["NUMBER"]);
	// Bare literals are external terminal identities supplied by the host.
	let mut stream = FixedTokens::new(&["(", "(", "NUMBER", "+", "NUMBER", ")", "*", "NUMBER", ")"]);
	language.parser().parse(&mut stream).expect("the host-supplied stream must parse");
}

#[test]
fn lexer_only_combined_source_is_refused_but_the_scanner_unit_still_works() {
	let source = source_of(&["lexer", "NUMBER = [0-9]+ -> NUMBER"]);
	let err = compile(&source).expect_err("a combined source needs a parser section");
	match &err.kind {
		CombinedSourceErrorKind::MissingParserSection(span) => {
			assert_eq!(
				&source[span.start..span.end],
				"lexer",
				"the diagnostic points at the lexer header"
			);
		}
		other => panic!("expected MissingParserSection, got {other:?}"),
	}
	// The scanner-only projection never requires an axiom: the same rules are a
	// complete, working lexical unit on their own.
	let spec =
		parse_lexical_unit("NUMBER = [0-9]+ -> NUMBER\n").expect("a scanner-only unit must parse");
	assert_eq!(scan(&spec, "42"), vec![(TerminalSymbol::terminal("NUMBER"), "42".to_string())]);
}

#[test]
fn literal_spelling_is_not_a_producer_without_emission_or_declaration() {
	// `KW = "if"` is an ordinary named rule: it emits terminal `KW`, so the
	// parser-section literal "if" names an identity the scanner cannot produce.
	// The diagnostic reports the literal's original combined-source span.
	let source = source_of(&[
		"lexer",
		"KW = \"if\"",
		"parser",
		"axiom Cond",
		"terminal NUMBER",
		"Cond = \"if\" NUMBER",
	]);
	let err = compile(&source).expect_err("a text match is not a producer");
	match &err.kind {
		CombinedSourceErrorKind::Parser(error) => {
			assert_eq!(
				error.kind,
				GrammarSourceErrorKind::LinkedTerminalWithoutProducer("if".to_string())
			);
			assert_eq!(&source[error.span.start..error.span.end], "\"if\"");
		}
		other => panic!("expected a parser-section error, got {other:?}"),
	}

	// The explicit emission produces the terminal `if`, and the literal links.
	let source = source_of(&[
		"lexer",
		"KW = \"if\" -> if",
		"parser",
		"axiom Cond",
		"terminal NUMBER",
		"Cond = \"if\" NUMBER",
	]);
	let language = compile(&source).expect("the explicit emission must link the literal");
	assert_eq!(
		language.emitted_terminals(),
		["if"],
		"the emitted terminal is `if`, not the rule name `KW`"
	);
	let spec = language.lexical_spec().unwrap();
	assert_eq!(scan(spec, "if"), vec![(TerminalSymbol::terminal("if"), "if".to_string())]);
	let mut stream = FixedTokens::new(&["if", "NUMBER"]);
	language.parser().parse(&mut stream).expect("the linked stream must parse");
}

#[test]
fn two_rules_emitting_one_terminal_keep_distinct_identities() {
	let source = source_of(&[
		"lexer",
		"DEC = [0-9]+ -> NUMBER",
		"HEX = \"0x\" [0-9a-fA-F]+ -> NUMBER",
		"WS = [\\x20\\t]+ -> skip",
		"parser",
		"axiom Value",
		"Value = NUMBER+",
	]);
	let language = compile(&source).expect("both emitting rules must lower");
	assert_eq!(
		language.emitted_terminals(),
		["NUMBER"],
		"linkage evidence deduplicates the shared terminal identity"
	);
	let spec = language.lexical_spec().unwrap();
	// The two emitting rules stay distinct rules behind the shared terminal;
	// the skipped WS rule is a rule too, but contributes no linkage evidence.
	let emitting: Vec<&str> = spec
		.rules()
		.iter()
		.filter(|rule| matches!(rule.disposition, Disposition::Emit(_)))
		.map(|rule| rule.provenance.as_deref().unwrap_or_default())
		.collect();
	assert_eq!(emitting, ["DEC", "HEX"], "the two emitting rules keep distinct identities");
	// Longest match selects the rule; the shared terminal hides the choice.
	assert_eq!(
		scan(spec, "0x1f 42"),
		vec![
			(TerminalSymbol::terminal("NUMBER"), "0x1f".to_string()),
			(TerminalSymbol::terminal("NUMBER"), "42".to_string()),
		]
	);
	let mut stream = FixedTokens::new(&["NUMBER", "NUMBER"]);
	language.parser().parse(&mut stream).expect("both tokens must parse");
}

#[test]
fn grammar_rule_colliding_with_an_emitted_terminal_is_refused() {
	// A grammar rule and an emitted terminal identity are distinct parser-facing
	// concepts: rule references resolve rule-first, so a reference could never
	// reach the emitted NAME. The pairing is ambiguous rather than layered.
	// (A bare *reference* to an emitted terminal, by contrast, is ordinary and
	// resolves to the terminal identity.)
	let source = source_of(&[
		"lexer",
		"NAME = [A-Za-z]+ -> NAME",
		"parser",
		"axiom Doc",
		"terminal NUMBER",
		"Doc = NAME | NUMBER",
		"NAME = NUMBER+",
	]);
	let err = compile(&source).expect_err("the grammar rule NAME collides with the emitted NAME");
	match &err.kind {
		CombinedSourceErrorKind::Parser(error) => {
			assert_eq!(error.kind, GrammarSourceErrorKind::TerminalNameCollision("NAME".to_string()));
			assert_eq!(&source[error.span.start..error.span.end], "NAME = [A-Za-z]+ -> NAME");
			assert!(
				error.span.start < source.find("parser").unwrap(),
				"the diagnostic points at the emitting lexer rule in original coordinates"
			);
		}
		other => panic!("expected a parser-section error, got {other:?}"),
	}
}

#[test]
fn missing_producer_and_undefined_reference_report_original_spans() {
	let source =
		source_of(&["lexer", "NUMBER = [0-9]+ -> NUMBER", "parser", "axiom E", "E = \"unproduced\""]);
	let err = compile(&source).expect_err("the literal has no producer");
	match &err.kind {
		CombinedSourceErrorKind::Parser(error) => {
			assert_eq!(
				error.kind,
				GrammarSourceErrorKind::LinkedTerminalWithoutProducer("unproduced".to_string())
			);
			assert_eq!(&source[error.span.start..error.span.end], "\"unproduced\"");
		}
		other => panic!("expected a parser-section error, got {other:?}"),
	}

	let source =
		source_of(&["lexer", "NUMBER = [0-9]+ -> NUMBER", "parser", "axiom E", "E = MISSING"]);
	let err = compile(&source).expect_err("MISSING is neither declared nor emitted");
	match &err.kind {
		CombinedSourceErrorKind::Parser(error) => {
			assert_eq!(error.kind, GrammarSourceErrorKind::UndefinedReference("MISSING".to_string()));
			assert_eq!(&source[error.span.start..error.span.end], "MISSING");
		}
		other => panic!("expected a parser-section error, got {other:?}"),
	}
}

#[test]
fn separate_units_and_combined_source_agree_by_canonical_projection() {
	// The same two declaration domains, authored as separate units and as one
	// combined source. The combined grammar section additionally emits NUMBER
	// lexically while declaring it, which must not change the projection.
	const LEXER_UNIT: &str = "NUMBER = [0-9]+ -> NUMBER\n\"(\"\n\")\"\n\"+\"\n\"-\"\n\"*\"\n\"/\"\nWS = [\\x20\\t]+ -> skip\n";
	const GRAMMAR_UNIT: &str = "axiom E\nterminal NUMBER\nE = NUMBER | \"(\" E Op E \")\"\nOp = \"+\" | \"-\" | \"*\" | \"/\"\n";
	let combined_source = format!("lexer\n{LEXER_UNIT}parser\n{GRAMMAR_UNIT}");

	let language = compile(&combined_source).expect("the combined source must compile");
	let standalone_grammar =
		ParserPlan::build(GRAMMAR_UNIT).expect("the standalone grammar must build");
	assert_eq!(
		language.parser().canonical_grammar_bytes(),
		standalone_grammar.canonical_grammar_bytes(),
		"the linked parser and the standalone grammar project to the same canonical grammar"
	);

	let standalone_lexical =
		parse_lexical_unit(LEXER_UNIT).expect("the standalone lexical unit must parse");
	let combined_spec = language.lexical_spec().unwrap();
	assert_eq!(combined_spec.rules().len(), standalone_lexical.rules().len());
	let input = "((12+3)*4)";
	assert_eq!(
		scan(combined_spec, input),
		scan(&standalone_lexical, input),
		"the same rules scan identically apart from section coordinates"
	);
}

#[test]
fn unmarked_combined_source_is_refused() {
	// Declarations with no section marker have no domain to belong to.
	let err =
		compile("NUMBER = [0-9]+ -> NUMBER\naxiom E\n").expect_err("unmarked source is refused");
	assert!(matches!(err.kind, CombinedSourceErrorKind::DeclarationBeforeSectionMarker(_)));
	// A source without any header is refused as unmarked too.
	let err = compile("# a comment only\n\n").expect_err("a comment-only source is refused");
	assert!(matches!(err.kind, CombinedSourceErrorKind::MissingSectionMarker));
	let err = compile("").expect_err("an empty source is refused");
	assert!(matches!(err.kind, CombinedSourceErrorKind::MissingSectionMarker));
}

#[test]
fn group_members_emit_their_literal_terminals_in_a_combined_source() {
	let source = source_of(&[
		"lexer",
		"group Punctuation \"(\" \")\"",
		"NUMBER = [0-9]+ -> NUMBER",
		"WS = [\\x20\\t]+ -> skip",
		"parser",
		"axiom E",
		"E = NUMBER | \"(\" E \")\"",
	]);
	let language = compile(&source).expect("group members must lower and link");
	assert_eq!(
		language.emitted_terminals(),
		["(", ")", "NUMBER"],
		"group members emit their decoded literal spellings, in authored order"
	);
	let spec = language.lexical_spec().unwrap();
	assert_eq!(
		scan(spec, "(42)"),
		vec![
			(TerminalSymbol::terminal("("), "(".to_string()),
			(TerminalSymbol::terminal("NUMBER"), "42".to_string()),
			(TerminalSymbol::terminal(")"), ")".to_string()),
		]
	);
	let mut stream = FixedTokens::new(&["(", "NUMBER", ")"]);
	language.parser().parse(&mut stream).expect("grouped literals must parse");
}

#[test]
fn lexer_section_errors_keep_combined_source_coordinates() {
	let source =
		source_of(&["lexer", "NUMBER = [0-9]+", "NUMBER = [0-9]+", "parser", "axiom E", "E = NUMBER"]);
	let err = compile(&source).expect_err("the duplicate rule must be refused");
	match &err.kind {
		CombinedSourceErrorKind::Lexical(error) => {
			assert_eq!(error.kind, LexerSourceErrorKind::DuplicateRule("NUMBER".to_string()));
			assert_eq!(&source[error.span.start..error.span.end], "NUMBER");
			let first = source.find("NUMBER").unwrap();
			assert!(
				error.span.start > first,
				"the diagnostic points at the second declaration, in original coordinates"
			);
		}
		other => panic!("expected a lexer-section error, got {other:?}"),
	}
}

// ─── Discriminator D1: nullable token rule refused by scanner generation ────

/// A combined grammar with a nullable token rule must be refused by scanner
/// generation with a typed, positioned error identifying the offending rule.
/// The combined source itself is structurally valid — the lexer section parses,
/// the parser section resolves and links — so `compile()` succeeds. The refusal
/// surfaces through `scanner_plan()` or `recognize()`, pinning scanner
/// generation as the stage that catches this. The error type is
/// `LexError::Unsupported` with a `RuleDiagnostic` carrying the rule identity
/// and authored provenance.
///
/// A nullable rule like `A = "a"?` matches the empty string, which violates the
/// scanner progress requirement (each token must consume at least one character).
/// The gates in `RecognizerPlan::compile` are the authority for this refusal.
#[test]
fn nullable_token_rule_is_refused_by_scanner_generation() {
	// A nullable rule: the optional quantifier allows zero-width match.
	let source = source_of(&["lexer", "A = \"a\"? -> A", "parser", "axiom S", "S = A"]);
	// compile() succeeds: the source is syntactically valid and linkage resolves.
	let language = compile(&source).expect("source syntax and linkage are valid");
	// scanner_plan() is the typed positioned refusal point.
	let err = language
		.scanner_plan()
		.expect("lexer section present so scanner_plan returns Some")
		.expect_err("a nullable token rule must be refused by scanner generation");
	assert!(
		matches!(err, LexError::Unsupported(_)),
		"the refusal type is Unsupported (zero-length rule): {err:?}"
	);
	// The diagnostic identifies the offending rule by authored provenance.
	let diag = match &err {
		LexError::Unsupported(d) => d,
		other => panic!("expected Unsupported, got {other:?}"),
	};
	assert_eq!(
		diag.provenance.as_deref(),
		Some("A"),
		"the positioned diagnostic names the authored rule"
	);
	assert!(
		diag.message.contains("nullable"),
		"the refusal message names nullability: {}",
		diag.message
	);
}

/// Positive control: a non-nullable token rule builds a scanner plan successfully.
#[test]
fn non_nullable_token_rule_builds_scanner_plan() {
	let source = source_of(&["lexer", "A = \"a\"+ -> A", "parser", "axiom S", "S = A"]);
	let language = compile(&source).expect("valid combined source");
	language
		.scanner_plan()
		.expect("lexer section present")
		.expect("a non-nullable rule builds a scanner plan");
}

/// `recognize()` also surfaces the nullable-rule refusal through its own
/// typed error, demonstrating the raw-text path hits the same gate.
#[test]
fn nullable_token_rule_recognize_surfaces_scanner_generation_error() {
	let source = source_of(&["lexer", "A = \"a\"? -> A", "parser", "axiom S", "S = A"]);
	let language = compile(&source).expect("source compiles");
	let err = language.recognize("a").expect_err("nullable rule blocks recognition");
	assert!(
		matches!(err, RecognitionError::ScannerGeneration(LexError::Unsupported(_))),
		"recognition reports the scanner-generation stage: {err:?}"
	);
}

// ─── Discriminator D2: external token source positive ────────────────────────

/// A combined language (lexer + parser sections) recognizes input through an
/// externally supplied token source, without invoking the scanner. The lexer
/// section provides linkage evidence (so the parser's literal references
/// resolve), while the actual token stream comes from outside. This is the
/// host-supplied terminal mode: advanced consumers or editors may supply
/// tokens directly and bypass the generated scanner.
#[test]
fn combined_language_with_external_token_source_recognizes_input() {
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"\"(\"",
		"\")\"",
		"WS = [\\x20\\t]+ -> skip",
		"parser",
		"axiom Expr",
		"Expr = NUMBER | \"(\" Expr \")\"",
	]);
	let language = compile(&source).expect("linked combined source must compile");
	// External token stream: the host supplies the terminals directly, bypassing
	// the scanner entirely. This is valid even though the lexer section exists.
	let mut external = FixedTokens::new(&["(", "NUMBER", ")"]);
	language
		.parser()
		.parse(&mut external)
		.expect("external token source recognizes through the public parse API");
}

/// Positive control through `recognize()`: the combined language with a lexer
/// section also supports the raw-text path (lex + parse in one call).
#[test]
fn combined_language_recognize_raw_text_end_to_end() {
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"\"(\"",
		"\")\"",
		"WS = [\\x20\\t]+ -> skip",
		"parser",
		"axiom Expr",
		"Expr = NUMBER | \"(\" Expr \")\"",
	]);
	let language = compile(&source).expect("linked combined source must compile");
	language.recognize("((42))").expect("valid input through raw-text recognition");
}

// ─── Discriminator D3: scanner-only fallback preserved ───────────────────────

/// Scanner-only generation (standalone `lexer_source::parse`) continues working
/// independently of the combined-language machinery. The test verifies the
/// existing scanner-only route is unaffected: `lexer_source::parse` produces a
/// `LexicalSpec` that `GlobalScannerPlan::build_default` compiles, and the
/// resulting scanner recognizes tokens. This is the editor-highlighting fallback
/// path: when a combined source's parser section fails, the lexer section's
/// rules remain usable for scanning without any axiom requirement.
#[test]
fn scanner_only_generation_path_unaffected_by_combined_changes() {
	// The scanner-only standalone unit works unmodified.
	let spec = parse_lexical_unit("NUMBER = [0-9]+ -> NUMBER\nWS = [\\x20]+ -> skip\n")
		.expect("scanner-only unit parses");
	let plan = GlobalScannerPlan::build_default(&spec).expect("scanner plan builds");
	let scanner = GlobalScanner::new("  42", &plan);
	assert_eq!(scanner.peek(), Some(TerminalSymbol::terminal("NUMBER")));
	assert_eq!(scanner.current_lexeme(), Some("42"));

	// And a combined source whose parser section is broken still allows the
	// lexer rules to be scanned standalone when re-entered as a separate unit.
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"parser",
		"axiom E",
		"E = UNDEFINED_REFERENCE",
	]);
	let compile_err = compile(&source).expect_err("undefined reference must be refused");
	assert!(
		matches!(&compile_err.kind, CombinedSourceErrorKind::Parser(_)),
		"the combined source is refused by a parser-section error: {compile_err:?}"
	);
	// The lexer rules are independently usable:
	let standalone =
		parse_lexical_unit("NUMBER = [0-9]+ -> NUMBER\n").expect("standalone scanner unit works");
	let plan = GlobalScannerPlan::build_default(&standalone).expect("plan builds");
	let scanner = GlobalScanner::new("123", &plan);
	assert_eq!(scanner.peek(), Some(TerminalSymbol::terminal("NUMBER")));
	assert_eq!(scanner.current_lexeme(), Some("123"));
}

// ─── Discriminator D4: raw-text recognition through the public API ───────────

/// Full raw-text recognition through `LinkedLanguage::recognize`: a grammar
/// that accepts `NUMBER` or `( Expr Op Expr )`, with whitespace skip, recognizes
/// valid arithmetic expressions and rejects invalid ones with a typed parse
/// failure. Lex + parse in one public call on the combined-language handle.
#[test]
fn raw_text_recognition_accepts_and_rejects_through_public_api() {
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"\"(\"",
		"\")\"",
		"\"+\"",
		"\"*\"",
		"WS = [\\x20\\t]+ -> skip",
		"parser",
		"axiom Expr",
		"Expr = NUMBER | \"(\" Expr Op Expr \")\"",
		"Op = \"+\" | \"*\"",
	]);
	let language = compile(&source).expect("combined source compiles");

	// Valid inputs.
	language.recognize("42").expect("bare number");
	language.recognize("(1+2)").expect("simple binary");
	language.recognize("  ((3*4)+(5+6))  ").expect("nested with whitespace");

	// Invalid inputs: the parse failure is typed and positioned.
	let err = language.recognize("(1+2").expect_err("unclosed parenthesis must fail");
	match err {
		RecognitionError::Parse(ref failure) => {
			assert_eq!(failure.kind, ParseFailureKind::EarlyEof);
		}
		other => panic!("expected a parse failure, got {other:?}"),
	}

	// Lexically valid but syntactically wrong: bare `+` has no production.
	let err = language.recognize("+").expect_err("bare operator must fail");
	match err {
		RecognitionError::Parse(ref failure) => {
			assert_eq!(failure.kind, ParseFailureKind::UnexpectedToken);
		}
		other => panic!("expected a parse failure, got {other:?}"),
	}
}

/// A parser-only combined source (no lexer section) reports NoLexerSection from
/// recognize(), directing the caller to use the external token source path.
#[test]
fn recognize_reports_no_lexer_section_for_parser_only_source() {
	let source = source_of(&["parser", "axiom S", "terminal T", "S = T"]);
	let language = compile(&source).expect("parser-only source compiles");
	let err = language.recognize("anything").expect_err("no lexer section means no raw-text mode");
	assert!(
		matches!(err, RecognitionError::NoLexerSection),
		"the refusal directs to external token source: {err:?}"
	);
	// The scanner_plan method also returns None for this case.
	assert!(language.scanner_plan().is_none());
	// But external token source parsing still works.
	let mut ext = FixedTokens::new(&["T"]);
	language.parser().parse(&mut ext).expect("external token source parses");
}
