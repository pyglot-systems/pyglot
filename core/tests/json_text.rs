//! Complete JSON text -> canonical ELR(1) -> semantic-value evidence.

use pyglot::json::{JsonError, JsonValue, parse};
use pyglot::lexer::reference::json::JsonLexErrorKind;
use pyglot::pilot::token::TargetSpan;
use pyglot::pilot::types::ParseErrorKind;

const SHOWCASE: &str = include_str!("fixtures/json/valid/showcase.json");
const INVALID_ESCAPE: &str = include_str!("fixtures/json/invalid-lexical/invalid-escape.json");
const UNTERMINATED_STRING: &str =
	include_str!("fixtures/json/invalid-lexical/unterminated-string.json");
const MISMATCHED_DELIMITER: &str =
	include_str!("fixtures/json/invalid-syntax/mismatched-delimiter.json");
const TRAILING_COMMA_ARRAY: &str =
	include_str!("fixtures/json/invalid-syntax/trailing-comma-array.json");
const EXTRA_TOP_LEVEL_VALUE: &str =
	include_str!("fixtures/json/invalid-syntax/extra-top-level-value.json");
const MISSING_COLON: &str = include_str!("fixtures/json/invalid-syntax/missing-colon.json");
const TRAILING_COMMA_OBJECT: &str =
	include_str!("fixtures/json/invalid-syntax/trailing-comma-object.json");

