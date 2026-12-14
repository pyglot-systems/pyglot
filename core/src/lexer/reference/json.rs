//! Handwritten JSON lexer for the RFC 8259 / ECMA-404 lexical grammar.
//!
//! Input is already-valid Rust UTF-8 (`&str`), so malformed transport encoding
//! is outside this API boundary. The lexer accepts every JSON string escape the
//! grammar admits, including escaped unpaired UTF-16 surrogates, and leaves any
//! interoperability policy to the semantic consumer. It rejects a leading BOM
//! rather than applying RFC 8259's optional BOM-tolerance policy.
//!
//! Parser control sees only punctuation, literal names, `STRING`, and `NUMBER`.
//! Exact lexemes and byte spans remain value/diagnostic metadata.

use std::cell::RefCell;

use crate::pilot::token::{TargetSpan, TerminalSymbol};
use crate::pilot::types::{NoTokenCause, TokenSource};

/// Classification of malformed JSON target text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsonLexErrorKind {
	UnexpectedCharacter(char),
	InvalidLiteral,
	InvalidNumber,
	UnterminatedString,
	UnescapedControl(char),
	InvalidEscape,
	InvalidUnicodeEscape,
}

/// One lexical failure and its meaningful target-input byte region.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonLexError {
	pub kind: JsonLexErrorKind,
	pub span: TargetSpan,
}

#[derive(Clone, Debug)]
enum ScanResult {
	Token(TerminalSymbol, TargetSpan),
	Eof,
	Error(JsonLexError),
}

/// Cached handwritten JSON reference used by the JSON value API and differential tests.
///
/// This is intentionally crate-private: callers configure generated scanning through
/// [`crate::lexer`] rather than depending on this independent reference implementation.
pub(crate) struct JsonLexer<'src> {
	source: &'src str,
	at: usize,
	cache: RefCell<Option<ScanResult>>,
}

impl<'src> JsonLexer<'src> {
	/// Creates a lexer over UTF-8 JSON target text.
	pub(crate) fn new(source: &'src str) -> Self { Self { source, at: 0, cache: RefCell::new(None) } }

	/// Current lexical failure, if lookahead cannot produce a token.
	pub(crate) fn error(&self) -> Option<JsonLexError> {
		match self.scan() {
			ScanResult::Error(error) => Some(error),
			ScanResult::Token(_, _) | ScanResult::Eof => None,
		}
	}

	/// Exact source spelling of the current token, separate from parser control.
	#[cfg(test)]
	pub(crate) fn current_lexeme(&self) -> Option<&'src str> {
		match self.scan() {
			ScanResult::Token(_, span) => Some(&self.source[span.start..span.end]),
			ScanResult::Eof | ScanResult::Error(_) => None,
		}
	}

	/// Current committed byte offset. Lookahead and lexical failure do not move it.
	#[cfg(test)]
	pub(crate) fn offset(&self) -> usize { self.at }

	fn scan(&self) -> ScanResult {
		if let Some(cached) = self.cache.borrow().as_ref() {
			return cached.clone();
		}
		let scanned = self.scan_uncached();
		*self.cache.borrow_mut() = Some(scanned.clone());
		scanned
	}

	fn scan_uncached(&self) -> ScanResult {
		let bytes = self.source.as_bytes();
		let mut start = self.at;
		while start < bytes.len() && matches!(bytes[start], b' ' | b'\t' | b'\n' | b'\r') {
			start += 1;
		}
		if start == bytes.len() {
			return ScanResult::Eof;
		}

		match bytes[start] {
			b'{' | b'}' | b'[' | b']' | b',' | b':' => {
				let name = &self.source[start..start + 1];
				ScanResult::Token(TerminalSymbol::terminal(name), TargetSpan::new(start, start + 1))
			}
			b'"' => self.scan_string(start),
			b'-' | b'0'..=b'9' => self.scan_number(start),
			b't' => self.scan_literal(start, "true"),
			b'f' => self.scan_literal(start, "false"),
			b'n' => self.scan_literal(start, "null"),
			_ => {
				let character = self.source[start..].chars().next().expect("start is in source");
				self.error_result(
					JsonLexErrorKind::UnexpectedCharacter(character),
					start,
					start + character.len_utf8(),
				)
			}
		}
	}

