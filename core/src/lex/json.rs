//! JSON as a real-language workload for the generated scanner.
//!
//! JSON is the first substantial conventional-lexer falsification workload for
//! the generated scanner. The same valid JSON source is tokenized by both:
//!
//! - the independent handwritten [`JsonLexer`](crate::lexer::json::JsonLexer)
//!   (an oracle over the semantics it shares), and
//! - a generated [`GlobalScanner`](crate::lex::GlobalScanner) built from a programmatic [`LexicalSpec`]
//!   ([`json_lexical_spec`]),
//!
//! and their shared observable contracts are compared. The complete JSON text
//! is then run end-to-end through the canonical ELR(1)/`JsonValue`
//! composition shared with the handwritten path.
//!
//! This keeps JSON-specific concerns out of generic scanner semantics: the
//! `LexicalSpec` is plain authored input, and the JSON token languages need no
//! equal-endpoint arbitration, so the static plan validation demonstrates
//! determinism naturally rather than through manufactured rule precedence.

use crate::lex::spec::LexicalSpec;

/// JSON whitespace is exactly space, tab, LF, and CR per RFC 8259.
///
/// Deliberately **not** the generic `\s`, which would also match other Unicode
/// whitespace and widen the accepted language beyond JSON.
const WHITESPACE_RE: &str = r"[ \t\n\r]+";

/// The complete JSON number language, including optional sign, fraction, and
/// exponent.
///
/// `0|[1-9][0-9]*` (rather than a bare `[0-9]+`) rejects leading-zero forms:
/// `01` is not one valid JSON number but the prefix `0`. This matches the
/// grammar exactly and the valid-number witnesses exercised against the
/// handwritten lexer.
const NUMBER_RE: &str = r"-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?";

/// A JSON quoted string.
///
/// The unescaped character class `[^"\\\x00-\x1F]` excludes the quote,
/// backslash, and the ASCII control characters, so an unescaped control is not
/// swallowed into a string. Escapes are enumerated exactly — backslash
/// followed by `"` `\` `/` `b` `f` `n` `r` `t`, or `u[0-9A-Fa-f]{4}` — rather
/// than a permissive `\\.`, so a malformed escape like `\x` cannot be accepted
/// as part of a string. `[0-9A-Fa-f]{4}` accepts any four hex digits including
/// unpaired UTF-16 surrogate values (`\uD834`); decoding those code units
/// remains downstream semantic/value work, not lexical acceptance.
const STRING_RE: &str = r#""(?:[^"\\\x00-\x1F]|\\["\\/bfnrt]|\\u[0-9A-Fa-f]{4})*""#;

/// Builds the JSON lexical specification programmatically.
///
/// Terminal names match the JSON grammar's terminal vocabulary: the six
/// punctuation tokens, the three literal names, `STRING`, and `NUMBER`, plus
/// JSON whitespace as a `Skip` rule. No two JSON token languages accept the
/// same maximal lexeme, so the specification is globally deterministic without
/// any explicit dominance declarations.
fn json_lexical_spec() -> LexicalSpec {
	let mut b = LexicalSpec::builder();
	for punct in ["{", "}", "[", "]", ",", ":"] {
		b.emit_literal(punct, punct);
	}
	for literal in ["true", "false", "null"] {
		b.emit_literal(literal, literal);
	}
	b.emit_regex(NUMBER_RE, "NUMBER");
	b.emit_regex(STRING_RE, "STRING");
	b.skip_regex(WHITESPACE_RE);
	b.build()
}

#[cfg(test)]
mod tests {
	use super::json_lexical_spec;
	use crate::json;
	use crate::lex::GlobalScanner;
	use crate::lex::plan::GlobalScannerPlan;
	use crate::lex::spec::{LexicalRuleId, LexicalSpec};
	use crate::lexer::json::JsonLexer;
	use crate::pilot::token::TargetSpan;
	use crate::pilot::types::{NoTokenCause, TokenSource};

