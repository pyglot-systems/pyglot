//! Generated-scanner grammar-source differential evidence.
//!
//! The same grammar source is processed by the handwritten [`Lexer`] (the
//! independent oracle) and by a generated [`GeneratedLexer`] backed by a
//! [`GlobalScanner`](crate::lex::GlobalScanner) built from a programmatic [`LexicalSpec`]. The shared
//! results are compared at the token, parsed/resolved-snapshot, and (for a
//! representative grammar) lowered/ELR levels, proving the generated scanner
//! composes with the existing frontend without widening the generic scanner or
//! reimplementing the handwritten lexer.

use super::super::error::{GrammarSourceError, GrammarSourceErrorKind};
use super::super::lexer::{Lexer, Token, TokenKind, TokenStream};
use super::super::lexer_generated::{GeneratedLexer, grammar_source_lexical_spec};
use super::super::parser::parse_and_resolve_with;
use super::super::resolve::ValidatedGrammarSource;
use super::super::span::Span;

use crate::lex::GlobalScanner;
use crate::lex::plan::GlobalScannerPlan;
use crate::lex::spec::{LexicalRuleId, LexicalSpec};

const JSON_GRAMMAR: &str = include_str!("../../../tests/fixtures/json/json.pyglot");

/// Valid grammar-source witnesses covering grouping, alternatives, sequences,
/// `?`/`*`/`+`, recursion, named + literal terminals, escapes, Unicode string
/// content, non-ASCII whitespace boundaries, declaration order, and duplicates.
const VALID: &[&str] = &[
	"axiom S; S = \"x\";",
	"S = \"x\"; axiom S;",
	"axiom S; terminal T; terminal U; S = T | U | \"x\";",
	"axiom S; S = (\"a\" | \"b\") \"c\";",
	"axiom S; S = A A? A* A+; A = \"a\";",
	"axiom S; S = \"(\" S \")\" | \"x\";",
	"axiom S; S = A; A = \"x\";",
	"axiom S; terminal NUMBER; S = NUMBER | \"+\";",
	"axiom S; S = \"a\\\"b\\nc\\td\";",
	"axiom S; S = \"héllo λ — 😀\";",
	// Non-ASCII whitespace separates tokens exactly like the handwritten lexer.
	"axiom S;\u{00A0}\u{2000}\t\nS = \u{3000}\"a\"\u{1680};",
	"axiom S; S = A | A; A = \"x\";",
	"axiom Style; terminal T; Style = T | \"{\" (T | \"}\")*;",
];

fn rule_emitting(spec: &LexicalSpec, name: &str) -> LexicalRuleId {
	spec
		.rules()
		.iter()
		.find(|r| r.disposition.name() == Some(name))
		.unwrap_or_else(|| panic!("no emit rule for terminal {name:?}"))
		.id
}

fn generated_plan() -> GlobalScannerPlan {
	GlobalScannerPlan::build_default(&grammar_source_lexical_spec())
		.expect("grammar-source generated plan must be deterministic")
}

fn generated_tokens<'a>(source: &'a str, plan: &'a GlobalScannerPlan) -> Vec<Token> {
	let mut lexer = GeneratedLexer::new(source, plan);
	let mut out = Vec::new();
	loop {
		let token = lexer.next().expect("valid grammar source tokenizes");
		let eof = matches!(token.kind, TokenKind::Eof);
		out.push(token);
		if eof {
			break;
		}
	}
	out
}

fn handwritten_tokens(source: &str) -> Vec<Token> {
	let mut lexer = Lexer::new(source);
	let mut out = Vec::new();
	loop {
		let token = lexer.next().expect("valid grammar source tokenizes");
		let eof = matches!(token.kind, TokenKind::Eof);
		out.push(token);
		if eof {
			break;
		}
	}
	out
}

fn generated_parse<'a>(
	source: &'a str,
	plan: &'a GlobalScannerPlan,
) -> Result<ValidatedGrammarSource, GrammarSourceError> {
	parse_and_resolve_with(GeneratedLexer::new(source, plan))
}

