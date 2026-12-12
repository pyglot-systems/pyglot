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

use crate::lex::regular::RegularExpression;
use crate::lex::spec::LexicalSpec;

/// JSON whitespace: exactly space, tab, LF, and CR per RFC 8259.
///
/// Deliberately **not** generic whitespace — neither the `\s` habit nor a
/// `White_Space` property class — which would also match other Unicode spacing and
/// widen the accepted language beyond JSON. Members here are scalar *values*, so the
/// space is a class member by construction; the `.lex` surface's rule that whitespace
/// separates class elements is a property of the authored text and does not reach this
/// call, which is why the space is asserted in the tests rather than assumed.
fn whitespace() -> RegularExpression {
	RegularExpression::character_class([' ', '\t', '\n', '\r']).one_or_more()
}

/// The complete JSON number language: optional sign, integral part, optional fraction,
/// optional exponent.
///
/// The integral part is the union `0 | [1-9][0-9]*`, not `[0-9]+`, so a leading zero is
/// not part of one number: `01` lexes as the token `0` followed by `1`, and the parser
/// rejects the pair. That is the exact grammar, and it is what the witnesses against the
/// handwritten lexer exercise.
fn number() -> RegularExpression {
	let digit = RegularExpression::range('0', '9');
	RegularExpression::sequence([
		RegularExpression::literal("-").optional(),
		RegularExpression::alternation([
			RegularExpression::literal("0"),
			RegularExpression::sequence([
				RegularExpression::range('1', '9'),
				digit.clone().zero_or_more(),
			]),
		]),
		RegularExpression::sequence([RegularExpression::literal("."), digit.clone().one_or_more()])
			.optional(),
		RegularExpression::sequence([
			RegularExpression::character_class(['e', 'E']),
			RegularExpression::character_class(['+', '-']).optional(),
			digit.one_or_more(),
		])
		.optional(),
	])
}

/// A JSON quoted string.
///
/// The unescaped member class excludes the quote, the backslash and the ASCII controls
/// `\u{0}`–`\u{1F}`, so an unescaped control is never swallowed into a string. Escapes are
/// enumerated exactly — backslash followed by one of `"` `\` `/` `b` `f` `n` `r` `t`, or
/// `u` and exactly four hex digits — rather than as "backslash then anything", so a
/// malformed escape like `\x` cannot become part of a string. The four hex digits accept
/// any values, including unpaired UTF-16 surrogate code units such as `\uD834`; decoding
/// those is downstream value work, not lexical acceptance. The exact count is what makes
/// `"\u12"` not a token at all.
fn string() -> RegularExpression {
	let hex = RegularExpression::character_class([('0', '9'), ('A', 'F'), ('a', 'f')]);
	RegularExpression::sequence([
		RegularExpression::literal("\""),
		RegularExpression::alternation([
			RegularExpression::negated_character_class([('"', '"'), ('\\', '\\'), ('\u{0}', '\u{1F}')]),
			RegularExpression::sequence([
				RegularExpression::literal("\\"),
				RegularExpression::character_class(['"', '\\', '/', 'b', 'f', 'n', 'r', 't']),
			]),
			RegularExpression::sequence([RegularExpression::literal("\\u"), hex.repeat(4, Some(4))]),
		])
		.zero_or_more(),
		RegularExpression::literal("\""),
	])
}

/// Builds the JSON lexical specification programmatically.
///
/// Terminal names match the JSON grammar's terminal vocabulary: the six
/// punctuation tokens, the three literal names, `STRING`, and `NUMBER`, plus
/// JSON whitespace as a `Skip` rule. No two JSON token languages accept the
/// same maximal lexeme, so the specification is globally deterministic without
/// any explicit dominance declarations.
///
/// Crate-visible so the experimental scanner bridge can run its candidate
/// construction route against the same real authored specification the JSON
/// tests use, rather than a parallel fixture.
pub(crate) fn json_lexical_spec() -> LexicalSpec {
	let mut b = LexicalSpec::builder();
	for punct in ["{", "}", "[", "]", ",", ":"] {
		b.emit_literal(punct, punct);
	}
	for literal in ["true", "false", "null"] {
		b.emit_literal(literal, literal);
	}
	b.emit(number(), "NUMBER");
	b.emit(string(), "STRING");
	b.skip(whitespace());
	b.build()
}

#[cfg(test)]
mod tests {
	use super::{json_lexical_spec, number, string, whitespace};

