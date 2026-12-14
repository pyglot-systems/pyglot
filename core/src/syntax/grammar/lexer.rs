//! Handwritten grammatical-lexical frontend for grammar source: the **independent
//! oracle** for the grammar-source token language.
//!
//! It is deliberately handwritten and kept independent from the generated scanner
//! (`crate::lexer`): it is the behavioral reference (token identity, exact spans,
//! EOF, lexical failure) that a generated-scanner differential compares against.
//! Rewriting it in terms of the generated implementation would destroy that
//! oracle independence, so it stays as-authored.
//!
//! Its tokens carry grammar-source-specific decoded payloads (`Ident(String)` and
//! `String(String)`): identifiers are transparent and strings are escape-decoded
//! because the downstream parser consumes those values directly. These are
//! **grammar-source semantic values**, distinct from parser-control identity and
//! from target-input tokens. A generated path must reconstruct the same values
//! downstream from the original source plus each token's exact span rather than
//! by widening the generic scanner with a value channel.
//!
//! Horizontal whitespace is skipped from Rust's Unicode `char::is_whitespace()`
//! set. Unicode line terminators are retained as logical-newline tokens so the
//! parser can apply authored layout without losing original byte coordinates.
//! The logical terminator set and the CR/LF coalescing rule are owned by
//! [`crate::logical_lines`], shared with the lexer-source front end and the
//! combined-source section splitter; sharing the layout primitive does not
//! touch this oracle's independence from the *generated scanner*.

use super::error::{GrammarSourceError, GrammarSourceErrorKind};
use super::span::Span;
use crate::logical_lines::{is_logical_line_terminator, terminator_len_at};

/// Internal token kinds for restricted grammar-source syntax, not target tokens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TokenKind {
	Terminal,
	Ident(String),
	String(String),
	Eq,
	Semi,
	Newline,
	Pipe,
	LParen,
	RParen,
	Question,
	Star,
	Plus,
	At,
	Eof,
}
/// One grammar-source token with a half-open UTF-8 source span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Token {
	pub(super) kind: TokenKind,
	pub(super) span: Span,
}

/// The grammar-source token stream boundary: an opaque provider of the next
/// authored token.
///
/// Both the handwritten [`Lexer`] and the generated-scanner adapter
/// (`lexer_generated`) implement this, so the downstream parser/resolver runs
/// over genuinely shared tokens rather than each carrying its own parser.
pub(super) trait TokenStream {
	/// Yields the next token, or a grammar-source lexical error.
	fn next(&mut self) -> Result<Token, GrammarSourceError>;
}
/// One section slice of a combined source, lexed with original coordinates.
///
/// Wraps the handwritten [`Lexer`] over the slice and shifts every token and
/// error span by the slice's offset in the combined source, so the resolver's
/// diagnostics and validated-source spans address the original combined source
/// directly instead of offsets into concatenated or synthetic text.
pub(super) struct SectionLexer<'a> {
	inner: Lexer<'a>,
	base: usize,
}

impl<'a> SectionLexer<'a> {
	pub(super) fn new(source: &'a str, base: usize) -> Self {
		Self { inner: Lexer::new(source), base }
	}

	fn shifted(&self, span: Span) -> Span {
		Span { start: span.start + self.base, end: span.end + self.base }
	}
}