#[test]
fn generated_and_handwritten_agree_on_token_streams_for_valid_grammar() {
	let plan = generated_plan();
	for source in VALID.iter().copied().chain([JSON_GRAMMAR]) {
		let generated = generated_tokens(source, &plan);
		let handwritten = handwritten_tokens(source);
		assert_eq!(generated, handwritten, "token stream mismatch for {source:?}");
		// Identical spans imply identical lexemes and decoded values.
		for token in &generated {
			assert!(token.span.start <= token.span.end, "{source:?}");
		}
	}
}

#[test]
fn generated_and_handwritten_agree_on_parsed_resolved_snapshot() {
	let plan = generated_plan();
	for source in VALID.iter().copied().chain([JSON_GRAMMAR]) {
		let handwritten = super::super::parse_and_resolve(source).unwrap();
		let generated = generated_parse(source, &plan).unwrap();
		assert_eq!(generated, handwritten, "validated source mismatch for {source:?}");
	}
}

#[test]
fn generated_plan_is_deterministic_with_explicit_keyword_dominance() {
	let spec = grammar_source_lexical_spec();
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	assert!(
		plan.validation().never_selected.is_empty(),
		"every grammar-source rule must be selectable: {:?}",
		plan.validation().never_selected
	);
	let axiom_id = rule_emitting(&spec, "axiom");
	let terminal_id = rule_emitting(&spec, "terminal");
	let ident_id = rule_emitting(&spec, "IDENT");

	// `axiom`/`terminal` are also identifier spellings; explicit dominance (not
	// declaration order) must select the keyword at the shared endpoint.
	assert_eq!(GlobalScanner::new("axiom", &plan).current_rule(), Some(axiom_id));
	assert_eq!(GlobalScanner::new("terminal", &plan).current_rule(), Some(terminal_id));
	// A non-keyword identifier selects the IDENT rule.
	assert_eq!(GlobalScanner::new("Ax", &plan).current_rule(), Some(ident_id));
	assert_eq!(GlobalScanner::new("_x9", &plan).current_rule(), Some(ident_id));
}

/// Every scalar for which Rust `char::is_whitespace()` is true (the handwritten
/// lexer's rule), plus a representative set of non-whitespace scalars.
const WHITESPACE_AND_NEIGHBOURS: &str = "\u{9}\u{A}\u{B}\u{C}\u{D}\u{20}\u{85}\u{A0}\u{1680}\u{2000}\u{2001}\u{2002}\u{2003}\u{2004}\u{2005}\u{2006}\u{2007}\u{2008}\u{2009}\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{0}\u{1F}\u{7F}\u{80}aZ_@λ☃😀\u{20AC}\u{FFFF}\u{10000}";

#[test]
fn generated_whitespace_matches_char_is_whitespace_exactly() {
	let plan = generated_plan();
	// Probe each scalar by scanning `{c}X`: the scanner skips `c` iff the first
	// token is IDENT "X" starting right after `c`. Compare that decision against
	// both the handwritten lexer and Rust's `char::is_whitespace`.
	for c in WHITESPACE_AND_NEIGHBOURS.chars() {
		let src = format!("{c}X");
		// Generated decision.
		let gen_first = GeneratedLexer::new(&src, &plan).next();
		// Handwritten decision (the oracle).
		let hand_first = Lexer::new(&src).next();
		assert_eq!(
			gen_first.as_ref().map(|t| t.kind.clone()),
			hand_first.as_ref().map(|t| t.kind.clone()),
			"generated/handwritten disagree on {c:?}"
		);
		// Pin the scalar set: whitespace is skipped (=> IDENT "X" at offset
		// c.len_utf8()), non-grammar non-whitespace is an invalid character.
		let is_skipped = matches!(gen_first, Ok(Token { kind: TokenKind::Ident(v), span })
			if v == "X" && span.start == c.len_utf8());
		assert_eq!(
			is_skipped,
			c.is_whitespace(),
			"generated whitespace diverges from char::is_whitespace for {c:?}"
		);
	}
}

