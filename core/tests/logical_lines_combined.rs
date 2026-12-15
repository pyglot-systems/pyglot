//! Combined-source layout evidence over the shared logical-line model.
//!
//! These tests exercise the correction end to end: the combined source's
//! section splitter, both front-end lexers and the group layout now share one
//! terminator model, so a combined source's shape must not depend on its line
//! endings.
//!
//! - the reference example (a comment, a lexer section emitting the UTF-8
//!   literal é, a parser section linking it) yields identical emitted
//!   terminals, identical scanning and identical parser acceptance under
//!   every supported logical terminator, terminated and unterminated;
//! - parser diagnostics slice the original bytes exactly when the offsets
//!   before them are multibyte and the terminators are not LF;
//! - the documented group-parser behaviour is preserved: a nonliteral line at
//!   member depth terminates the group and the declaration stands top-level.

use pyglot::lexer::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::pilot::token::TerminalSymbol;
use pyglot::pilot::types::TokenSource;
use pyglot::syntax::environment::{CombinedSourceErrorKind, compile};
use pyglot::syntax::grammar::GrammarSourceErrorKind;
use pyglot::syntax::lexer::parse as parse_lexical_unit;

/// The eight supported logical line terminator forms; CRLF is listed as the
/// single coalesced boundary it is.
const FORMS: [&str; 8] =
	["\n", "\u{000B}", "\u{000C}", "\r", "\u{0085}", "\u{2028}", "\u{2029}", "\r\n"];

/// A token source over a precomputed stream of terminal identities: the parser
/// plan consumes identities only, so the test supplies exactly the terminals
/// it intends the grammar to see.
struct FixedTokens {
	tokens: Vec<TerminalSymbol>,
	at: usize,
}

impl FixedTokens {
	fn new(names: &[&str]) -> Self {
		Self { tokens: names.iter().copied().map(TerminalSymbol::terminal).collect(), at: 0 }
	}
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

/// Joins `lines` with `form`, optionally terminating the final line too.
fn joined(lines: &[&str], form: &str, terminated: bool) -> String {
	let mut out = String::new();
	for (index, line) in lines.iter().enumerate() {
		if index > 0 {
			out.push_str(form);
		}
		out.push_str(line);
	}
	if terminated {
		out.push_str(form);
	}
	out
}

#[test]
fn combined_source_layout_is_terminator_agnostic_for_multibyte_literals() {
	// The reference example from the design evidence: a comment carrying ä, a
	// lexer section emitting the UTF-8 literal é, and a parser section linking
	// that literal. Every supported logical terminator must yield the same
	// emitted terminals, the same exact scanning of é (two original bytes), and
	// the same parser acceptance. Both the terminated form (every line ends
	// with the terminator) and the unterminated form (the final declaration
	// line runs to end of source) are covered: the unterminated case is
	// exactly what an iterator that dropped the final partial line would lose.
	let lines = ["# ä", "lexer", "\"é\"", "parser", "axiom S", "S = \"é\""];
	for form in FORMS {
		for terminated in [true, false] {
			let source = joined(&lines, form, terminated);
			let label = format!("form {form:?}, terminated={terminated}");
			let language = compile(&source)
				.unwrap_or_else(|e| panic!("the combined source must compile ({label}): {e:?}"));
			assert_eq!(language.emitted_terminals(), ["é"], "{label}");
			assert!(language.declared_terminals().is_empty(), "{label}");
			let spec = language.lexical_spec().expect("the lexer section lowers");
			// The é literal slices exactly: the lexeme is the original two
			// bytes, no terminator or coordinate drift.
			assert_eq!(
				scan(spec, "é"),
				vec![(TerminalSymbol::terminal("é"), "é".to_string())],
				"{label}"
			);
			let mut stream = FixedTokens::new(&["é"]);
			language
				.parser()
				.parse(&mut stream)
				.unwrap_or_else(|e| panic!("must parse ({label}): {e:?}"));
		}
	}
}

#[test]
fn error_spans_slice_original_bytes_across_multibyte_terminators() {
	// `S = MISSING` against a source whose earlier offsets are multibyte (the
	// é rule) and whose terminators are not LF: the diagnostic span must still
	// slice exactly the original bytes of `MISSING`, with no off-by-one from
	// terminator or multibyte arithmetic.
	for form in ["\u{2028}", "\r\n", "\u{0085}", "\u{000B}"] {
		let source = joined(&["lexer", "\"é\"", "parser", "axiom E", "E = MISSING"], form, true);
		let err = compile(&source).expect_err("MISSING is neither declared nor emitted");
		match &err.kind {
			CombinedSourceErrorKind::Parser(error) => {
				assert_eq!(
					error.kind,
					GrammarSourceErrorKind::UndefinedReference("MISSING".to_string()),
					"form {form:?}"
				);
				let at = source.find("MISSING").unwrap();
				assert_eq!(error.span.start, at, "form {form:?}: the span starts at MISSING");
				assert!(source.is_char_boundary(error.span.start));
				assert!(source.is_char_boundary(error.span.end));
				assert_eq!(&source[error.span.start..error.span.end], "MISSING", "form {form:?}");
			}
			other => panic!("expected a parser-section error, got {other:?}"),
		}
	}
}

#[test]
fn a_nonliteral_line_at_member_depth_terminates_the_group() {
	// The documented group-parser behaviour, unchanged by the shared line
	// model: an indented nonliteral line at member depth is not a member, the
	// group block ends there, and the declaration stands top-level. Pinned for
	// the standalone lexer-source unit under LF and non-LF terminators.
	for form in ["\n", "\u{000C}", "\u{0085}", "\r\n"] {
		let unit = joined(&["group G", "\t\"if\"", "\tNAME = [a-z]+", ""], form, false);
		let spec = parse_lexical_unit(&unit).unwrap_or_else(|e| panic!("form {form:?}: {e:?}"));
		let names: Vec<&str> =
			spec.rules().iter().filter_map(|rule| rule.provenance.as_deref()).collect();
		assert_eq!(
			names,
			["if", "NAME"],
			"form {form:?}: NAME stands top-level, the group ends at the nonliteral line"
		);
	}
	// End to end through the combined source with a non-LF terminator: the
	// group member emits its literal, the terminated declaration emits its own
	// terminal, and the parser links both identities. NAME avoids the literal
	// so the scanner needs no arbitration: this test pins group termination,
	// not conflict resolution.
	let form = "\u{000C}";
	let source = joined(
		&[
			"lexer",
			"group G",
			"\t\"if\"",
			"\tNAME = [0-9]+",
			"parser",
			"axiom S",
			"S = \"if\" NAME;",
			"",
		],
		form,
		false,
	);
	let language = compile(&source).expect("the FF-terminated combined source compiles");
	assert_eq!(language.emitted_terminals(), ["if", "NAME"]);
	let spec = language.lexical_spec().expect("the lexer section lowers");
	let names: Vec<&str> =
		spec.rules().iter().filter_map(|rule| rule.provenance.as_deref()).collect();
	assert_eq!(names, ["if", "NAME"], "the group member and the top-level declaration both survive");
	// No whitespace in the input: the fixture carries no skip rule, and this
	// test pins group termination, not scanning ergonomics.
	assert_eq!(
		scan(spec, "if42"),
		vec![
			(TerminalSymbol::terminal("if"), "if".to_string()),
			(TerminalSymbol::terminal("NAME"), "42".to_string()),
		]
	);
	let mut stream = FixedTokens::new(&["if", "NAME"]);
	language.parser().parse(&mut stream).expect("the linked grammar parses");
}
