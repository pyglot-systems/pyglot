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

use pyglot::lexer::{Disposition, GlobalScanner, GlobalScannerPlan, LexError, LexicalSpec};
use pyglot::parser::{ParseFailureKind, ParserPlan};
use pyglot::pilot::token::TerminalSymbol;
use pyglot::pilot::types::TokenSource;
use pyglot::roles::RoleChildKind;
use pyglot::structural::{FieldOutcome, StructuralDocument, StructuralPlan};
use pyglot::syntax::environment::{
	BuildOptions, CombinedSourceErrorKind, RecognitionError, TextLanguage, TextLanguageBuildError,
	compile, compile_with,
};
use pyglot::syntax::grammar::GrammarSourceErrorKind;
use pyglot::syntax::lexer::{LexerSourceErrorKind, parse as parse_lexical_unit};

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

/// Scanner-only generation (standalone `syntax::lexer::parse`) continues working
/// independently of the combined-language machinery. The test verifies the
/// existing scanner-only route is unaffected: `syntax::lexer::parse` produces a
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

// ─── Discriminator T1: one generation, many inputs ───────────────────────────

/// One `into_text_language()` build recognizes many inputs through one product.
///
/// `TextLanguage` structurally holds no builder — `GlobalScannerPlan` is opaque
/// once constructed, and `TextLanguage` carries no `LexicalSpec` — so there is
/// no way to call `GlobalScannerPlan::build_default` from a `TextLanguage`
/// instance. The type itself is the evidence that no rebuild occurs. We assert
/// that both inputs succeed through the same handle, ruling out any input-state
/// leakage between recognizes.
#[test]
fn one_text_language_build_recognizes_many_inputs() {
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"\"(\"",
		"\")\"",
		"\"+\"",
		"WS = [\\x20]+ -> skip",
		"parser",
		"axiom E",
		"E = NUMBER | \"(\" E \"+\" E \")\"",
	]);
	let language = compile(&source).expect("compiles");
	// One build: scanner plan constructed here, once; product owns both plans.
	let text = language.into_text_language().expect("scanner builds");
	// Many inputs through the same product — the product holds no LexicalSpec,
	// so no rebuild is structurally possible.
	for input in ["1", "42", "(1+2)", "((3+4)+(5+6))", "  9  "] {
		text.recognize(input).unwrap_or_else(|e| panic!("input {input:?} must recognize: {e:?}"));
	}
	// Rejection also flows through the same handle without corrupting state.
	text
		.recognize("(1+2")
		.expect_err("unclosed paren must be rejected")
		.assert_kind(ParseFailureKind::EarlyEof);
	text.recognize("42").expect("still recognizes after a rejection — no state leakage");
}

/// Helper: asserts the failure kind of a `ParseFailure` so the call above reads
/// as a test rather than a raw `Result`.
trait ParseFailureExt {
	fn assert_kind(self, expected: ParseFailureKind);
}

impl ParseFailureExt for pyglot::parser::ParseFailure {
	fn assert_kind(self, expected: ParseFailureKind) {
		assert_eq!(self.kind, expected, "unexpected failure kind in {self:?}");
	}
}

// ─── Discriminator T2: typed build-time refusal before target parse ───────────

/// A nullable rule surfaces as a `TextLanguageBuildError::ScannerGeneration`
/// at handle construction — no input is ever attempted and the parser never
/// runs. The parser is the sole witness: we verify that `into_text_language()`
/// fails even for a valid input, confirming the refusal is not a target
/// rejection.
#[test]
fn text_language_surfaces_scanner_generation_as_build_error() {
	// nullable_token_rule_is_refused_by_scanner_generation tests the same rule
	// via `scanner_plan()`; this test pins the equivalent through the
	// reusable handle and verifies no input is consulted.
	let source = source_of(&["lexer", "A = \"a\"? -> A", "parser", "axiom S", "S = A"]);
	let language = compile(&source).expect("source compiles: syntax and linkage are valid");
	let err = language
		.into_text_language()
		.expect_err("a nullable token rule must prevent product construction");
	assert!(
		matches!(err, TextLanguageBuildError::ScannerGeneration(LexError::Unsupported(_))),
		"the error is a ScannerGeneration/Unsupported build error, not a parse error: {err:?}"
	);
	// The refusal is input-independent: even an input that would match a
	// non-nullable variant is rejected before the parser is reached.
	// (We cannot call into_text_language() again — that consumed the language.)
	// The one-shot recognize() returns the same build error before any input.
	let language2 = compile(&source).expect("source compiles again");
	let err2 = language2
		.recognize("a")
		.expect_err("recognize() surfaces the same build error before any input is parsed");
	assert!(
		matches!(err2, RecognitionError::ScannerGeneration(LexError::Unsupported(_))),
		"recognize() reports ScannerGeneration, not Parse: {err2:?}"
	);
}

