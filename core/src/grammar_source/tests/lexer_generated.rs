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
	"axiom S; S = @value A?; A = \"x\";",
	"axiom S; S = @literal \"@key\";",
	"axiom S; S = (@first A | @second \"b\")+; A = \"a\";",
	"axiom S; S = \"a\\\"b\\nc\\td\";",
	"axiom S; S = \"héllo λ — 😀\";",
	// Non-ASCII whitespace separates tokens exactly like the handwritten lexer.
	"axiom S;\u{00A0}\u{2000}\t\nS = \u{3000}\"a\"\u{1680};",
	"axiom S; S = A | A; A = \"x\";",
	"axiom Style; terminal T; Style = T | \"{\" (T | \"}\")*;",
	// `#` line comments are trivia; `#` inside a string is literal content.
	"# leading\naxiom S; S = \"x\";",
	"axiom S; # between\nS = \"x\";",
	"axiom S; S = \"x\"; # trailing",
	"axiom S; # note\nS = \"#\";",
	"# one\n# two\naxiom S; S = \"x\";",
	"axiom S\r\nS =\r\n  \"x\"\r\n  | \"y\"",
	"axiom S\u{2028}S = \"x\"",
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
fn generated_and_handwritten_agree_on_hash_comments() {
	// Both independently implemented lexical routes must describe the same
	// commented language: token streams (kind + exact original-source span) agree
	// across comment placements, Unicode contents, the full newline-terminator
	// set, CRLF, EOF-without-newline, and `#` inside a quoted string.
	let plan = generated_plan();
	let cases = [
		"# only",
		"#",
		"# leading\naxiom S; S = \"x\";",
		"axiom S; # between\nS = \"x\";",
		"axiom S; S = \"x\"; # trailing",
		"# one\n# two\n# three\naxiom S;",
		"# c\nA",
		"# c\rA",
		"# c\r\nA",
		"# c\u{000B}A", // VT
		"# c\u{000C}A", // FF
		"# c\u{0085}A", // NEL
		"# c\u{2028}A", // LINE SEPARATOR
		"# c\u{2029}A", // PARAGRAPH SEPARATOR
		"# λλ ☃\nA",
		"axiom S; S = \"#\";", // `#` inside a string is literal content
		"axiom S; # note\nS = \"x\";",
	];
	for source in cases {
		let generated = generated_tokens(source, &plan);
		let handwritten = handwritten_tokens(source);
		assert_eq!(generated, handwritten, "comment token mismatch for {source:?}");
	}
}

#[test]
fn hash_comment_newline_terminators_advance_over_original_bytes() {
	// A comment ends before any Unicode newline; the next token starts at the
	// true byte offset after that newline, identically on both paths.
	let plan = generated_plan();
	let newlines: &[char] =
		&['\u{000A}', '\u{000B}', '\u{000C}', '\u{000D}', '\u{0085}', '\u{2028}', '\u{2029}'];
	for nl in newlines {
		let source = format!("# c{nl}A");
		let expected_start = 3 + nl.len_utf8();
		for (label, tokens) in [
			("generated", generated_tokens(&source, &plan)),
			("handwritten", handwritten_tokens(&source)),
		] {
			let token = tokens.iter().find(|token| matches!(token.kind, TokenKind::Ident(_))).unwrap();
			assert!(matches!(&token.kind, TokenKind::Ident(v) if v == "A"), "{label} {nl:?}: {token:?}");
			assert_eq!(
				token.span,
				Span { start: expected_start, end: expected_start + 1 },
				"{label} newline {nl:?}"
			);
		}
	}
	// CRLF is one logical newline after the comment: the token follows both.
	let source = "# c\r\nA";
	let expected_start = 5;
	for token in [
		generated_tokens(source, &plan)
			.into_iter()
			.find(|token| matches!(token.kind, TokenKind::Ident(_)))
			.unwrap(),
		handwritten_tokens(source)
			.into_iter()
			.find(|token| matches!(token.kind, TokenKind::Ident(_)))
			.unwrap(),
	] {
		assert_eq!(token.kind, TokenKind::Ident("A".into()));
		assert_eq!(token.span, Span { start: expected_start, end: expected_start + 1 });
	}
}

