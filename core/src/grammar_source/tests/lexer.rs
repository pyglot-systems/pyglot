use super::super::error::GrammarSourceErrorKind;
use super::super::lexer::{Lexer, Token, TokenKind, TokenStream};
use super::super::span::Span;

fn next_token(source: &str) -> Token { Lexer::new(source).next().unwrap() }
fn lex_error(source: &str) -> super::super::error::GrammarSourceError {
	Lexer::new(source).next().unwrap_err()
}

#[test]
fn lexer_each_token_kind_has_its_exact_span() {
	for (source, kind, span) in [
		("axiom", TokenKind::Ident("axiom".into()), Span { start: 0, end: 5 }),
		("terminal", TokenKind::Terminal, Span { start: 0, end: 8 }),
		("A", TokenKind::Ident("A".into()), Span { start: 0, end: 1 }),
		("_rule", TokenKind::Ident("_rule".into()), Span { start: 0, end: 5 }),
		("A19", TokenKind::Ident("A19".into()), Span { start: 0, end: 3 }),
		("\"x\"", TokenKind::String("x".into()), Span { start: 0, end: 3 }),
		("=", TokenKind::Eq, Span { start: 0, end: 1 }),
		(";", TokenKind::Semi, Span { start: 0, end: 1 }),
		("\n", TokenKind::Newline, Span { start: 0, end: 1 }),
		("\r\n", TokenKind::Newline, Span { start: 0, end: 2 }),
		("|", TokenKind::Pipe, Span { start: 0, end: 1 }),
		("(", TokenKind::LParen, Span { start: 0, end: 1 }),
		(")", TokenKind::RParen, Span { start: 0, end: 1 }),
		("?", TokenKind::Question, Span { start: 0, end: 1 }),
		("*", TokenKind::Star, Span { start: 0, end: 1 }),
		("+", TokenKind::Plus, Span { start: 0, end: 1 }),
	] {
		let token = next_token(source);
		assert_eq!(token.kind, kind);
		assert_eq!(token.span, span);
	}
	assert_eq!(next_token("").span, Span { start: 0, end: 0 });
	assert_eq!(next_token(" \t").span, Span { start: 2, end: 2 });
}

#[test]
fn lexer_skips_horizontal_whitespace_at_original_offsets() {
	for (source, start) in
		[(" A", 1), ("\tA", 1), ("\u{00a0}A", 2), ("\u{2000}A", 3), (" \t\u{3000}A", 5)]
	{
		let token = next_token(source);
		assert_eq!(token.kind, TokenKind::Ident("A".into()));
		assert_eq!(token.span, Span { start, end: start + 1 });
	}
}

#[test]
fn lexer_retains_all_logical_newlines_and_coalesces_crlf() {
	for source in ["\n", "\u{000b}", "\u{000c}", "\r", "\u{0085}", "\u{2028}", "\u{2029}", "\r\n"] {
		let token = next_token(source);
		assert_eq!(token.kind, TokenKind::Newline, "{source:?}");
		assert_eq!(token.span, Span { start: 0, end: source.len() }, "{source:?}");
	}
}

#[test]
fn lexer_decodes_each_supported_escape_and_utf8_content() {
	for (source, value) in [
		("\"\\\"\"", "\""),
		("\"\\\\\"", "\\"),
		("\"\\n\"", "\n"),
		("\"\\r\"", "\r"),
		("\"\\t\"", "\t"),
		("\"\"", ""),
		("\"plain\"", "plain"),
		("\"éλ\"", "éλ"),
		("\"é\\nλ\"", "é\nλ"),
	] {
		let token = next_token(source);
		assert_eq!(token.kind, TokenKind::String(value.into()));
		assert_eq!(token.span, Span { start: 0, end: source.len() });
	}
}

#[test]
fn lexer_rejects_invalid_ascii_unicode_input() {
	for (source, kind, span) in [
		("/", GrammarSourceErrorKind::InvalidCharacter('/'), Span { start: 0, end: 1 }),
		(",", GrammarSourceErrorKind::InvalidCharacter(','), Span { start: 0, end: 1 }),
		("λ", GrammarSourceErrorKind::InvalidCharacter('λ'), Span { start: 0, end: 2 }),
		("// comment", GrammarSourceErrorKind::InvalidCharacter('/'), Span { start: 0, end: 1 }),
	] {
		let error = lex_error(source);
		assert_eq!(error.kind, kind);
		assert_eq!(error.span, span);
	}
	let mut lexer = Lexer::new("A // comment");
	assert_eq!(lexer.next().unwrap().kind, TokenKind::Ident("A".into()));
	let error = lexer.next().unwrap_err();
	assert_eq!(error.kind, GrammarSourceErrorKind::InvalidCharacter('/'));
	assert_eq!(error.span, Span { start: 2, end: 3 });
}