// ─── Discriminator T3: role and diagnostic accessors ──────────────────────────

/// `roles()` returns the authored role descriptors prepared from the same
/// validated grammar snapshot that produced the parser plan. Role spans address
/// the original combined source; role names and owners match the authored
/// grammar annotation.
#[test]
fn roles_accessor_returns_authored_descriptors() {
	// Grammar with two annotated children: left and right.
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"parser",
		"axiom Pair",
		"Pair = @left NUMBER @right NUMBER",
	]);
	let opts = BuildOptions { authored_roles: true, diagnostics: false };
	let language = compile_with(&source, opts).expect("annotated source compiles");
	let roles =
		language.parser().authored_roles().expect("authored_roles: true embeds roles in ParserPlan");
	let left = roles.role("Pair", "left").expect("left role descriptor present");
	let right = roles.role("Pair", "right").expect("right role descriptor present");
	assert_eq!(left.owner(), "Pair");
	assert_eq!(right.owner(), "Pair");
	// Both roles target the NUMBER terminal.
	assert!(
		left.allowed_target_kinds().iter().any(|k| *k == RoleChildKind::terminal("NUMBER")),
		"left role targets NUMBER"
	);
	// Spans are in combined-source coordinates: they must fall inside the parser
	// section, which starts after the `parser` header.
	let parser_start = source.find("parser").expect("parser header present");
	assert!(
		left.declaration_span().start >= parser_start,
		"role span addresses the combined source after the parser header"
	);
	assert!(
		right.declaration_span().start > left.declaration_span().start,
		"right role's span follows left's in source order"
	);
}

/// `source_diagnostics()` returns non-empty authored diagnostic records for a
/// grammar with terminal transitions, and the records' spans address the
/// original combined source.
#[test]
fn source_diagnostics_accessor_returns_non_empty_records() {
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"\"(\"",
		"\")\"",
		"parser",
		"axiom E",
		"E = NUMBER | \"(\" E \")\"",
	]);
	let opts = BuildOptions { authored_roles: false, diagnostics: true };
	let language = compile_with(&source, opts).expect("source compiles");
	let entries = language.source_diagnostics();
	// The grammar has terminal edges (NUMBER, "(", ")"), so the diagnostic
	// sidecar must be non-empty.
	assert!(
		!entries.is_empty(),
		"a grammar with terminal transitions must produce diagnostic entries"
	);
	let parser_start = source.find("parser").expect("parser header present");
	// Diagnostic spans address the combined source; at least one entry must
	// come from the parser section.
	assert!(
		entries.iter().any(|e| e.grammar_span.start >= parser_start as u32),
		"at least one diagnostic entry has a span inside the parser section"
	);
	// The same records are accessible via the parser plan directly.
	assert_eq!(
		entries.len(),
		language.parser().diagnostic_entries().len(),
		"source_diagnostics() and parser().diagnostic_entries() return the same slice"
	);
}

// ─── Discriminator T4: external terminal declaration surface ───────────────────