#[test]
fn every_json_value_kind_is_accepted_at_the_top_level() {
	assert_eq!(parse("null").unwrap(), JsonValue::Null);
	assert_eq!(parse("true").unwrap(), JsonValue::Bool(true));
	assert_eq!(parse("false").unwrap(), JsonValue::Bool(false));

	let JsonValue::Number(number) = parse("-0.125E+9").unwrap() else {
		panic!("number text must produce a number value")
	};
	assert_eq!(number.lexeme(), "-0.125E+9");

	let JsonValue::String(string) = parse(r#""text""#).unwrap() else {
		panic!("string text must produce a string value")
	};
	assert_eq!(string.lexeme(), r#""text""#);
	assert_eq!(string.decoded().unwrap(), "text");

	assert_eq!(parse("[]").unwrap(), JsonValue::Array(Vec::new()));
	assert_eq!(parse("{}").unwrap(), JsonValue::Object(Vec::new()));
}

#[test]
fn semantic_values_preserve_duplicates_order_numbers_and_string_code_units() {
	let source = r#"{
		"a": -0,
		"a": 1.2300,
		"\u0061": 6.022e+23,
		"pair": "\uD834\uDD1E",
		"lone": "\uDEAD"
	}"#;
	let JsonValue::Object(members) = parse(source).unwrap() else {
		panic!("object text must produce ordered members")
	};
	assert_eq!(members.len(), 5);
	assert_eq!(members[0].0.decoded().unwrap(), "a");
	assert_eq!(members[1].0.decoded().unwrap(), "a");
	assert_eq!(members[2].0.lexeme(), r#""\u0061""#);
	assert_eq!(members[2].0.decoded().unwrap(), "a");

	let numbers = members[..3]
		.iter()
		.map(|(_, value)| match value {
			JsonValue::Number(number) => number.lexeme(),
			_ => panic!("expected number member"),
		})
		.collect::<Vec<_>>();
	assert_eq!(numbers, ["-0", "1.2300", "6.022e+23"]);

	let JsonValue::String(pair) = &members[3].1 else { panic!("pair member must be a string") };
	assert_eq!(pair.utf16(), [0xd834, 0xdd1e]);
	assert_eq!(pair.decoded().unwrap(), "𝄞");

	let JsonValue::String(lone) = &members[4].1 else { panic!("lone member must be a string") };
	assert_eq!(lone.utf16(), [0xdead]);
	assert!(lone.decoded().is_err(), "Unicode-scalar conversion is a derived strict view");
}

#[test]
fn checked_showcase_executes_through_the_real_text_and_value_pipeline() {
	let JsonValue::Object(members) = parse(SHOWCASE).expect("showcase must parse") else {
		panic!("showcase root must be an object")
	};
	assert_eq!(members.first().unwrap().0.decoded().unwrap(), "project");
	assert_eq!(members.last().unwrap().0.decoded().unwrap(), "mixedArray");
}

#[test]
fn lexical_syntax_and_eof_failures_remain_distinct_and_spanned() {
	for source in [INVALID_ESCAPE, UNTERMINATED_STRING, "null@", "01"] {
		let JsonError::Lexical(error) = parse(source).unwrap_err() else {
			panic!("malformed lexical input must remain a lexical failure: {source:?}")
		};
		assert!(!error.span.is_empty());
	}

	let source = "[1,]";
	let JsonError::Syntax(error) = parse(source).unwrap_err() else {
		panic!("trailing comma is lexically valid parser input")
	};
	assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(error.span, Some(TargetSpan::new(3, 4)));

	let source = "[1";
	let JsonError::Syntax(error) = parse(source).unwrap_err() else {
		panic!("incomplete array must fail at genuine EOF")
	};
	assert_eq!(error.kind, ParseErrorKind::EarlyEof);
	assert_eq!(error.span, Some(TargetSpan::point(source.len())));

	for source in [
		MISMATCHED_DELIMITER,
		TRAILING_COMMA_ARRAY,
		EXTRA_TOP_LEVEL_VALUE,
		MISSING_COLON,
		TRAILING_COMMA_OBJECT,
	] {
		let JsonError::Syntax(error) = parse(source).unwrap_err() else {
			panic!("checked syntax-invalid fixture must reach parser input: {source:?}")
		};
		assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
		assert!(error.span.is_some());
	}
}

#[test]
fn lexical_profile_rejects_non_json_extensions() {
	for source in ["NaN", "Infinity", "+1", ".1", "'text'", "//comment\nnull", "\u{feff}null"] {
		let JsonError::Lexical(error) = parse(source).unwrap_err() else {
			panic!("extension must not enter JSON syntax: {source:?}")
		};
		assert!(matches!(
			error.kind,
			JsonLexErrorKind::UnexpectedCharacter(_)
				| JsonLexErrorKind::InvalidLiteral
				| JsonLexErrorKind::InvalidNumber
		));
	}
}

#[test]
fn real_text_pipeline_handles_large_arrays_strings_and_deep_nesting_without_limits() {
	let element_count = 2048;
	let array_source =
		format!("[{}]", (0..element_count).map(|n| n.to_string()).collect::<Vec<_>>().join(","));
	let JsonValue::Array(elements) = parse(&array_source).unwrap() else {
		panic!("generated array must produce array semantics")
	};
	assert_eq!(elements.len(), element_count);
	assert!(matches!(&elements[2047], JsonValue::Number(number) if number.lexeme() == "2047"));

	let text = "x".repeat(1024 * 1024);
	let string_source = format!("\"{text}\"");
	let JsonValue::String(string) = parse(&string_source).unwrap() else {
		panic!("large string must produce string semantics")
	};
	assert_eq!(string.decoded().unwrap().len(), text.len());

	let depth = 256;
	let nested_source = format!("{}null{}", "[".repeat(depth), "]".repeat(depth));
	let mut value = parse(&nested_source).unwrap();
	for _ in 0..depth {
		let JsonValue::Array(mut elements) = value else {
			panic!("every generated nesting level must be an array")
		};
		assert_eq!(elements.len(), 1);
		value = elements.pop().unwrap();
	}
	assert_eq!(value, JsonValue::Null);
}

#[test]
fn serde_json_independently_agrees_on_shared_whole_document_conformance_cases() {
	// This oracle is independent for whole-document acceptance only. It does not
	// validate Pyglot token spans/error classes or lossless number/string/object
	// semantics, and policy-sensitive lone-surrogate/huge-number cases are tested
	// from the specification instead of compared here.
	let valid = [
		"null",
		"true",
		"\"text\"",
		"-12.50e+2",
		"[]",
		"{}",
		"[null,true,false,0,\"x\"]",
		"{\"a\":1,\"a\":2}",
		SHOWCASE,
	];
	let invalid = [
		"",
		" ",
		"[",
		"[1,]",
		"{\"a\" 1}",
		"null true",
		"01",
		"1.",
		"NaN",
		"Infinity",
		"\"bad\\x\"",
		"\"line\nfeed\"",
	];
	for source in valid.into_iter().chain(invalid) {
		assert_eq!(
			parse(source).is_ok(),
			serde_json::from_str::<serde_json::Value>(source).is_ok(),
			"whole-document acceptance differs for {source:?}"
		);
	}
}
