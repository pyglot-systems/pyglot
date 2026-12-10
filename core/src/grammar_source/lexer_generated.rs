//! Generated-scanner grammar-source lexical frontend.
//!
//! This is the **generated** counterpart to the handwritten [`super::lexer::Lexer`]:
//! it presents the same grammar-source [`super::lexer::TokenStream`] interface to
//! the shared parser, but is backed by a [`GlobalScanner`](crate::lex::GlobalScanner) built from a
//! programmatic [`LexicalSpec`](crate::lex::spec::LexicalSpec).
//!
//! The handwritten lexer remains the independent oracle; this adapter is a thin
//! mapping from generic scanner terminals back to grammar-source token kinds. It
//! is a deliberate part of the crate-internal generated-grammar-source
//! differential evidence, so it lives in `grammar_source` and is not public API.

use crate::lex::GlobalScanner;
use crate::lex::regular::RegularExpression;
use crate::lex::plan::GlobalScannerPlan;
use crate::lex::spec::LexicalSpec;
use crate::pilot::token::TargetSpan;
use crate::pilot::types::{NoTokenCause, TokenSource};

use super::error::{GrammarSourceError, GrammarSourceErrorKind};
use super::lexer::{Token, TokenKind, TokenStream};
use super::span::Span;

/// Grammar-source horizontal whitespace: Rust `char::is_whitespace()` minus the
/// logical-newline set retained for the shared parser.
///
/// Deliberately **not** ASCII-only whitespace and not the generic `\s` shorthand
/// without first proving scalar equivalence: the language skips precisely `\t`, space,
/// NBSP, OGHAM, the en/em-space range, narrow-NBSP, MMSP, and ideographic-space. Members
/// are scalar values here, so the space is a member by construction and is asserted as one
/// in the differential tests; the authored `.lex` surface, where whitespace separates class
/// elements, is a different surface and a character-for-character copy of the previous raw
/// spelling would have lost it there.
fn horizontal_whitespace() -> RegularExpression {
	RegularExpression::character_class([
		('\u{0009}', '\u{0009}'),
		('\u{0020}', '\u{0020}'),
		('\u{00A0}', '\u{00A0}'),
		('\u{1680}', '\u{1680}'),
		('\u{2000}', '\u{200A}'),
		('\u{202F}', '\u{202F}'),
		('\u{205F}', '\u{205F}'),
		('\u{3000}', '\u{3000}'),
	])
	.one_or_more()
}

/// The line terminators a logical newline may be, listed once because the newline rule,
/// the comment rule and the string rule all need them and must agree.
const LINE_TERMINATORS: [(char, char); 7] = [
	('\u{000A}', '\u{000A}'),
	('\u{000B}', '\u{000B}'),
	('\u{000C}', '\u{000C}'),
	('\u{000D}', '\u{000D}'),
	('\u{0085}', '\u{0085}'),
	('\u{2028}', '\u{2028}'),
	('\u{2029}', '\u{2029}'),
];

/// One logical newline. CRLF is retained coherently as one token/span, which is why CRLF
/// is a two-scalar literal ahead of the single-scalar class rather than two class members
/// that happen to be adjacent.
fn newline() -> RegularExpression {
	RegularExpression::alternation([
		RegularExpression::literal("\r\n"),
		RegularExpression::character_class(LINE_TERMINATORS),
	])
}

/// Grammar-source `#` line comments, matching the handwritten lexer's contract.
///
/// A comment runs from `#` up to (not including) the next Unicode newline; the terminating
/// newline is left to the newline rule, so CRLF is handled as one logical newline after the
/// comment. Expressed as a generic `Skip` rule of the grammar-source meta-language
/// (comments are trivia, not grammar tokens).
fn comment() -> RegularExpression {
	RegularExpression::sequence([
		RegularExpression::literal("#"),
		RegularExpression::negated_character_class(LINE_TERMINATORS).zero_or_more(),
	])
}

/// Grammar-source identifiers: ASCII `[A-Za-z_][A-Za-z0-9_]*`.
fn identifier() -> RegularExpression {
	let lead = RegularExpression::character_class([('A', 'Z'), ('a', 'z'), ('_', '_')]);
	let tail = RegularExpression::character_class([
		('A', 'Z'),
		('a', 'z'),
		('0', '9'),
		('_', '_'),
	]);
	RegularExpression::sequence([lead, tail.zero_or_more()])
}

/// Grammar-source quoted strings.
///
/// Unescaped content is any UTF-8 scalar except a raw quote, backslash, or grammar-source
/// line terminator; escapes are exactly `\"` `\\` `\n` `\r` `\t`. Enumerating the escapes
/// (not a permissive `\\.`) keeps malformed escapes out of the string token so the
/// downstream adapter decodes only structurally valid content.
fn quoted_string() -> RegularExpression {
	let mut unescaped = vec![('"', '"'), ('\\', '\\')];
	unescaped.extend_from_slice(&LINE_TERMINATORS);
	RegularExpression::sequence([
		RegularExpression::literal("\""),
		RegularExpression::alternation([
			RegularExpression::negated_character_class(unescaped),
			RegularExpression::sequence([
				RegularExpression::literal("\\"),
				RegularExpression::character_class(['"', '\\', 'n', 'r', 't']),
			]),
		])
		.zero_or_more(),
		RegularExpression::literal("\""),
	])
}