#[test]
fn malformed_annotation_after_comment_reports_the_same_exact_byte_span() {
	// `@` is now grammar punctuation; a lone annotation introducer must reach
	// the shared parser and retain its exact UTF-8 location on both token paths.
	let plan = generated_plan();
	let source = "# λλ ☃\n@";
	let gen = generated_parse(source, &plan).unwrap_err();
	let hand = super::super::parse_and_resolve(source).unwrap_err();
	assert_eq!(gen, hand);
	assert_eq!(gen.kind, GrammarSourceErrorKind::ExpectedDeclaration);
	// `#`(0) ` `(1) `λ`(2-3) `λ`(4-5) ` `(6) `☃`(7-9) `\n`(10) `@`(11)
	assert_eq!(gen.span, Span { start: 11, end: 12 });
}

#[test]
fn generated_layout_partition_matches_char_is_whitespace_exactly() {
	let plan = generated_plan();
	// Probe each scalar by scanning `{c}X`: horizontal whitespace is skipped and
	// line terminators are retained. Compare both decisions with the handwritten
	// oracle and Rust's complete `char::is_whitespace` set.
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
		let is_newline = matches!(
			c,
			'\u{000A}' | '\u{000B}' | '\u{000C}' | '\u{000D}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
		);
		if is_newline {
			assert!(
				matches!(gen_first, Ok(Token { kind: TokenKind::Newline, span })
				if span == Span { start: 0, end: c.len_utf8() }),
				"newline {c:?}"
			);
		} else {
			let is_skipped = matches!(gen_first, Ok(Token { kind: TokenKind::Ident(v), span })
				if v == "X" && span.start == c.len_utf8());
			assert_eq!(is_skipped, c.is_whitespace(), "horizontal whitespace {c:?}");
		}
	}
}

#[test]
fn generated_and_handwritten_share_layout_parsing_for_every_newline_form() {
	let plan = generated_plan();
	for newline in ["\n", "\u{000b}", "\u{000c}", "\r", "\u{0085}", "\u{2028}", "\u{2029}", "\r\n"] {
		let source = format!("# λ{newline}axiom Root{newline}Root ={newline}  \"é\"{newline}  | \"x\"");
		let hand = super::super::parse_and_resolve(&source).unwrap();
		let generated = generated_parse(&source, &plan).unwrap();
		assert_eq!(generated, hand, "layout parity for {newline:?}");
	}
}