impl<'a> TokenStream for SectionLexer<'a> {
	fn next(&mut self) -> Result<Token, GrammarSourceError> {
		self
			.inner
			.next()
			.map(|mut token| {
				token.span = self.shifted(token.span);
				token
			})
			.map_err(|error| GrammarSourceError { kind: error.kind, span: self.shifted(error.span) })
	}
}
/// Handwritten UTF-8 lexer for grammar-source definitions.
///
/// Token spans are half-open source byte ranges. Horizontal whitespace and `#`
/// line comments are skipped as trivia; logical newlines are retained. Strings
/// admit unescaped UTF-8 scalars except raw quote, backslash, and logical
/// newline, with only `\"`, `\\`, `\n`, `\r`, and `\t` escapes. These tokens
/// are unrelated to generated target-input tokens.
pub(super) struct Lexer<'a> {
	source: &'a str,
	at: usize,
}
impl<'a> Lexer<'a> {
	pub(super) fn new(source: &'a str) -> Self { Self { source, at: 0 } }
	fn scan(&mut self) -> Result<Token, GrammarSourceError> {
		self.skip_trivia();
		let start = self.at;
		let Some(c) = self.source[self.at..].chars().next() else {
			return Ok(Token { kind: TokenKind::Eof, span: Span { start, end: start } });
		};
		let one = |kind| Token { kind, span: Span { start, end: start + c.len_utf8() } };
		match c {
			_ if is_logical_line_terminator(c) => {
				// The shared model owns the terminator's extent: CRLF is one
				// boundary, and a CR at end of source is one byte with nothing
				// to coalesce.
				let end = start + terminator_len_at(self.source, start);
				self.at = end;
				Ok(Token { kind: TokenKind::Newline, span: Span { start, end } })
			}
			'=' => {
				self.at += 1;
				Ok(one(TokenKind::Eq))
			}
			';' => {
				self.at += 1;
				Ok(one(TokenKind::Semi))
			}
			'|' => {
				self.at += 1;
				Ok(one(TokenKind::Pipe))
			}
			'(' => {
				self.at += 1;
				Ok(one(TokenKind::LParen))
			}
			')' => {
				self.at += 1;
				Ok(one(TokenKind::RParen))
			}
			'?' => {
				self.at += 1;
				Ok(one(TokenKind::Question))
			}
			'*' => {
				self.at += 1;
				Ok(one(TokenKind::Star))
			}
			'+' => {
				self.at += 1;
				Ok(one(TokenKind::Plus))
			}
			'@' => {
				self.at += 1;
				Ok(one(TokenKind::At))
			}
			'"' => self.string(),
			_ if c.is_ascii_alphabetic() || c == '_' => self.ident(),
			_ => Err(GrammarSourceError {
				kind: GrammarSourceErrorKind::InvalidCharacter(c),
				span: Span { start, end: start + c.len_utf8() },
			}),
		}
	}
	/// Advances over inter-token trivia: horizontal Unicode whitespace and `#`
	/// line comments. Comments consume up to (not including) the next Unicode
	/// newline, leaving that newline for tokenization (with CRLF represented by
	/// one token). This is the independent handwritten oracle's
	/// own comment implementation; the generated path expresses the same
	/// language via a generic Skip rule.
	fn skip_trivia(&mut self) {
		loop {
			while let Some(c) = self.source[self.at..].chars().next() {
				if c.is_whitespace() && !is_logical_line_terminator(c) {
					self.at += c.len_utf8();
				} else {
					break;
				}
			}
			if self.source[self.at..].starts_with('#') {
				self.skip_line_comment();
			} else {
				break;
			}
		}
	}
	fn skip_line_comment(&mut self) {
		self.at += 1; // consume the '#' introducer
		while let Some(c) = self.source[self.at..].chars().next() {
			if is_logical_line_terminator(c) {
				break;
			}
			self.at += c.len_utf8();
		}
	}
	fn ident(&mut self) -> Result<Token, GrammarSourceError> {
		let start = self.at;
		while let Some(c) = self.source[self.at..].chars().next() {
			if c.is_ascii_alphanumeric() || c == '_' { self.at += 1 } else { break }
		}
		let s = &self.source[start..self.at];
		let kind = if s == "terminal" { TokenKind::Terminal } else { TokenKind::Ident(s.into()) };
		Ok(Token { kind, span: Span { start, end: self.at } })
	}
	fn string(&mut self) -> Result<Token, GrammarSourceError> {
		let start = self.at;
		self.at += 1;
		let mut value = String::new();
		loop {
			let Some(c) = self.source[self.at..].chars().next() else {
				return Err(GrammarSourceError {
					kind: GrammarSourceErrorKind::UnterminatedString,
					span: Span { start, end: self.at },
				});
			};
			if c == '"' {
				self.at += 1;
				return Ok(Token { kind: TokenKind::String(value), span: Span { start, end: self.at } });
			}
			if is_logical_line_terminator(c) {
				// The reported span covers exactly the terminator the shared
				// model assigns it: CRLF counts as one boundary.
				return Err(GrammarSourceError {
					kind: GrammarSourceErrorKind::NewlineInString,
					span: Span { start: self.at, end: self.at + terminator_len_at(self.source, self.at) },
				});
			}
			if c == '\\' {
				let escape_start = self.at;
				self.at += 1;
				let Some(e) = self.source[self.at..].chars().next() else {
					return Err(GrammarSourceError {
						kind: GrammarSourceErrorKind::UnterminatedString,
						span: Span { start, end: self.at },
					});
				};
				self.at += e.len_utf8();
				match e {
					'"' => value.push('"'),
					'\\' => value.push('\\'),
					'n' => value.push('\n'),
					'r' => value.push('\r'),
					't' => value.push('\t'),
					_ => {
						return Err(GrammarSourceError {
							kind: GrammarSourceErrorKind::UnsupportedEscape(e),
							span: Span { start: escape_start, end: self.at },
						});
					}
				}
			} else {
				value.push(c);
				self.at += c.len_utf8()
			}
		}
	}
}

impl TokenStream for Lexer<'_> {
	fn next(&mut self) -> Result<Token, GrammarSourceError> { self.scan() }
}