	fn scan_literal(&self, start: usize, literal: &'static str) -> ScanResult {
		if self.source[start..].starts_with(literal) {
			let end = start + literal.len();
			return ScanResult::Token(TerminalSymbol::terminal(literal), TargetSpan::new(start, end));
		}
		let bytes = self.source.as_bytes();
		let mut end = start;
		while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
			end += 1;
		}
		self.error_result(JsonLexErrorKind::InvalidLiteral, start, end.max(start + 1))
	}

	fn scan_number(&self, start: usize) -> ScanResult {
		let bytes = self.source.as_bytes();
		let mut end = start;
		if bytes[end] == b'-' {
			end += 1;
			if end == bytes.len() || !bytes[end].is_ascii_digit() {
				return self.error_result(JsonLexErrorKind::InvalidNumber, start, end.min(bytes.len()));
			}
		}

		if bytes[end] == b'0' {
			end += 1;
			if end < bytes.len() && bytes[end].is_ascii_digit() {
				while end < bytes.len() && bytes[end].is_ascii_digit() {
					end += 1;
				}
				return self.error_result(JsonLexErrorKind::InvalidNumber, start, end);
			}
		} else {
			debug_assert!(matches!(bytes[end], b'1'..=b'9'));
			end += 1;
			while end < bytes.len() && bytes[end].is_ascii_digit() {
				end += 1;
			}
		}

		if end < bytes.len() && bytes[end] == b'.' {
			end += 1;
			let fraction_start = end;
			while end < bytes.len() && bytes[end].is_ascii_digit() {
				end += 1;
			}
			if end == fraction_start {
				return self.error_result(JsonLexErrorKind::InvalidNumber, start, end);
			}
		}

		if end < bytes.len() && matches!(bytes[end], b'e' | b'E') {
			end += 1;
			if end < bytes.len() && matches!(bytes[end], b'+' | b'-') {
				end += 1;
			}
			let exponent_start = end;
			while end < bytes.len() && bytes[end].is_ascii_digit() {
				end += 1;
			}
			if end == exponent_start {
				return self.error_result(JsonLexErrorKind::InvalidNumber, start, end);
			}
		}

		ScanResult::Token(TerminalSymbol::terminal("NUMBER"), TargetSpan::new(start, end))
	}

	fn scan_string(&self, start: usize) -> ScanResult {
		let bytes = self.source.as_bytes();
		let mut end = start + 1;
		while end < bytes.len() {
			match bytes[end] {
				b'"' => {
					end += 1;
					return ScanResult::Token(
						TerminalSymbol::terminal("STRING"),
						TargetSpan::new(start, end),
					);
				}
				b'\\' => {
					let escape_start = end;
					end += 1;
					if end == bytes.len() {
						return self.error_result(JsonLexErrorKind::UnterminatedString, start, end);
					}
					match bytes[end] {
						b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => end += 1,
						b'u' => {
							end += 1;
							let digits_end = end.saturating_add(4);
							if digits_end > bytes.len()
								|| !bytes[end..digits_end].iter().all(u8::is_ascii_hexdigit)
							{
								// Keep diagnostics sliceable even when the four-byte
								// lookahead ends inside a UTF-8 scalar. The JSON
								// escape is ASCII, but malformed input after `\\u`
								// may contain arbitrary UTF-8.
								let mut error_end = digits_end.min(bytes.len());
								while error_end < bytes.len() && !self.source.is_char_boundary(error_end) {
									error_end += 1;
								}
								return self.error_result(
									JsonLexErrorKind::InvalidUnicodeEscape,
									escape_start,
									error_end,
								);
							}
							end = digits_end;
						}
						_ => {
							let escaped = self.source[end..].chars().next().expect("escape byte is in source");
							return self.error_result(
								JsonLexErrorKind::InvalidEscape,
								escape_start,
								end + escaped.len_utf8(),
							);
						}
					}
				}
				control @ 0x00..=0x1f => {
					return self.error_result(
						JsonLexErrorKind::UnescapedControl(char::from(control)),
						end,
						end + 1,
					);
				}
				ascii if ascii.is_ascii() => end += 1,
				_ => {
					let character = self.source[end..].chars().next().expect("UTF-8 byte is in source");
					end += character.len_utf8();
				}
			}
		}
		self.error_result(JsonLexErrorKind::UnterminatedString, start, bytes.len())
	}

	fn error_result(&self, kind: JsonLexErrorKind, start: usize, end: usize) -> ScanResult {
		ScanResult::Error(JsonLexError { kind, span: TargetSpan::new(start, end.max(start + 1)) })
	}
}