#[test]
fn generated_path_drives_lowering_and_elr1_over_the_json_grammar() {
	// Representative end-to-end: both tokenizations of the same JSON grammar
	// lower identically and drive the canonical ELR(1) recognizer against a
	// shared target-input oracle (the handwritten JsonLexer).
	let plan = generated_plan();
	let handwritten = super::super::parse_and_resolve(JSON_GRAMMAR).unwrap();
	let generated = generated_parse(JSON_GRAMMAR, &plan).unwrap();
	let lower_hand = super::super::lower(&handwritten).unwrap();
	let lower_gen = super::super::lower(&generated).unwrap();

	let run = |lowered: &super::super::publish::LoweredGrammar, text: &str| -> bool {
		let mut lexer = crate::lexer::json::JsonLexer::new(text);
		super::super::source_pilot::recognize_source_elr1(lowered, &mut lexer).is_ok()
	};

	for (text, accepts) in [
		(r#"{"a": 1, "b": [true, null]}"#, true),
		("null", true),
		("42", true),
		(r#"{"a":}"#, false),
		("[1,]", false),
		("01", false),
	] {
		assert_eq!(run(&lower_hand, text), accepts, "handwritten {text:?}");
		assert_eq!(run(&lower_gen, text), accepts, "generated {text:?}");
	}
}

/// Syntax-level malformed inputs: because parsing is genuinely shared, both
/// paths must produce the exact same error (kind and span).
const SYNTAX_MALFORMED: &[&str] = &[
	"S = \"x\";",                     // no axiom
	"axiom S; S = (;",                // empty group
	"axiom S; S = \"x\"",             // missing semicolon
	"axiom S; S = A | ;",             // empty alternative
	"axiom S; terminal S;",           // collision
	"axiom S; S = \"x\"; S = \"y\";", // duplicate rule
];

/// Lexically-malformed inputs where the generated scanner may reject at a
/// different (conventional maximal-munch) boundary than the handwritten lexer.
#[test]
fn generated_and_handwritten_reject_malformed_and_share_syntax_errors() {
	let plan = generated_plan();

	// Shared parser: identical syntax errors on both paths.
	for source in SYNTAX_MALFORMED {
		let hand = super::super::parse_and_resolve(source).unwrap_err();
		let gen = generated_parse(source, &plan).unwrap_err();
		assert_eq!(gen, hand, "syntax error parity for {source:?}");
	}

	// Lexical malformed: both reject the same inputs; where the handwritten
	// lexer distinguishes richer malformed-token kinds, the generated scanner
	// reports the first unmatched scalar instead (an intentional boundary, not
	// a scanner defect). Invalid-character inputs agree exactly.
	for source in ["@", "λ", "// comment", "\"unterminated", "\"\\q\"", "\"\n"] {
		let _ = super::super::parse_and_resolve(source).expect_err("handwritten rejects");
		let gen = generated_parse(source, &plan).expect_err("generated rejects");
		assert!(
			matches!(gen.kind, GrammarSourceErrorKind::InvalidCharacter(_)),
			"{source:?} generated must reject lexically"
		);
	}
	// Plain invalid characters are identical across paths (same scalar + span).
	for (source, kind) in [
		("@", GrammarSourceErrorKind::InvalidCharacter('@')),
		("λ", GrammarSourceErrorKind::InvalidCharacter('λ')),
	] {
		let hand = super::super::parse_and_resolve(source).unwrap_err();
		let gen = generated_parse(source, &plan).unwrap_err();
		assert_eq!(gen, hand, "{source:?}");
		assert_eq!(hand.kind, kind);
		let expected_span = Span { start: 0, end: source.chars().next().unwrap().len_utf8() };
		assert_eq!(hand.span, expected_span);
		assert_eq!(gen.span, expected_span);
	}
}