/// Builds the grammar-source lexical specification programmatically.
///
/// Terminal names mirror the grammar-source token vocabulary: the keywords
/// `axiom`/`terminal`, the punctuation `= ; | ( ) ? * + @`, `IDENT`, `STRING`, and
/// logical newline, with horizontal grammar-source whitespace as a `Skip` rule.
///
/// `axiom` and `terminal` are also accepted by `IDENT` at the same endpoint
/// (`axiom` is a valid identifier spelling), so this specification models the
/// keyword behaviour with explicit lexical **dominance** (keyword rules dominate
/// the identifier rule) rather than relying on declaration rule order, which is
/// intentionally not lexical precedence.
pub(super) fn grammar_source_lexical_spec() -> LexicalSpec {
	let mut b = LexicalSpec::builder();
	let axiom = b.emit_literal("axiom", "axiom");
	let terminal = b.emit_literal("terminal", "terminal");
	for punct in ["=", ";", "|", "(", ")", "?", "*", "+", "@"] {
		b.emit_literal(punct, punct);
	}
	b.emit(newline(), "NEWLINE");
	let ident = b.emit(identifier(), "IDENT");
	b.emit(quoted_string(), "STRING");
	b.skip(horizontal_whitespace());
	b.skip(comment());
	b.dominates(axiom, ident);
	b.dominates(terminal, ident);
	b.build()
}

/// A [`TokenStream`] backed by the generated scanner.
///
/// It maps the scanner's parser-control terminals back to grammar-source
/// [`TokenKind`]s and re-derives the grammar-source semantic values (identifier
/// text and decoded string contents) from the original source plus each token's
/// exact span, instead of widening the generic scanner with a value channel.
pub(super) struct GeneratedLexer<'a> {
	source: &'a str,
	scanner: GlobalScanner<'a>,
}

impl<'a> GeneratedLexer<'a> {
	pub(super) fn new(source: &'a str, plan: &'a GlobalScannerPlan) -> Self {
		Self { source, scanner: GlobalScanner::new(source, plan) }
	}
}

fn to_span(span: TargetSpan) -> Span { Span { start: span.start, end: span.end } }

/// Decodes a structurally valid grammar-source string lexeme (`"..."`) into its
/// value. The scanner's `STRING` rule has already rejected malformed escapes,
/// raw quote/backslash/LF/CR, and unterminated strings, so this only maps the
/// five supported escapes (it cannot encounter an invalid one).
fn decode_valid_string(lexeme: &str) -> String {
	let inner = &lexeme[1..lexeme.len() - 1];
	let mut out = String::with_capacity(inner.len());
	let mut chars = inner.chars();
	while let Some(c) = chars.next() {
		if c == '\\' {
			let e = chars.next().expect("scanner validated the string escape");
			out.push(match e {
				'"' => '"',
				'\\' => '\\',
				'n' => '\n',
				'r' => '\r',
				't' => '\t',
				_ => unreachable!("scanner validated the string escape"),
			});
		} else {
			out.push(c);
		}
	}
	out
}

fn first_char(source: &str, span: Span) -> char {
	source[span.start..].chars().next().unwrap_or('\u{FFFD}')
}

impl TokenStream for GeneratedLexer<'_> {
	fn next(&mut self) -> Result<Token, GrammarSourceError> {
		match self.scanner.peek() {
			Some(symbol) => {
				let span = to_span(self.scanner.token_span().expect("peek returned a token"));
				let kind = match symbol.name() {
					"axiom" => TokenKind::Axiom,
					"terminal" => TokenKind::Terminal,
					"=" => TokenKind::Eq,
					";" => TokenKind::Semi,
					"NEWLINE" => TokenKind::Newline,
					"|" => TokenKind::Pipe,
					"(" => TokenKind::LParen,
					")" => TokenKind::RParen,
					"?" => TokenKind::Question,
					"*" => TokenKind::Star,
					"+" => TokenKind::Plus,
					"@" => TokenKind::At,
					"IDENT" => TokenKind::Ident(self.source[span.start..span.end].to_string()),
					"STRING" => TokenKind::String(decode_valid_string(&self.source[span.start..span.end])),
					_ => {
						// Unreachable when the plan mirrors the grammar vocabulary;
						// reported defensively rather than panicking on a mismatch.
						return Err(GrammarSourceError {
							kind: GrammarSourceErrorKind::InvalidCharacter(first_char(self.source, span)),
							span,
						});
					}
				};
				self.scanner.bump();
				Ok(Token { kind, span })
			}
			None => {
				let offset = self.scanner.offset();
				match self.scanner.no_token_cause() {
					// Exact EOF is control state, never an authored token. Its span
					// is the true end of source (the scanner's EOF location), not
					// the committed token boundary, matching the handwritten lexer
					// which skips trailing whitespace before reporting EOF.
					NoTokenCause::EndOfInput => {
						let span = self
							.scanner
							.eof_location()
							.map(to_span)
							.unwrap_or(Span { start: offset, end: offset });
						Ok(Token { kind: TokenKind::Eof, span })
					}
					// A scanner no-match covers the first unmatched scalar; surface
					// it as the same lexical failure the handwritten lexer reports.
					NoTokenCause::LexicalFailure { span: Some(ts) } => {
						let span = to_span(ts);
						Err(GrammarSourceError {
							kind: GrammarSourceErrorKind::InvalidCharacter(first_char(self.source, span)),
							span,
						})
					}
					NoTokenCause::LexicalFailure { span: None } => Err(GrammarSourceError {
						kind: GrammarSourceErrorKind::InvalidCharacter('\u{FFFD}'),
						span: Span { start: offset, end: offset },
					}),
				}
			}
		}
	}
}