/// `external_terminals()` returns declared terminal identities with no lexical
/// producer. When a language has external terminals, raw-text recognition will
/// fail as `ParseFailureKind::LexicalFailure` at the first position requiring
/// such a terminal — the scanner cannot distinguish an unmet external
/// acquisition from ordinary byte-matching failure. The test pins the up-front
/// declaration surface and the expected failure mode.
#[test]
fn external_terminals_lists_declared_without_emission() {
	// NUMBER is declared via `terminal NUMBER` and also emitted by a lexer rule,
	// so it is NOT external. WORD is declared but not emitted by any lexer rule,
	// so it IS external.
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"parser",
		"axiom E",
		"terminal NUMBER",
		"terminal WORD",
		"E = NUMBER | WORD",
	]);
	let language = compile(&source).expect("source compiles");
	// NUMBER is declared AND emitted, so not external.
	assert!(!language.external_terminals().contains(&"NUMBER".to_string()));
	// WORD is declared but not emitted, so it IS external.
	assert!(
		language.external_terminals().contains(&"WORD".to_string()),
		"WORD is declared without a lexical producer"
	);
	// The full declared list contains both.
	assert!(language.declared_terminals().contains(&"NUMBER".to_string()));
	assert!(language.declared_terminals().contains(&"WORD".to_string()));
	// Emitted list: only NUMBER.
	assert_eq!(language.emitted_terminals(), ["NUMBER"]);
}

/// When a language has external terminals, `into_text_language()` still builds
/// successfully (the scanner plan itself is valid). Input that requires an
/// external terminal fails as `ParseFailureKind::LexicalFailure` — the
/// scanner's `NoMatch` mapped to `NoTokenCause::LexicalFailure` — not a
/// distinct typed variant. This is the documented limitation.
#[test]
fn external_terminal_input_fails_as_lexical_failure() {
	// WORD is declared but has no lexer rule. A bare identifier is not matched
	// by any lexer rule, so the scanner reports NoMatch at the first byte of
	// "abc".
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"parser",
		"axiom E",
		"terminal WORD",
		"E = WORD",
	]);
	let language = compile(&source).expect("source compiles");
	assert_eq!(language.external_terminals(), ["WORD"]);
	let text = language
		.into_text_language()
		.expect("scanner plan builds: WORD is external, not a lexer error");
	// Recognizing a WORD-like token: the scanner has no rule that matches 'a',
	// so the parser receives LexicalFailure, not UnexpectedToken.
	let err = text.recognize("abc").expect_err("unmatched input must fail");
	assert_eq!(err.kind, ParseFailureKind::LexicalFailure);
}

/// Fact 2 — scanner output vs parser requirement: when an emitting rule covers
/// the current byte, the scanner produces that rule's terminal regardless of
/// what identity the parser requires. The parser then reports UnexpectedToken,
/// not LexicalFailure — the scanner did succeed, the token identity is simply
/// wrong. This distinguishes the scanner-output fact from the parser-requirement
/// fact, which are independent axes.
#[test]
fn external_terminal_covered_by_emitting_rule_yields_unexpected_token() {
	// E = WORD: parser requires WORD at position 0.
	// NUMBER = [0-9]+ -> NUMBER: '1' is covered by NUMBER, so the scanner emits
	// NUMBER. The parser sees an UnexpectedToken (NUMBER ≠ WORD), not a
	// LexicalFailure — the scanner succeeded.
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"parser",
		"axiom E",
		"terminal WORD",
		"E = WORD",
	]);
	let text = compile(&source).expect("compiles").into_text_language().expect("scanner plan builds");
	let err = text.recognize("1").expect_err("WORD required but NUMBER emitted");
	assert_eq!(
		err.kind,
		ParseFailureKind::UnexpectedToken,
		"scanner output is NUMBER; parser sees wrong identity — not LexicalFailure"
	);
}

/// Fact 3 — declaration is not an input-rejection predicate: `external_terminals()`
/// reports a declaration fact (identity with no lexical producer), not a statement
/// about which inputs are accepted. When the grammar has an alternative that does
/// not require the external terminal, that input is accepted even though the
/// external list is non-empty.
#[test]
fn external_terminal_in_alternative_branch_does_not_reject_input() {
	// E = NUMBER | WORD: WORD is external (no lexer rule emits it), but the
	// NUMBER branch accepts numeric input without requiring WORD at any position.
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"parser",
		"axiom E",
		"terminal WORD",
		"E = NUMBER | WORD",
	]);
	let text = compile(&source).expect("compiles").into_text_language().expect("scanner plan builds");
	text.recognize("1").expect("input accepted via NUMBER branch; WORD external does not reject '1'");
}