#[test]
fn every_logical_newline_is_deliberately_forbidden_inside_strings_on_both_paths() {
	let plan = generated_plan();
	for newline in ["\n", "\u{000b}", "\u{000c}", "\r", "\u{0085}", "\u{2028}", "\u{2029}", "\r\n"] {
		let source = format!("axiom Root\nRoot = \"left{newline}right\"");
		let hand = super::super::parse_and_resolve(&source)
			.expect_err("handwritten path rejects newline in string");
		let generated =
			generated_parse(&source, &plan).expect_err("generated path rejects newline in string");
		assert_eq!(hand.kind, GrammarSourceErrorKind::NewlineInString, "{newline:?}");
		assert!(
			matches!(generated.kind, GrammarSourceErrorKind::InvalidCharacter(_)),
			"generated scanner rejects the same source-language exclusion for {newline:?}: {generated:?}"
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
	"axiom S S = \"x\"",              // horizontal space is not a separator
	"axiom S; S = A | ;",             // empty alternative
	"axiom S; terminal S;",           // collision
	"axiom S; S = \"x\"; S = \"y\";", // duplicate rule
	"axiom S; S = @;",                // missing role name
	"axiom S; S = @key;",             // role without an atomic target
	"axiom S; S = @key (A);",         // composite targets are not roles
	"axiom S; S = @x A @x A;",        // duplicate owner-local role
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
	for source in ["λ", "// comment", "\"unterminated", "\"\\q\"", "\"\n"] {
		let _ = super::super::parse_and_resolve(source).expect_err("handwritten rejects");
		let gen = generated_parse(source, &plan).expect_err("generated rejects");
		assert!(
			matches!(gen.kind, GrammarSourceErrorKind::InvalidCharacter(_)),
			"{source:?} generated must reject lexically"
		);
	}
	// Plain invalid characters are identical across paths (same scalar + span).
	for (source, kind) in [("λ", GrammarSourceErrorKind::InvalidCharacter('λ'))] {
		let hand = super::super::parse_and_resolve(source).unwrap_err();
		let gen = generated_parse(source, &plan).unwrap_err();
		assert_eq!(gen, hand, "{source:?}");
		assert_eq!(hand.kind, kind);
		let expected_span = Span { start: 0, end: source.chars().next().unwrap().len_utf8() };
		assert_eq!(hand.span, expected_span);
		assert_eq!(gen.span, expected_span);
	}
}

/// The raw spellings the generated scanner used to be built from, kept here and nowhere
/// else as the reference side of the differential witness below. They are not read by the
/// implementation; their only job is to make "the same language, before and after" a
/// comparison instead of a reading of two notations.
const RAW_HORIZONTAL_WS: &str =
	r"[\u{0009}\u{0020}\u{00A0}\u{1680}\u{2000}-\u{200A}\u{202F}\u{205F}\u{3000}]+";
const RAW_NEWLINE: &str = r"\r\n|[\u{000A}\u{000B}\u{000C}\u{000D}\u{0085}\u{2028}\u{2029}]";
const RAW_COMMENT: &str = r"#(?:[^\u{000A}\u{000B}\u{000C}\u{000D}\u{0085}\u{2028}\u{2029}])*";
const RAW_IDENT: &str = r"[A-Za-z_][A-Za-z0-9_]*";
const RAW_STRING: &str =
	r#""(?:[^"\\\u{000A}\u{000B}\u{000C}\u{000D}\u{0085}\u{2028}\u{2029}]|\\["\\nrt])*""#;

/// The pre-migration specification: same vocabulary, same keyword dominance, raw patterns
/// where the native expressions now stand.
fn raw_pattern_lexical_spec() -> LexicalSpec {
	let mut b = LexicalSpec::builder();
	let axiom = b.emit_literal("axiom", "axiom");
	let terminal = b.emit_literal("terminal", "terminal");
	for punct in ["=", ";", "|", "(", ")", "?", "*", "+", "@"] {
		b.emit_literal(punct, punct);
	}
	b.emit_regex(RAW_NEWLINE, "NEWLINE");
	let ident = b.emit_regex(RAW_IDENT, "IDENT");
	b.emit_regex(RAW_STRING, "STRING");
	b.skip_regex(RAW_HORIZONTAL_WS);
	b.skip_regex(RAW_COMMENT);
	b.dominates(axiom, ident);
	b.dominates(terminal, ident);
	b.build()
}

/// Tokens as they actually come out, including the error that ends a stream. The existing
/// helpers unwrap because their fixtures are valid; this one must keep failures, because a
/// rule whose language shrank is exactly a stream that ends early.
fn stream<T: TokenStream>(lexer: &mut T) -> Vec<Result<Token, GrammarSourceError>> {
	let mut out = Vec::new();
	loop {
		let token = lexer.next();
		let done = match &token {
			Ok(token) => matches!(token.kind, TokenKind::Eof),
			Err(_) => true,
		};
		out.push(token);
		if done {
			return out;
		}
	}
}

fn words(alphabet: &[char], max_len: usize) -> Vec<String> {
	let mut frontier = vec![String::new()];
	let mut out = Vec::new();
	for _ in 0..max_len {
		let mut next = Vec::new();
		for prefix in &frontier {
			for c in alphabet {
				let mut word = prefix.clone();
				word.push(*c);
				out.push(word.clone());
				next.push(word);
			}
		}
		frontier = next;
	}
	out
}

#[test]
fn native_rule_spellings_accept_exactly_what_the_raw_patterns_accepted() {
	// Two scanners over two specifications of the same vocabulary, compared on every
	// observable the adapter hands downstream: token kind, exact source span, decoded
	// semantic value, and the error that ends the stream. A dropped whitespace member, a
	// newline alternative that lost NEL, an identifier tail missing `_`, a comment that
	// swallows its terminator and a string class narrowed by one scalar each produce a
	// differing stream here rather than a narrower language nobody notices until a grammar
	// fails to parse.
	let raw = GlobalScannerPlan::build_default(&raw_pattern_lexical_spec())
		.expect("the raw specification compiles");
	let native = generated_plan();

	let mut sources: Vec<String> = VALID.iter().map(|source| (*source).to_string()).collect();
	sources.extend(
		[
			"axiom S; S = \"x\"; # trailing comment at EOF",
			"# unterminated comment to EOF",
			"axiom\u{0}S;",
			"S\u{200b}=;",
			"axiomatic S;",
			"terminalX;",
			"_9 = ;",
			"ident_1x;",
			"\"unclosed",
			"\"bad\\x\"",
			"\"\\\"\"",
			"\"a\\\\\" \"b\"",
			"\"a\rb\"",
			"\"\u{1F600}\\t\"",
			"@@??**",
			"\r\r\n\n\u{2028}",
			"axiom S; S = \"h\u{e9}llo\";",
		]
		.map(str::to_string),
	);
	sources.extend(words(&['a', '_', '=', ';', '#', '"', '\\', ' ', '\n'], 4));
	sources.extend(words(&['"', '\\', 'n', 'a'], 5));
	for source in &sources {
		let native_stream = stream(&mut GeneratedLexer::new(source, &native));
		let raw_stream = stream(&mut GeneratedLexer::new(source, &raw));
		assert_eq!(native_stream, raw_stream, "native and raw spellings differ for {source:?}");
	}
}

#[test]
fn the_string_escape_set_stays_the_five_enumerated_escapes() {
	// The escape alternation is an enumeration, not `\\.`: a permissive escape would let
	// `\x` into a string token whose value the adapter then has to invent. The accepted five
	// are compared token-for-token with the handwritten oracle, which is implemented
	// independently of the scanner; the rejected ones are compared as shared rejection, for
	// the reason stated inside the loop.
	let plan = generated_plan();
	for escape in ['"', '\\', 'n', 'r', 't'] {
		let source = format!("axiom Root\nRoot = \"a\\{escape}b\"");
		assert_eq!(
			stream(&mut GeneratedLexer::new(&source, &plan)),
			stream(&mut Lexer::new(&source)),
			"the escape sequence `\\{escape}` must stay a lexable string content"
		);
	}
	for escape in ['a', 'x', '0', '/', 'b', 'f', 'u'] {
		let source = format!("axiom Root\nRoot = \"\\{escape}\"");
		let generated = stream(&mut GeneratedLexer::new(&source, &plan));
		assert!(
			generated.iter().any(Result::is_err),
			"`\\{escape}` is not a grammar-source escape and must not tokenize as one: {generated:?}"
		);
		// Rejection is shared with the oracle; the error *identity* is not, deliberately. The
		// scanner cannot match the string token at all, so it fails at the opening quote with
		// `InvalidCharacter`, while the handwritten lexer walks into the token and reports
		// `UnsupportedEscape` at the escape itself — the same asymmetry
		// `every_logical_newline_is_deliberately_forbidden_inside_strings_on_both_paths`
		// records for a newline inside a string. Demanding equality here would ask the
		// generated path to invent the value channel it deliberately does not have.
		let handwritten = stream(&mut Lexer::new(&source));
		assert!(
			handwritten.iter().any(Result::is_err),
			"the oracle must reject `\\{escape}` as well: {handwritten:?}"
		);
	}
}
