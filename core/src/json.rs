//! Complete JSON text-to-value composition over canonical ELR(1).
//!
//! The accepted syntax is RFC 8259 together with ECMA-404, 2nd edition. Input
//! is Rust UTF-8 `&str`; malformed byte transport is therefore outside this API.
//! All conforming top-level values are accepted. Duplicate object names and
//! escaped lone UTF-16 surrogates are accepted as JSON syntax, while a leading
//! BOM is rejected rather than tolerated. No depth, text-size, number-range,
//! precision, or string-length product limit is imposed here.
//!
//! Numbers retain their exact lexemes. Strings retain both their exact quoted
//! lexemes and decoded UTF-16 code units, which can represent the unpaired
//! surrogate escapes admitted by the RFC grammar. Objects retain member order
//! and duplicates. These choices keep interoperability/application policy out
//! of lexical and parser acceptance.

use std::string::FromUtf16Error;

use crate::grammar_source::{
	LoweredGrammar, lower, parse_and_resolve, recognize_source_elr1_with_observer,
};
use crate::graph::grammar::{BasicGrammar, GrammarNodeKey};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::lexer::json::{JsonLexError, JsonLexer};
use crate::pilot::token::TargetSpan;
use crate::pilot::types::{ParseError, ParseErrorKind, TokenSource};
use crate::pilot::value::SemanticFold;
const JSON_GRAMMAR: &str = include_str!("../tests/fixtures/json/json.pyglot");

/// A JSON number with no host-range or precision conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsonNumber<'source> {
	lexeme: &'source str,
}

impl<'source> JsonNumber<'source> {
	/// Exact source spelling, including sign, fraction, and exponent details.
	pub fn lexeme(&self) -> &'source str { self.lexeme }
}

/// A JSON string preserving exact spelling and decoded UTF-16 code units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonString<'source> {
	lexeme: &'source str,
	utf16: Vec<u16>,
}

impl<'source> JsonString<'source> {
	/// Exact quoted source spelling, including escape choices and hex case.
	pub fn lexeme(&self) -> &'source str { self.lexeme }

	/// Decoded UTF-16 code units. Unpaired surrogates are retained exactly.
	pub fn utf16(&self) -> &[u16] { &self.utf16 }

	/// A Unicode-scalar Rust string when the retained code units are well formed.
	/// This is a derived interoperability view, not a syntax acceptance policy.
	pub fn decoded(&self) -> Result<String, FromUtf16Error> { String::from_utf16(&self.utf16) }
}