// ─── Acceptance usage: one compile_with, one owned product, four capabilities ─

/// Integration acceptance: one `compile_with(source, { authored_roles: true,
/// diagnostics: true })` followed by `into_text_language()` produces a single
/// `TextLanguage` product that simultaneously delivers:
///
/// (a) recognition identical to the recognition-only default (both accept and
///     reject the same inputs);
/// (b) @left/@right authored structural FIELD queries via
///     `StructuralPlan::new(text.parser())` — roles picked up automatically,
///     no paired type;
/// (c) source-attributed diagnostic records accessible through the product;
/// (d) reuse evidence: one scanner plan across multiple inputs.
///
/// The no-rebuild evidence for (d) is type-level: `TextLanguage` holds no
/// `LexicalSpec` field, so no code path from the product can reach
/// `GlobalScannerPlan::build_default`. The runtime evidence is that four inputs
/// succeed through one call site without any observable rebuild.
#[test]
fn compile_with_all_evidence_produces_one_owned_product() {
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"WS = [\\x20]+ -> skip",
		"parser",
		"axiom Pair",
		"Pair = @left NUMBER @right NUMBER",
	]);
	let opts = BuildOptions { authored_roles: true, diagnostics: true };
	let lang = compile_with(&source, opts).expect("compiles with all evidence");

	// (a) Recognition parity with the default (BuildOptions::default()).
	// Build the default product first: `compile()` == `compile_with(_, default())`.
	let default_text = compile(&source)
		.expect("default compiles")
		.into_text_language()
		.expect("default scanner builds");
	let product = lang.into_text_language().expect("full-evidence scanner builds");
	for input in ["1 2", "3 4", "5", "5 6 7"] {
		assert_eq!(
			product.recognize(input).is_ok(),
			default_text.recognize(input).is_ok(),
			"recognition parity for input {input:?}"
		);
	}

	// (b) Authored structural field queries: StructuralPlan::new picks up roles
	// from the product's parser automatically.
	let structural = StructuralPlan::new(product.parser());
	let doc =
		StructuralDocument::parse(&structural, product.scanner_plan(), "7 42").expect("pair accepts");
	let root = doc.root_node();
	let FieldOutcome::Present(left) = root.field("left") else {
		panic!("authored field 'left' must be present")
	};
	let FieldOutcome::Present(right) = root.field("right") else {
		panic!("authored field 'right' must be present")
	};
	assert_eq!(left.text(), Some("7"));
	assert_eq!(right.text(), Some("42"));

	// (c) Source-attributed diagnostics present through the product.
	let diags = product.diagnostic_entries();
	assert!(
		!diags.is_empty(),
		"diagnostics: true retains authored diagnostic entries in the product"
	);

	// (d) Reuse evidence: four inputs through one call site.
	//     TextLanguage holds no LexicalSpec; a scanner-plan rebuild is type-level impossible.
	for input in ["1 2", "3 4", "5 6", "7 8"] {
		product.recognize(input).unwrap_or_else(|e| panic!("input {input:?} must be accepted: {e:?}"));
	}
}

// ─── One-call text construction: `TextLanguage::build` / `build_with` ───────