	/// Valid JSON covering the requested number/string/escape/surrogate/whitespace
	/// shapes and top-level scalars, arrays, and objects.
	const VALID: &[&str] = &[
		"null",
		"true",
		"false",
		"0",
		"-0",
		"42",
		"-42",
		"3.14159",
		"-0.125E+9",
		"6.022e23",
		"1E400",
		"0.000001",
		"-1.25E-10",
		"\"\"",
		"\"hello world\"",
		"\"München — 日本語 — 😀\"",
		"\"Sh\\\"en\"",
		"\"tab\\t newline\\n\"",
		"\"\\\\backslash \\/slash\"",
		"\"\\u0061 hex\"",
		"\"\\uD834\\uDD1E surrogate pair\"",
		"\"lone \\uDEAD surrogate\"",
		"[]",
		"{}",
		"[1, 2, 3]",
		"[true, null, []]",
		"[{\"a\": 1}, [1, 2], \"s\"]",
		"{\"a\": 1}",
		"{\"a\": 1, \"b\": [1, 2], \"c\": {\"d\": null}}",
		"{\"dup\": 1, \"dup\": 2}",
		"\t{\r\n  \"numbers\": [0, -2.5e3, 6.022E-10],\n  \"esc\": \"\\u0041\\uD834\"\n}\t",
		" 42 ",
		"\n\r\t \"x\" \n",
	];

	const SHOWCASE: &str = include_str!("../../tests/fixtures/json/valid/showcase.json");

	fn token_stream(tokens: &mut dyn TokenSource) -> Vec<(String, TargetSpan)> {
		let mut out = Vec::new();
		while let Some(symbol) = tokens.peek() {
			let span = tokens.token_span().expect("peek returned a token");
			out.push((symbol.name().to_string(), span));
			tokens.bump();
		}
		out
	}

	/// Returns the id of the emit rule whose terminal name equals `name`.
	fn rule_emitting(spec: &LexicalSpec, name: &str) -> LexicalRuleId {
		spec
			.rules()
			.iter()
			.find(|r| r.disposition.name() == Some(name))
			.unwrap_or_else(|| panic!("no emit rule for terminal {name:?}"))
			.id
	}

	#[test]
	fn json_spec_is_globally_deterministic_without_dominance() {
		let plan = GlobalScannerPlan::build_default(&json_lexical_spec()).expect("JSON spec builds");
		// The JSON token languages do not overlap on any maximal lexeme, so the
		// static check needs no explicit dominance and nothing is never-selected.
		assert!(
			plan.validation().never_selected.is_empty(),
			"every JSON rule must be selectable: {:?}",
			plan.validation().never_selected
		);
	}

	#[test]
	fn generated_and_handwritten_agree_on_token_streams_for_valid_json() {
		let plan = GlobalScannerPlan::build_default(&json_lexical_spec()).unwrap();
		for source in VALID.iter().copied().chain(std::iter::once(SHOWCASE)) {
			let mut manual = JsonLexer::new(source);
			let mut generated = GlobalScanner::new(source, &plan);
			let manual_tokens = token_stream(&mut manual);
			let generated_tokens = token_stream(&mut generated);
			assert_eq!(generated_tokens, manual_tokens, "token stream mismatch for {source:?}");
			// Identical spans over the identical source imply identical lexemes;
			// exact number/string lexemes are asserted separately through the
			// value path.
			for (_, span) in &generated_tokens {
				assert!(!span.is_empty(), "every emitted token spans source text");
			}
			// Both reach genuine end-of-input (no trailing lexical failure).
			assert_eq!(manual.no_token_cause(), NoTokenCause::EndOfInput, "manual {source:?}");
			assert_eq!(generated.no_token_cause(), NoTokenCause::EndOfInput, "generated {source:?}");
			assert_eq!(manual.eof_location(), Some(TargetSpan::point(source.len())));
			assert_eq!(generated.eof_location(), Some(TargetSpan::point(source.len())));
		}
	}