#[test]
fn lexer_skips_hash_line_comments_at_original_offsets() {
	// `#` is ordinary trivia: an empty comment is EOF, and a non-empty comment
	// advances over the original source bytes so later tokens/EOF keep their
	// true byte offsets (including multibyte comment content).
	assert_eq!(next_token("#").span, Span { start: 1, end: 1 }, "empty comment -> EOF at 1");
	let mut lexer = Lexer::new("#\nA");
	assert_eq!(lexer.next().unwrap().kind, TokenKind::Newline);
	assert_eq!(lexer.next().unwrap().span, Span { start: 2, end: 3 });
	let mut lexer = Lexer::new("# λλ note\nA");
	assert_eq!(lexer.next().unwrap().kind, TokenKind::Newline);
	assert_eq!(lexer.next().unwrap().span, Span { start: 12, end: 13 });
	assert_eq!(next_token("A # trailing").span, Span { start: 0, end: 1 });
	// Consecutive comments and interleaved whitespace are both trivia.
	let mut lexer = Lexer::new("# one\n# two\nA");
	assert_eq!(lexer.next().unwrap().kind, TokenKind::Newline);
	assert_eq!(lexer.next().unwrap().kind, TokenKind::Newline);
	assert_eq!(lexer.next().unwrap().span, Span { start: 12, end: 13 });
	// A comment at EOF without a trailing newline.
	assert_eq!(next_token("# trailing only").span, Span { start: 15, end: 15 });
}

#[test]
fn lexer_malformed_strings_report_exact_utf8_safe_spans() {
	for (source, kind, span) in [
		("\"", GrammarSourceErrorKind::UnterminatedString, Span { start: 0, end: 1 }),
		("\"x", GrammarSourceErrorKind::UnterminatedString, Span { start: 0, end: 2 }),
		("\"\\", GrammarSourceErrorKind::UnterminatedString, Span { start: 0, end: 2 }),
		("\"\\q\"", GrammarSourceErrorKind::UnsupportedEscape('q'), Span { start: 1, end: 3 }),
		("\"\\λ\"", GrammarSourceErrorKind::UnsupportedEscape('λ'), Span { start: 1, end: 4 }),
		("\"\n", GrammarSourceErrorKind::NewlineInString, Span { start: 1, end: 2 }),
		("\"\r", GrammarSourceErrorKind::NewlineInString, Span { start: 1, end: 2 }),
		("\"\u{0085}", GrammarSourceErrorKind::NewlineInString, Span { start: 1, end: 3 }),
		("\"\u{2028}", GrammarSourceErrorKind::NewlineInString, Span { start: 1, end: 4 }),
		("\"\\\n", GrammarSourceErrorKind::UnsupportedEscape('\n'), Span { start: 1, end: 3 }),
		("\"\\\r", GrammarSourceErrorKind::UnsupportedEscape('\r'), Span { start: 1, end: 3 }),
	] {
		let error = lex_error(source);
		assert_eq!(error.kind, kind);
		assert_eq!(error.span, span);
	}
}

#[test]
fn lexer_rejects_every_logical_newline_inside_strings_with_exact_spans() {
	// Rejecting all logical newlines (not just LF/CR) inside quoted strings is a
	// deliberate source-language decision that follows from retaining newlines
	// as layout tokens: a string must never cross a declaration boundary. CRLF
	// is one logical newline and its span covers both original bytes.
	for (newline, end) in [
		("\n", 3),
		("\u{000b}", 3),
		("\u{000c}", 3),
		("\r", 3),
		("\u{0085}", 4),
		("\u{2028}", 5),
		("\u{2029}", 5),
		("\r\n", 4),
	] {
		let source = format!("\"a{newline}b\"");
		let error = lex_error(&source);
		let start = 1 + "a".len(); // after the opening quote and the 'a'
		assert_eq!(error.kind, GrammarSourceErrorKind::NewlineInString, "{newline:?}");
		assert_eq!(error.span, Span { start, end }, "{newline:?}");
	}
}