/// Lossless JSON data semantics for the selected source representation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsonValue<'source> {
	Null,
	Bool(bool),
	Number(JsonNumber<'source>),
	String(JsonString<'source>),
	Array(Vec<JsonValue<'source>>),
	Object(Vec<(JsonString<'source>, JsonValue<'source>)>),
}

/// A failure in lexical, syntactic, or semantic composition.
#[derive(Clone, Debug)]
pub enum JsonError {
	Lexical(JsonLexError),
	Syntax(ParseError),
	Semantic(JsonSemanticError),
	Internal(String),
}

/// A violated invariant while folding an accepted JSON derivation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsonSemanticError {
	MissingTokenSpan,
	InvalidStringLexeme,
	UnknownReduction(GrammarNodeKey),
	UnexpectedChildren(&'static str),
	MissingRootValue,
}

#[derive(Debug)]
enum JsonSemantic<'source> {
	Ignored,
	String(JsonString<'source>),
	Value(JsonValue<'source>),
	Member(JsonString<'source>, JsonValue<'source>),
	Members(Vec<(JsonString<'source>, JsonValue<'source>)>),
	Elements(Vec<JsonValue<'source>>),
}

type SemanticResult<'source> = Result<JsonSemantic<'source>, JsonSemanticError>;

/// The checked JSON grammar, lowered to a [`LoweredGrammar`].
///
/// Crate-private so alternate token sources (e.g. the generated scanner) can
/// share this same grammar/ELR(1) path without re-including the source fixture.
pub(crate) fn lowered_json_grammar() -> Result<LoweredGrammar, JsonError> {
	let grammar_source = parse_and_resolve(JSON_GRAMMAR).map_err(|error| {
		JsonError::Internal(format!("checked JSON grammar did not resolve: {error:?}"))
	})?;
	lower(&grammar_source)
		.map_err(|error| JsonError::Internal(format!("checked JSON grammar did not lower: {error:?}")))
}

/// Parses one complete JSON text through the canonical ELR(1) and
/// [`SemanticFold`], driven by an arbitrary [`TokenSource`].
///
/// Value semantics are derived from parser-terminal identity plus the source
/// span, so the token source itself never carries a JSON-specific value channel.
/// This shared path is the single place where both the handwritten and the
/// generated scanner run the same grammar/ELR(1)/fold, keeping their comparison
/// on a genuinely shared observable contract.
pub(crate) fn parse_with_tokens<'source>(
	source: &'source str,
	lowered: &LoweredGrammar,
	tokens: &mut dyn TokenSource,
) -> Result<JsonValue<'source>, JsonError> {
	let grammar = &lowered.grammar;
	let mut fold = SemanticFold::new(
		|terminal: &SimpleSymbol, span| token_semantic(source, terminal, span),
		|node, children| reduce_semantic(grammar, node, children),
	);
	recognize_source_elr1_with_observer(lowered, tokens, Some(&mut fold))
		.map_err(JsonError::Syntax)?;

	let semantic = fold
		.into_value()
		.ok_or(JsonError::Semantic(JsonSemanticError::MissingRootValue))?
		.map_err(JsonError::Semantic)?;
	match semantic {
		JsonSemantic::Value(value) => Ok(value),
		JsonSemantic::Ignored
		| JsonSemantic::String(_)
		| JsonSemantic::Member(_, _)
		| JsonSemantic::Members(_)
		| JsonSemantic::Elements(_) => Err(JsonError::Semantic(JsonSemanticError::MissingRootValue)),
	}
}

/// Parses one complete JSON text through the handwritten `JsonLexer`, the
/// canonical ELR(1) path, and [`SemanticFold`].
///
/// The richer handwritten [`JsonLexError`] taxonomy is preserved for malformed
/// input; it is intentionally not reproduced by the generated-scanner path.
pub fn parse(source: &str) -> Result<JsonValue<'_>, JsonError> {
	let lowered = lowered_json_grammar()?;
	let mut lexer = JsonLexer::new(source);
	match parse_with_tokens(source, &lowered, &mut lexer) {
		Err(JsonError::Syntax(error)) if error.kind == ParseErrorKind::LexicalFailure => {
			if let Some(lexical) = lexer.error() {
				return Err(JsonError::Lexical(lexical));
			}
			Err(JsonError::Syntax(error))
		}
		other => other,
	}
}

fn token_semantic<'source>(
	source: &'source str,
	terminal: &SimpleSymbol,
	span: Option<TargetSpan>,
) -> SemanticResult<'source> {
	let span = span.ok_or(JsonSemanticError::MissingTokenSpan)?;
	let lexeme = &source[span.start..span.end];
	Ok(match terminal.name() {
		"STRING" => JsonSemantic::String(decode_string(lexeme)?),
		"NUMBER" => JsonSemantic::Value(JsonValue::Number(JsonNumber { lexeme })),
		"true" => JsonSemantic::Value(JsonValue::Bool(true)),
		"false" => JsonSemantic::Value(JsonValue::Bool(false)),
		"null" => JsonSemantic::Value(JsonValue::Null),
		"{" | "}" | "[" | "]" | "," | ":" => JsonSemantic::Ignored,
		_ => return Err(JsonSemanticError::UnexpectedChildren("terminal")),
	})
}

fn reduce_semantic<'source>(
	grammar: &BasicGrammar,
	node: GrammarNodeKey,
	children: Vec<SemanticResult<'source>>,
) -> SemanticResult<'source> {
	let children = children.into_iter().collect::<Result<Vec<_>, _>>()?;
	let rule = grammar.symbol_of_rule(node.rule).ok_or(JsonSemanticError::UnknownReduction(node))?;
	match rule.name() {
		"Value" => reduce_value(children),
		"Object" => reduce_object(children),
		"Members" => reduce_members(children),
		"Member" => reduce_member(children),
		"Array" => reduce_array(children),
		"Elements" => reduce_elements(children),
		_ => Err(JsonSemanticError::UnknownReduction(node)),
	}
}

