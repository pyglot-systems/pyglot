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
		("axiom", TokenKind::Axiom, Span { start: 0, end: 5 }),
		("terminal", TokenKind::Terminal, Span { start: 0, end: 8 }),
		("A", TokenKind::Ident("A".into()), Span { start: 0, end: 1 }),
		("_rule", TokenKind::Ident("_rule".into()), Span { start: 0, end: 5 }),
		("A19", TokenKind::Ident("A19".into()), Span { start: 0, end: 3 }),
		("\"x\"", TokenKind::String("x".into()), Span { start: 0, end: 3 }),
		("=", TokenKind::Eq, Span { start: 0, end: 1 }),
		(";", TokenKind::Semi, Span { start: 0, end: 1 }),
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
	assert_eq!(next_token(" \t\n\r").span, Span { start: 4, end: 4 });
}

#[test]
fn lexer_skips_every_whitespace_form_at_original_offsets() {
	for (source, start) in [(" A", 1), ("\tA", 1), ("\nA", 1), ("\rA", 1), (" \t\n\rA", 4)] {
		let token = next_token(source);
		assert_eq!(token.kind, TokenKind::Ident("A".into()));
		assert_eq!(token.span, Span { start, end: start + 1 });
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
fn lexer_rejects_invalid_ascii_unicode_and_comment_like_input() {
	for (source, kind, span) in [
		("/", GrammarSourceErrorKind::InvalidCharacter('/'), Span { start: 0, end: 1 }),
		("#", GrammarSourceErrorKind::InvalidCharacter('#'), Span { start: 0, end: 1 }),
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
fn lexer_malformed_strings_report_exact_utf8_safe_spans() {
	for (source, kind, span) in [
		("\"", GrammarSourceErrorKind::UnterminatedString, Span { start: 0, end: 1 }),
		("\"x", GrammarSourceErrorKind::UnterminatedString, Span { start: 0, end: 2 }),
		("\"\\", GrammarSourceErrorKind::UnterminatedString, Span { start: 0, end: 2 }),
		("\"\\q\"", GrammarSourceErrorKind::UnsupportedEscape('q'), Span { start: 1, end: 3 }),
		("\"\\λ\"", GrammarSourceErrorKind::UnsupportedEscape('λ'), Span { start: 1, end: 4 }),
		("\"\n", GrammarSourceErrorKind::NewlineInString, Span { start: 1, end: 2 }),
		("\"\r", GrammarSourceErrorKind::NewlineInString, Span { start: 1, end: 2 }),
		("\"\\\n", GrammarSourceErrorKind::UnsupportedEscape('\n'), Span { start: 1, end: 3 }),
		("\"\\\r", GrammarSourceErrorKind::UnsupportedEscape('\r'), Span { start: 1, end: 3 }),
	] {
		let error = lex_error(source);
		assert_eq!(error.kind, kind);
		assert_eq!(error.span, span);
	}
}