	/// The rule spellings this specification used before it was authored natively,
	/// retained only as the reference side of the differential check below: each is the
	/// raw pattern the expression builders now reproduce, so the comparison — not a
	/// reading of the two spellings — is what licenses the migration.
	const WHITESPACE_RE: &str = r"[ \t\n\r]+";
	const NUMBER_RE: &str = r"-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?";
	const STRING_RE: &str = r#""(?:[^"\\\x00-\x1F]|\\["\\/bfnrt]|\\u[0-9A-Fa-f]{4})*""#;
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
		let plan = GlobalScannerPlan::build_default(&json_lexical_spec()).unwrap();
		for source in VALID.iter().copied().chain(std::iter::once(SHOWCASE)) {
			let handwritten = json::parse(source).expect("handwritten accepts valid JSON");
			let mut scanner = GlobalScanner::new(source, &plan);
			let generated =
				json::parse_with_tokens(source, &mut scanner).expect("generated path accepts valid JSON");
			assert_eq!(generated, handwritten, "value mismatch for {source:?}");
		}
	}

	#[test]
	fn generated_value_preserves_lossless_string_and_number_semantics() {
		let plan = GlobalScannerPlan::build_default(&json_lexical_spec()).unwrap();
		let source = r#"{
			"num": -0.1200E+4,
			"pair": "\uD834\uDD1E",
			"db": "\u0061",
			"lone": "\uDEAD"
		}"#;
		let mut scanner = GlobalScanner::new(source, &plan);
		let crate::json::JsonValue::Object(members) =
			json::parse_with_tokens(source, &mut scanner).unwrap()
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
			let generated_err =
				json::parse_with_tokens(source, &mut scanner).expect_err("generated path must reject");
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

	/// The observable a rule migration must not change: which tokens the scanner
	/// selects, at which spans, and how the stream ends.
	fn trace(plan: &GlobalScannerPlan, source: &str) -> (Vec<(String, TargetSpan)>, NoTokenCause) {
		let mut scanner = GlobalScanner::new(source, plan);
		let tokens = token_stream(&mut scanner);
		(tokens, scanner.no_token_cause())
	}

	/// Every non-empty word over `alphabet` of length at most `max_len`.
	fn words(alphabet: &[char], max_len: usize) -> Vec<String> {
		let mut words = vec![String::new()];
		for _ in 0..max_len {
			let width = words.len();
			for index in 0..width {
				for character in alphabet {
					let mut word = words[index].clone();
					word.push(*character);
					words.push(word);
				}
			}
		}
		words.remove(0);
		words
	}

	#[test]
	fn native_rule_spellings_accept_exactly_what_the_raw_patterns_accepted() {
		// Differential evidence rather than a reading of two spellings: the punctuation
		// and literal rules are identical on both sides by construction, and the three
		// rules that carry a language are paired — raw pattern against native expression
		// builder — and the two scanners compared on observables: token identity, token
		// spans, and the reason a stream ends. The corpus is every witness the JSON
		// workload already carries plus every short word over the alphabets those rules
		// discriminate on, so a stray `[0-9]+` integral part, a widened escape set, or a
		// whitespace class that lost its space shows up as a divergent token stream.
		let mut raw = LexicalSpec::builder();
		let mut native = LexicalSpec::builder();
		for punct in ["{", "}", "[", "]", ",", ":"] {
			raw.emit_literal(punct, punct);
			native.emit_literal(punct, punct);
		}
		for literal in ["true", "false", "null"] {
			raw.emit_literal(literal, literal);
			native.emit_literal(literal, literal);
		}
		raw.emit_regex(NUMBER_RE, "NUMBER");
		raw.emit_regex(STRING_RE, "STRING");
		raw.skip_regex(WHITESPACE_RE);
		native.emit(number(), "NUMBER");
		native.emit(string(), "STRING");
		native.skip(whitespace());
		let raw = GlobalScannerPlan::build_default(&raw.build()).expect("raw-pattern JSON spec builds");
		let native =
			GlobalScannerPlan::build_default(&native.build()).expect("native-rule JSON spec builds");

		let mut sources: Vec<String> = VALID.iter().map(|source| (*source).to_string()).collect();
		sources.push(SHOWCASE.to_string());
		sources.extend(MALFORMED.iter().map(|(source, _)| (*source).to_string()));
		sources.extend(
			[
				" ",
				"  \t\n\r  ",
				"\u{a0} 1",
				" 1",
				"1 ",
				"0",
				"00",
				"01",
				"10",
				"-0",
				"+0",
				".5",
				"-.5",
				"1.5",
				"1.",
				"1e",
				"1e5",
				"1E+5",
				"1e-",
				"0e0",
				"007",
				"--1",
				"1-1",
				"\"\"",
				"\"a\"",
				"\"\\b\"",
				"\"\\/\"",
				"\"\\\\\"",
				"\"\\\"\"",
				"\"\\u\"",
				"\"\\u0\"",
				"\"\\uFFFF\"",
				"\"a\\tb\"",
				"\"\u{1}\"",
				"\"\u{1f}\"",
				"\"\u{7f}\"",
				"\"{\"",
				"{}",
				"[1,,2]",
				"nul",
				"nulll",
				"TRUE",
			]
			.map(str::to_string),
		);
		sources.extend(words(&['0', '1', '.', 'e', '+', '-'], 4));
		sources.extend(words(&['"', '\\', 'u', '0', 'G'], 6));

		for source in &sources {
			assert_eq!(
				trace(&native, source),
				trace(&raw, source),
				"the native rules diverge from the raw patterns on {source:?}"
			);
		}

		// The exact-four-hex-digit count is the one boundary the enumeration cannot reach
		// by length alone, so it is pinned on both sides explicitly: eight scalars for a
		// complete escape, seven for a truncated one, and a non-hex digit inside the run.
		for source in
			[r#""\u0000""#, r#""\u000""#, r#""\uG000""#, r#""\u000G""#, r#""\uFFFF""#, r#""\uD834""#]
		{
			assert_eq!(
				trace(&native, source),
				trace(&raw, source),
				"the hex-count boundary differs on {source:?}"
			);
		}
	}

	#[test]
	fn the_native_rules_state_the_languages_the_json_grammar_needs() {
		// The differential check shows the migration changed nothing; this says what the
		// native spellings denote, so a later edit that "simplifies" the integral part to
		// `[0-9]+`, or the escape set to backslash-then-anything, fails where it explains
		// itself.
		let plan = GlobalScannerPlan::build_default(&json_lexical_spec()).unwrap();
		let scanned = |source: &str| trace(&plan, source).0;
		assert_eq!(scanned("0").len(), 1, "a lone zero is one number");
		assert_eq!(
			scanned("01").len(),
			2,
			"a leading zero is not one number: the first token is the prefix `0`"
		);
		assert_eq!(
			scanned("-12.5e-3"),
			vec![("NUMBER".to_string(), TargetSpan::new(0, 8))],
			"sign, fraction and signed exponent are one lexeme"
		);
		// A truncated number is not rejected as a whole: the scanner emits the longest
		// in-language prefix and reports the remainder, which is how the generated path
		// differs from the handwritten lexer's richer number-failure taxonomy.
		assert_eq!(scanned("1."), vec![("NUMBER".to_string(), TargetSpan::new(0, 1))]);
		assert_eq!(
			trace(&plan, "1.").1,
			NoTokenCause::LexicalFailure { span: Some(TargetSpan::new(1, 2)) },
			"a fraction marker with no digits is not lexable"
		);
		assert_eq!(scanned("1e+"), vec![("NUMBER".to_string(), TargetSpan::new(0, 1))]);
		assert_eq!(
			trace(&plan, "1e+").1,
			NoTokenCause::LexicalFailure { span: Some(TargetSpan::new(1, 2)) },
			"an exponent marker with neither digits nor a usable sign is not lexable"
		);
		assert_eq!(
			scanned(r#""a\/b""#).len(),
			1,
			"a solidus escape is a member of the enumerated escape set"
		);
		assert_eq!(scanned(r#""a\qb""#), Vec::new(), "q is not an escape character");
		assert_eq!(scanned("\"a\u{1}b\""), Vec::new(), "an unescaped control is not a member");
		assert_eq!(scanned("\"a\u{a}b\""), Vec::new(), "a raw newline is not a member");
		assert_eq!(scanned(" "), Vec::new(), "space is whitespace, not a token");
		// The whitespace class must keep its literal space member. Asserted on the class
		// itself rather than inferred from a corpus, because the raw spelling
		// `[ \t\n\r]+` copied character for character into the authored `.lex` surface
		// reads its space as an element separator and silently loses the member; this
		// programmatic class takes scalar values, so the space is guaranteed by the class
		// construction and by this witness.
		let mut whitespace_only = LexicalSpec::builder();
		whitespace_only.emit(whitespace(), "WS");
		let ws_plan = GlobalScannerPlan::build_default(&whitespace_only.build()).unwrap();
		let spaces = GlobalScanner::new(" \t\n\r", &ws_plan);
		assert_eq!(spaces.peek().map(|symbol| symbol.name().to_string()), Some("WS".to_string()));
		assert_eq!(
			spaces.current_lexeme(),
			Some(" \t\n\r"),
			"the space is a member of the migrated class, not a separator"
		);

		assert_eq!(
			trace(&plan, "\u{a0}1").1,
			NoTokenCause::LexicalFailure { span: Some(TargetSpan::new(0, 2)) },
			"JSON whitespace stays ASCII: a no-break space is not skipped"
		);
	}
}