impl TokenSource for JsonLexer<'_> {
	fn peek(&self) -> Option<TerminalSymbol> {
		match self.scan() {
			ScanResult::Token(symbol, _) => Some(symbol),
			ScanResult::Eof | ScanResult::Error(_) => None,
		}
	}

	fn bump(&mut self) {
		if let ScanResult::Token(_, span) = self.scan() {
			self.at = span.end;
			*self.cache.get_mut() = None;
		}
	}

	fn token_span(&self) -> Option<TargetSpan> {
		match self.scan() {
			ScanResult::Token(_, span) => Some(span),
			ScanResult::Eof | ScanResult::Error(_) => None,
		}
	}

	fn eof_location(&self) -> Option<TargetSpan> { Some(TargetSpan::point(self.source.len())) }

	fn no_token_cause(&self) -> NoTokenCause {
		match self.scan() {
			ScanResult::Error(error) => NoTokenCause::LexicalFailure { span: Some(error.span) },
			ScanResult::Eof => NoTokenCause::EndOfInput,
			ScanResult::Token(_, _) => NoTokenCause::EndOfInput,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::{JsonLexErrorKind, JsonLexer};
	use crate::pilot::token::{TargetSpan, TerminalSymbol};
	use crate::pilot::types::{NoTokenCause, TokenSource};

	fn token(name: &str) -> TerminalSymbol { TerminalSymbol::terminal(name) }

	#[test]
	fn lexes_structural_tokens_literals_and_exact_spans() {
		let source = " \t{\n\"x\":null,\"y\":[true,false,-12.50e+2]}\r";
		let mut lexer = JsonLexer::new(source);
		let expected = [
			("{", "{"),
			("STRING", "\"x\""),
			(":", ":"),
			("null", "null"),
			(",", ","),
			("STRING", "\"y\""),
			(":", ":"),
			("[", "["),
			("true", "true"),
			(",", ","),
			("false", "false"),
			(",", ","),
			("NUMBER", "-12.50e+2"),
			("]", "]"),
			("}", "}"),
		];
		for (name, lexeme) in expected {
			assert_eq!(lexer.peek(), Some(token(name)));
			assert_eq!(lexer.current_lexeme(), Some(lexeme));
			let span = lexer.token_span().unwrap();
			assert_eq!(&source[span.start..span.end], lexeme);
			lexer.bump();
		}
		assert_eq!(lexer.peek(), None);
		assert_eq!(lexer.no_token_cause(), NoTokenCause::EndOfInput);
		assert_eq!(lexer.eof_location(), Some(TargetSpan::point(source.len())));
	}

	#[test]
	fn accepts_complete_number_grammar_without_range_or_precision_limits() {
		for source in [
			"0",
			"-0",
			"10",
			"-10",
			"0.0",
			"1e0",
			"1E+2",
			"1e-2",
			"1E400",
			"3.141592653589793238462643383279",
		] {
			let lexer = JsonLexer::new(source);
			assert_eq!(lexer.peek(), Some(token("NUMBER")), "{source:?}");
			assert_eq!(lexer.current_lexeme(), Some(source));
		}
	}

	#[test]
	fn malformed_number_candidates_are_lexical_failures_without_consumption() {
		for source in ["-", "01", "-01", "1.", "1e", "1e+", "1e-"] {
			let lexer = JsonLexer::new(source);
			assert_eq!(lexer.peek(), None, "{source:?}");
			assert_eq!(lexer.error().unwrap().kind, JsonLexErrorKind::InvalidNumber, "{source:?}");
			assert_eq!(lexer.offset(), 0);
			assert!(matches!(lexer.no_token_cause(), NoTokenCause::LexicalFailure { .. }));
		}
	}

	#[test]
	fn strings_accept_utf8_all_escapes_and_surrogate_code_units() {
		for source in [
			"\"\"",
			r#""München — 日本語 — 😀""#,
			r#""\"\\\/\b\f\n\r\t""#,
			r#""\u0000\u20ac\uD834\uDD1E""#,
			r#""\uD834""#,
			r#""\uDEAD""#,
		] {
			let lexer = JsonLexer::new(source);
			assert_eq!(lexer.peek(), Some(token("STRING")), "{source:?}");
			assert_eq!(lexer.current_lexeme(), Some(source));
		}
	}

	#[test]
	fn malformed_strings_report_the_lexical_cause_and_stay_unconsumed() {
		let cases = [
			("\"unterminated", JsonLexErrorKind::UnterminatedString),
			("\"bad\\x\"", JsonLexErrorKind::InvalidEscape),
			("\"bad\\u12\"", JsonLexErrorKind::InvalidUnicodeEscape),
			("\"bad\\u12xz\"", JsonLexErrorKind::InvalidUnicodeEscape),
			("\"line\nfeed\"", JsonLexErrorKind::UnescapedControl('\n')),
		];
		for (source, expected) in cases {
			let lexer = JsonLexer::new(source);
			assert_eq!(lexer.peek(), None, "{source:?}");
			assert_eq!(lexer.error().unwrap().kind, expected, "{source:?}");
			assert_eq!(lexer.offset(), 0);
		}
	}

	#[test]
	fn malformed_unicode_escape_span_stays_on_utf8_boundaries() {
		// The four-byte malformed-escape probe ends in the second byte of the
		// final `é`; callers must be able to slice the reported span safely.
		let source = r#""\uéaé""#;
		let lexer = JsonLexer::new(source);
		assert_eq!(lexer.peek(), None);
		let error = lexer.error().expect("malformed unicode escape");
		assert_eq!(error.kind, JsonLexErrorKind::InvalidUnicodeEscape);
		assert!(source.is_char_boundary(error.span.start));
		assert!(source.is_char_boundary(error.span.end));
		assert_eq!(&source[error.span.start..error.span.end], r#"\uéaé"#);
	}

	#[test]
	fn only_json_whitespace_is_skipped_and_utf8_spans_are_byte_offsets() {
		let mut lexer = JsonLexer::new(" \t\n\r\"é\"");
		assert_eq!(lexer.token_span(), Some(TargetSpan::new(4, 8)));
		lexer.bump();
		assert_eq!(lexer.peek(), None);

		for source in ["\u{000b}null", "\u{000c}null", "\u{00a0}null", "\u{feff}null"] {
			let lexer = JsonLexer::new(source);
			assert_eq!(lexer.peek(), None);
			assert!(matches!(lexer.error().unwrap().kind, JsonLexErrorKind::UnexpectedCharacter(_)));
		}
	}

	#[test]
	fn lookahead_is_cached_idempotent_and_bump_commits_one_token() {
		let mut lexer = JsonLexer::new(" 123 true");
		assert_eq!(lexer.peek(), Some(token("NUMBER")));
		assert_eq!(lexer.peek(), Some(token("NUMBER")));
		assert_eq!(lexer.offset(), 0);
		lexer.bump();
		assert_eq!(lexer.offset(), 4);
		assert_eq!(lexer.peek(), Some(token("true")));
		lexer.bump();
		assert_eq!(lexer.peek(), None);
	}

	#[test]
	fn malformed_literals_and_unknown_characters_are_not_eof() {
		for source in ["t", "tru", "False", "nil", "+1", ".1", "NaN", "Infinity"] {
			let lexer = JsonLexer::new(source);
			assert_eq!(lexer.peek(), None, "{source:?}");
			assert!(matches!(lexer.no_token_cause(), NoTokenCause::LexicalFailure { .. }));
			assert!(lexer.error().is_some());
		}
	}
}
