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
use pyglot::lex::{Disposition, GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::lexer_source::{LexerSourceErrorKind, parse as parse_lexical_unit};
use pyglot::parser::ParserPlan;
use pyglot::pilot::token::TerminalSymbol;
use pyglot::pilot::types::TokenSource;
use pyglot::source_environment::{CombinedSourceErrorKind, compile};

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