	#[test]
	fn generated_and_handwritten_agree_transactionally() {
		let plan = GlobalScannerPlan::build_default(&json_lexical_spec()).unwrap();
		// Whitespace-heavy with inter-token and trailing whitespace exercises
		// skip, repeated peek non-consumption, commit advancement, and
		// trailing-skip EOF.
		let source = "  \"a\"\t: 12 \n [ true , null ]   ";
		let mut manual = JsonLexer::new(source);
		let mut generated = GlobalScanner::new(source, &plan);
		loop {
			let m = manual.peek();
			assert_eq!(m, generated.peek(), "peek identity at offset {}", manual.offset());
			// peek is stable and non-consuming.
			assert_eq!(manual.peek(), m);
			assert_eq!(generated.peek(), generated.peek());
			assert_eq!(manual.offset(), generated.offset(), "committed offsets align pre-bump");
			match m {
				None => break,
				Some(_) => {
					assert_eq!(manual.token_span(), generated.token_span());
					manual.bump();
					generated.bump();
					assert_eq!(manual.offset(), generated.offset(), "committed offsets align post-bump");
				}
			}
		}
		assert_eq!(manual.no_token_cause(), generated.no_token_cause());
		assert_eq!(manual.eof_location(), generated.eof_location());
		// The committed offset is a token boundary; trailing skip does not consume
		// it further (mirrors the handwritten lexer).
		assert_eq!(generated.offset(), manual.offset());
	}

	#[test]
	fn generated_scanner_selects_expected_authored_rules() {
		let spec = json_lexical_spec();
		let plan = GlobalScannerPlan::build_default(&spec).unwrap();
		let true_id = rule_emitting(&spec, "true");
		let number_id = rule_emitting(&spec, "NUMBER");
		let string_id = rule_emitting(&spec, "STRING");

		let s = GlobalScanner::new("true", &plan);
		assert_eq!(s.current_rule(), Some(true_id));
		let n = GlobalScanner::new("123", &plan);
		assert_eq!(n.current_rule(), Some(number_id));
		let st = GlobalScanner::new("\"x\"", &plan);
		assert_eq!(st.current_rule(), Some(string_id));

		// Whitespace is a Skip rule: it participates and consumes but never
		// surfaces as a token with an authored emit rule.
		let ws = GlobalScanner::new("  ", &plan);
		assert_eq!(ws.peek(), None);
		assert_eq!(ws.current_rule(), None);
		assert_eq!(ws.no_token_cause(), NoTokenCause::EndOfInput);
	}

	#[test]
	fn generated_scanner_drives_json_value_composition_end_to_end() {
		let lowered = json::lowered_json_grammar().unwrap();
		let plan = GlobalScannerPlan::build_default(&json_lexical_spec()).unwrap();
		for source in VALID.iter().copied().chain(std::iter::once(SHOWCASE)) {
			let handwritten = json::parse(source).expect("handwritten accepts valid JSON");
			let mut scanner = GlobalScanner::new(source, &plan);
			let generated = json::parse_with_tokens(source, &lowered, &mut scanner)
				.expect("generated path accepts valid JSON");
			assert_eq!(generated, handwritten, "value mismatch for {source:?}");
		}
	}

	#[test]
	fn generated_value_preserves_lossless_string_and_number_semantics() {
		let lowered = json::lowered_json_grammar().unwrap();
		let plan = GlobalScannerPlan::build_default(&json_lexical_spec()).unwrap();
		let source = r#"{
			"num": -0.1200E+4,
			"pair": "\uD834\uDD1E",
			"db": "\u0061",
			"lone": "\uDEAD"
		}"#;
		let mut scanner = GlobalScanner::new(source, &plan);
		let crate::json::JsonValue::Object(members) =
			json::parse_with_tokens(source, &lowered, &mut scanner).unwrap()
		else {
			panic!("object expected")
		};
		let members: &[(crate::json::JsonString, crate::json::JsonValue)] = &members;
		assert_eq!(members.len(), 4);
		// Exact number lexeme and exact escaped string lexemes + decoded code units.
		let crate::json::JsonValue::Number(number) = &members[0].1 else { panic!("number") };
		assert_eq!(number.lexeme(), "-0.1200E+4");
		let crate::json::JsonValue::String(pair) = &members[1].1 else { panic!("string") };
		assert_eq!(pair.lexeme(), r#""\uD834\uDD1E""#);
		assert_eq!(pair.utf16(), &[0xD834, 0xDD1E]);
		let crate::json::JsonValue::String(db) = &members[2].1 else { panic!("string") };
		assert_eq!(db.decoded().unwrap(), "a");
		// Escaped unpaired surrogate preserved (interop policy stays downstream).
		let crate::json::JsonValue::String(lone) = &members[3].1 else { panic!("string") };
		assert_eq!(lone.utf16(), &[0xDEAD]);
	}