/// The one-call constructor reaches the same semantic authority as the two-step
/// route rather than being a second builder: for one source the product's
/// executable plan is byte-identical (`runtime_artifact_bytes`), acceptance
/// agrees on accepted and rejected inputs, and the optional evidence flows
/// through `build_with`. The default one-call call stays recognition-only, so
/// the convenience does not silently retain evidence nobody asked for.
#[test]
fn one_call_text_build_is_the_two_step_route() {
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"WS = [\\x20]+ -> skip",
		"parser",
		"axiom Pair",
		"Pair = @left NUMBER @right NUMBER",
	]);
	let evidence = BuildOptions { authored_roles: true, diagnostics: true };
	let one_call = TextLanguage::build_with(&source, evidence).expect("one-call build");
	let two_step = compile_with(&source, evidence)
		.expect("compiles")
		.into_text_language()
		.expect("scanner builds");
	assert_eq!(
		one_call.parser().runtime_artifact_bytes().expect("artifact exports"),
		two_step.parser().runtime_artifact_bytes().expect("artifact exports"),
		"the one-call route compiles through the same construction, so the executable product is identical"
	);
	for input in ["1 2", "3 4", "5", "5 6 7", "x", ""] {
		assert_eq!(
			one_call.recognize(input).is_ok(),
			two_step.recognize(input).is_ok(),
			"recognition parity for input {input:?}"
		);
	}
	assert!(
		one_call.parser().authored_roles().is_some(),
		"authored_roles: true reaches the one-call product"
	);
	assert!(
		!one_call.diagnostic_entries().is_empty(),
		"diagnostics: true reaches the one-call product"
	);

	// The default one-call build keeps the recognition-only contract of
	// `compile()` / `ParserPlan::build`: no fabricated evidence.
	let plain = TextLanguage::build(&source).expect("default one-call build");
	assert!(plain.parser().authored_roles().is_none(), "the default build retains no authored roles");
	assert!(plain.diagnostic_entries().is_empty(), "the default build retains no diagnostic records");
	// Missing evidence is a refused role-qualified query, not an empty match.
	let refusal =
		StructuralPlan::new(plain.parser()).compile_query("(Pair left: (NUMBER) @first)").unwrap_err();
	assert!(
		refusal.to_string().contains("unknown authored role"),
		"a product without authored evidence refuses the role field: {refusal}"
	);
}

/// The one-call route reports each construction-stage refusal through the typed
/// variant that owns it, before any input is attempted: source-compilation
/// failures in `Source` (carrying the front-end kind and its original
/// combined-source span), a parser-only source in `NoLexerSection`, and a
/// scanner-boundary violation in `ScannerGeneration`.
#[test]
fn one_call_text_build_reports_typed_construction_refusals() {
	// Source stage, structure: an unmarked source has no section to compile, and
	// the refusal names the declaration that appeared before any header.
	let err = TextLanguage::build("axiom S\nS = \"a\"\n").expect_err("unmarked source is refused");
	let TextLanguageBuildError::Source(compiled) = &err else {
		panic!("an unmarked source is a source-compilation refusal, got {err:?}");
	};
	let CombinedSourceErrorKind::DeclarationBeforeSectionMarker(span) = &compiled.kind else {
		panic!("the section-structure stage owns this refusal, got {:?}", compiled.kind);
	};
	// The span addresses the offending declaration in the caller's own source,
	// proving the one-call route does not flatten the evidence into a message.
	assert_eq!((span.start, span.end), (0, "axiom S".len()));

	// Source stage, front end: the lexer error is carried through with its span,
	// not flattened into a text message.
	let bad_lexer = source_of(&["lexer", "A = [0-9", "parser", "axiom S", "S = \"a\""]);
	let err = TextLanguage::build(&bad_lexer).expect_err("a malformed lexer rule is refused");
	let TextLanguageBuildError::Source(compiled) = &err else {
		panic!("a malformed lexer rule is a source-compilation refusal, got {err:?}");
	};
	let CombinedSourceErrorKind::Lexical(lexical) = &compiled.kind else {
		panic!("the lexer front end owns this refusal, got {:?}", compiled.kind);
	};
	assert!(
		lexical.span.end > lexical.span.start,
		"the wrapped refusal keeps a real combined-source span: {lexical:?}"
	);

	// No lexical rules: no scanner is derivable, so the text product cannot be
	// formed even though the source itself compiles.
	let parser_only = source_of(&["parser", "axiom S", "S = \"a\""]);
	let err = TextLanguage::build(&parser_only).expect_err("no scanner is derivable");
	assert!(matches!(err, TextLanguageBuildError::NoLexerSection), "{err:?}");

	// Scanner boundary: the nullable rule is refused at product construction,
	// the same gate `scanner_plan()` and `recognize()` report.
	let nullable = source_of(&["lexer", "A = \"a\"? -> A", "parser", "axiom S", "S = A"]);
	let err = TextLanguage::build(&nullable).expect_err("a nullable rule blocks the product");
	assert!(
		matches!(&err, TextLanguageBuildError::ScannerGeneration(LexError::Unsupported(_))),
		"the scanner-generation stage owns the nullable refusal: {err:?}"
	);
}