fn reduce_value(mut children: Vec<JsonSemantic<'_>>) -> SemanticResult<'_> {
	if children.len() != 1 {
		return Err(JsonSemanticError::UnexpectedChildren("Value"));
	}
	match children.pop().unwrap() {
		JsonSemantic::String(string) => Ok(JsonSemantic::Value(JsonValue::String(string))),
		JsonSemantic::Value(value) => Ok(JsonSemantic::Value(value)),
		_ => Err(JsonSemanticError::UnexpectedChildren("Value")),
	}
}

fn reduce_member(children: Vec<JsonSemantic<'_>>) -> SemanticResult<'_> {
	let [key, separator, value]: [JsonSemantic<'_>; 3] =
		children.try_into().map_err(|_| JsonSemanticError::UnexpectedChildren("Member"))?;
	match (key, separator, value) {
		(JsonSemantic::String(key), JsonSemantic::Ignored, JsonSemantic::Value(value)) => {
			Ok(JsonSemantic::Member(key, value))
		}
		_ => Err(JsonSemanticError::UnexpectedChildren("Member")),
	}
}

fn reduce_members(children: Vec<JsonSemantic<'_>>) -> SemanticResult<'_> {
	let mut members = Vec::new();
	for child in children {
		match child {
			JsonSemantic::Member(key, value) => members.push((key, value)),
			JsonSemantic::Ignored => {}
			_ => return Err(JsonSemanticError::UnexpectedChildren("Members")),
		}
	}
	if members.is_empty() {
		return Err(JsonSemanticError::UnexpectedChildren("Members"));
	}
	Ok(JsonSemantic::Members(members))
}

fn reduce_object(children: Vec<JsonSemantic<'_>>) -> SemanticResult<'_> {
	match children.as_slice() {
		[JsonSemantic::Ignored, JsonSemantic::Ignored] => {
			Ok(JsonSemantic::Value(JsonValue::Object(Vec::new())))
		}
		[JsonSemantic::Ignored, JsonSemantic::Members(_), JsonSemantic::Ignored] => {
			let mut children = children.into_iter();
			let _open = children.next();
			let JsonSemantic::Members(members) = children.next().unwrap() else {
				unreachable!("shape checked above")
			};
			Ok(JsonSemantic::Value(JsonValue::Object(members)))
		}
		_ => Err(JsonSemanticError::UnexpectedChildren("Object")),
	}
}

fn reduce_elements(children: Vec<JsonSemantic<'_>>) -> SemanticResult<'_> {
	let mut elements = Vec::new();
	for child in children {
		match child {
			JsonSemantic::Value(value) => elements.push(value),
			JsonSemantic::Ignored => {}
			_ => return Err(JsonSemanticError::UnexpectedChildren("Elements")),
		}
	}
	if elements.is_empty() {
		return Err(JsonSemanticError::UnexpectedChildren("Elements"));
	}
	Ok(JsonSemantic::Elements(elements))
}

fn reduce_array(children: Vec<JsonSemantic<'_>>) -> SemanticResult<'_> {
	match children.as_slice() {
		[JsonSemantic::Ignored, JsonSemantic::Ignored] => {
			Ok(JsonSemantic::Value(JsonValue::Array(Vec::new())))
		}
		[JsonSemantic::Ignored, JsonSemantic::Elements(_), JsonSemantic::Ignored] => {
			let mut children = children.into_iter();
			let _open = children.next();
			let JsonSemantic::Elements(elements) = children.next().unwrap() else {
				unreachable!("shape checked above")
			};
			Ok(JsonSemantic::Value(JsonValue::Array(elements)))
		}
		_ => Err(JsonSemanticError::UnexpectedChildren("Array")),
	}
}

fn decode_string(lexeme: &str) -> Result<JsonString<'_>, JsonSemanticError> {
	let inner = lexeme
		.strip_prefix('"')
		.and_then(|value| value.strip_suffix('"'))
		.ok_or(JsonSemanticError::InvalidStringLexeme)?;
	let mut utf16 = Vec::new();
	let mut characters = inner.chars();
	while let Some(character) = characters.next() {
		if character != '\\' {
			let mut encoded = [0; 2];
			utf16.extend_from_slice(character.encode_utf16(&mut encoded));
			continue;
		}
		match characters.next().ok_or(JsonSemanticError::InvalidStringLexeme)? {
			'"' => utf16.push(u16::from(b'"')),
			'\\' => utf16.push(u16::from(b'\\')),
			'/' => utf16.push(u16::from(b'/')),
			'b' => utf16.push(0x0008),
			'f' => utf16.push(0x000c),
			'n' => utf16.push(0x000a),
			'r' => utf16.push(0x000d),
			't' => utf16.push(0x0009),
			'u' => {
				let digits: String = characters.by_ref().take(4).collect();
				if digits.len() != 4 {
					return Err(JsonSemanticError::InvalidStringLexeme);
				}
				let unit =
					u16::from_str_radix(&digits, 16).map_err(|_| JsonSemanticError::InvalidStringLexeme)?;
				utf16.push(unit);
			}
			_ => return Err(JsonSemanticError::InvalidStringLexeme),
		}
	}
	Ok(JsonString { lexeme, utf16 })
}