	/// (source, terminology note) — malformed inputs for which both the
	/// handwritten and the generated path reject, intentionally at different
	/// lexical/syntactic boundaries.
	const MALFORMED: &[(&str, &str)] = &[
		(
			"01",
			"leading zero: handwritten Lexical(InvalidNumber); generated tokenizes 0 then 1 -> parser rejects",
		),
		("-", "incomplete number: handwritten InvalidNumber; generated no-match at '-'"),
		(
			"1.",
			"incomplete fraction: handwritten InvalidNumber; generated tokenizes 1 then no-match at '.'",
		),
		(
			"1e",
			"incomplete exponent: handwritten InvalidNumber; generated tokenizes 1 then no-match at 'e'",
		),
		("+1", "plus sign: handwritten UnexpectedCharacter; generated no-match at '+'"),
		("tru", "incomplete literal: handwritten InvalidLiteral; generated no-match at 't'"),
		("True", "case-sensitive literal: handwritten InvalidLiteral; generated no-match"),
		("NaN", "not a JSON literal: handwritten InvalidLiteral; generated no-match"),
		(
			"\"unterminated",
			"unterminated string: handwritten UnterminatedString; generated no-match at '\"'",
		),
		("\"\\x\"", "malformed escape: handwritten InvalidEscape; generated no-match at '\"'"),
		(
			"\"\\u12\"",
			"malformed unicode escape: handwritten InvalidUnicodeEscape; generated no-match at '\"'",
		),
		(
			"\"line\nfeed\"",
			"unescaped control: handwritten UnescapedControl; generated no-match at '\"'",
		),
		("\u{FEFF}null", "leading BOM: handwritten UnexpectedCharacter; generated no-match"),
		("@", "unexpected char: handwritten UnexpectedCharacter; generated no-match at '@'"),
	];

	#[test]
	fn generated_and_handwritten_reject_malformed_json_with_intended_difference() {
		let lowered = json::lowered_json_grammar().unwrap();
		let plan = GlobalScannerPlan::build_default(&json_lexical_spec()).unwrap();
		for (source, note) in MALFORMED {
			// Handwritten richer taxonomy must keep rejecting (not weakened).
			let handwritten_err = json::parse(source).expect_err("handwritten must reject");
			assert!(
				matches!(handwritten_err, json::JsonError::Lexical(_) | json::JsonError::Syntax(_)),
				"{source:?}: {handwritten_err:?}"
			);
			// Generated path must also reject, at its own boundary.
			let mut scanner = GlobalScanner::new(source, &plan);
			let generated_err = json::parse_with_tokens(source, &lowered, &mut scanner)
				.expect_err("generated path must reject");
			assert!(
				matches!(generated_err, json::JsonError::Syntax(_)),
				"{source:?} ({note}) -> {generated_err:?}"
			);
		}
	}

	#[test]
	fn generated_no_match_spans_follow_the_lex1_contract() {
		let plan = GlobalScannerPlan::build_default(&json_lexical_spec()).unwrap();
		// After a valid number, a 4-byte emoji is unmatched; the no-match span
		// must cover the full scalar, not an interior byte.
		let mut s = GlobalScanner::new("12😀", &plan);
		assert_eq!(s.peek(), Some(crate::pilot::token::TerminalSymbol::terminal("NUMBER")));
		s.bump();
		assert_eq!(s.peek(), None);
		assert_eq!(
			s.no_token_cause(),
			NoTokenCause::LexicalFailure { span: Some(TargetSpan::new(2, 6)) }
		);
		// An unexpected 1-byte char: no-match span is exactly that char.
		let t = GlobalScanner::new("@", &plan);
		assert_eq!(t.peek(), None);
		assert_eq!(
			t.no_token_cause(),
			NoTokenCause::LexicalFailure { span: Some(TargetSpan::new(0, 1)) }
		);
	}
}