/// Fourth external-terminal case: empty input against `E = WORD` (WORD external).
/// The scanner returns EOF immediately; the parser requires WORD but receives
/// the end-of-input control atom first, yielding `EarlyEof` — neither a lexical
/// failure nor an unexpected token. This is the case where no byte is examined
/// at all, completing the four-case coverage of the external-terminal surface.
#[test]
fn external_terminal_empty_input_is_early_eof() {
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"parser",
		"axiom E",
		"terminal WORD",
		"E = WORD",
	]);
	let text = compile(&source).expect("compiles").into_text_language().expect("scanner plan builds");
	let err = text.recognize("").expect_err("empty input cannot satisfy E = WORD");
	assert_eq!(
		err.kind,
		ParseFailureKind::EarlyEof,
		"no byte examined; parser receives EOF before any WORD — EarlyEof, not LexicalFailure"
	);
}

/// All four `BuildOptions` combinations produce byte-identical
/// `runtime_artifact_bytes` for the same grammar. The roles and diagnostic
/// projections are optional evidence that does not alter the recognition
/// automaton; the compiled dispatch tables are derived solely from the
/// lowering grammar, which is independent of `BuildOptions`.
#[test]
fn all_four_build_options_combos_produce_identical_recognition_bytes() {
	let source =
		source_of(&["lexer", "NUMBER = [0-9]+ -> NUMBER", "parser", "axiom E", "E = NUMBER"]);
	let bytes = |opts: BuildOptions| {
		compile_with(&source, opts)
			.expect("compiles")
			.parser()
			.runtime_artifact_bytes()
			.expect("artifact exports")
	};
	let base = bytes(BuildOptions { authored_roles: false, diagnostics: false });
	assert_eq!(base, bytes(BuildOptions { authored_roles: true, diagnostics: false }));
	assert_eq!(base, bytes(BuildOptions { authored_roles: false, diagnostics: true }));
	assert_eq!(base, bytes(BuildOptions { authored_roles: true, diagnostics: true }));
}

/// Behavioral no-regeneration witness: `TextLanguage::recognize` is
/// substantially faster than rebuilding the scanner plan on every call.
/// The type-level evidence (no `LexicalSpec` in `TextLanguage`) proves the
/// guarantee structurally; this timing test provides a behavioral witness
/// so the guarantee never rests on field-absence alone.
///
/// N=200: one product, 200 `recognize` calls vs 200 rebuild-per-call calls.
/// The bound gives 10× headroom over the measured ~39× speedup.
///
/// Run with: `cargo test -- --ignored`
#[test]
#[ignore]
fn owned_product_recognizes_many_inputs_faster_than_rebuild_per_call() {
	use std::time::Instant;
	let source = source_of(&[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"WS = [\\x20]+ -> skip",
		"parser",
		"axiom Pair",
		"Pair = @left NUMBER @right NUMBER",
	]);
	const N: usize = 200;
	let input = "7 42";

	// Owned product: one build, N recognizes.
	let product = compile_with(&source, BuildOptions::default())
		.expect("compiles")
		.into_text_language()
		.expect("scanner builds");
	let t0 = Instant::now();
	for _ in 0..N {
		product.recognize(input).expect("accepts");
	}
	let owned_duration = t0.elapsed();

	// Rebuild per call: fresh LinkedLanguage scanner plan each iteration.
	let lang = compile(&source).expect("compiles");
	let t1 = Instant::now();
	for _ in 0..N {
		lang.recognize(input).expect("accepts");
	}
	let rebuild_duration = t1.elapsed();

	// Owned product must be faster by at least 2× (bound is 10× below measured).
	assert!(
		owned_duration * 2 < rebuild_duration,
		"owned product ({owned_duration:?}) must be at least 2× faster than \
		 rebuild-per-call ({rebuild_duration:?}) — check for unexpected scanner rebuild"
	);
}
