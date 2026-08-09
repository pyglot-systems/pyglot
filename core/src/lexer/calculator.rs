//! Handwritten calculator lexer — an independent baseline for the
//! parser-facing token contract.
//!
//! This is a deliberately small handwritten lexer for the first example (a
//! calculator): numbers, `+ - * / ( )`, whitespace (skipped), and EOF. It
//! implements [`crate::pilot::types::TokenSource`] and supplies **real**
//! byte-accurate [`crate::pilot::token::TargetSpan`]s plus a zero-width EOF
//! location, exercising the span/EOF boundary with authored source.
//!
//! It is a `baseline and differential oracle`, not a decision against lexer
//! generation. Terminal identity is by spelling; a digit run maps to the named
//! target-token `NUMBER`. The numeric lexeme is exposed separately via
//! [`CalculatorLexer::current_numeral`] so the semantic value layer can read it
//! without copying, while parser control never sees it.
//!
//! Lexical errors are surfaced through the token-source contract so the parser
//! can distinguish a malformed character from genuine end-of-input; this lexer
//! records the offending character and reports a lexical failure through
//! [`crate::pilot::types::NoTokenCause`] rather than letting `peek` be mistaken
//! for end-of-input.

use std::cell::Cell;

use crate::graph::symbol::SimpleSymbol;
use crate::pilot::token::TargetSpan;
use crate::pilot::types::{NoTokenCause, TokenSource};

/// A lexical error in calculator source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalculatorError {
	InvalidCharacter(char),
}

/// Handwritten calculator lexer.
pub struct CalculatorLexer<'a> {
	src: &'a str,
	/// Current unconsumed byte offset.
	at: usize,
	err: Cell<Option<CalculatorError>>,
	/// Byte span of the offending input for the recorded error, when known.
	err_span: Cell<Option<TargetSpan>>,
}

impl<'a> CalculatorLexer<'a> {
	/// Creates a lexer over `src`; nothing is consumed yet.
	pub fn new(src: &'a str) -> Self {
		Self { src, at: 0, err: Cell::new(None), err_span: Cell::new(None) }
	}

	/// The lexical error encountered at the current position, if any.
	pub fn error(&self) -> Option<CalculatorError> { self.err.get() }

	/// The zero-copy digit lexeme of the current `NUMBER` token, if it is one.
	///
	/// This is a value-layer accessor; it is never part of parser
	/// control identity.
	pub fn current_numeral(&self) -> Option<&'a str> {
		if let Some((symbol, span)) = self.scan() {
			if symbol == SimpleSymbol::terminal("NUMBER") {
				return Some(&self.src[span.start..span.end]);
			}
		}
		None
	}

	/// Scans the token at the current unconsumed position without consuming it.
	/// Returns `None` at end-of-input or on an invalid character (recording the
	/// error in `self.err`).
	fn scan(&self) -> Option<(SimpleSymbol, TargetSpan)> {
		let bytes = self.src.as_bytes();
		let mut start = self.at;
		while start < bytes.len() && matches!(bytes[start], b' ' | b'\t' | b'\r' | b'\n') {
			start += 1;
		}
		if start >= bytes.len() {
			return None; // end of input
		}
		let c = self.src[start..].chars().next().expect("start < len");
		let clen = c.len_utf8();
		match c {
			'+' | '-' | '*' | '/' | '(' | ')' => {
				let mut name = String::with_capacity(clen);
				name.push(c);
				Some((SimpleSymbol::terminal(name), TargetSpan::new(start, start + clen)))
			}
			'0'..='9' => {
				let mut end = start + clen;
				while end < bytes.len() && bytes[end].is_ascii_digit() {
					end += 1;
				}
				Some((SimpleSymbol::terminal("NUMBER"), TargetSpan::new(start, end)))
			}
			_ => {
				let err_span = TargetSpan::new(start, start + clen);
				self.err.set(Some(CalculatorError::InvalidCharacter(c)));
				self.err_span.set(Some(err_span));
				None
			}
		}
	}
}

impl TokenSource for CalculatorLexer<'_> {
	fn peek(&self) -> Option<SimpleSymbol> { self.scan().map(|(symbol, _)| symbol) }

	fn bump(&mut self) {
		if let Some((_, span)) = self.scan() {
			self.at = span.end;
		}
	}

	fn token_span(&self) -> Option<TargetSpan> { self.scan().map(|(_, span)| span) }

	fn eof_location(&self) -> Option<TargetSpan> { Some(TargetSpan::point(self.src.len())) }

	fn no_token_cause(&self) -> NoTokenCause {
		// Re-scan to (re)establish the current error state at the unconsumed
		// position; `scan` is non-consuming and idempotent.
		let _ = self.scan();
		match self.err.get() {
			Some(_) => NoTokenCause::LexicalFailure { span: self.err_span.get() },
			None => NoTokenCause::EndOfInput,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::{CalculatorError, CalculatorLexer};
	use crate::graph::symbol::SimpleSymbol;
	use crate::pilot::token::TargetSpan;
	use crate::pilot::types::{NoTokenCause, TokenSource};

	fn sym(name: &str) -> SimpleSymbol { SimpleSymbol::terminal(name) }

	#[test]
	fn lexes_operators_digits_and_spans() {
		let mut lx = CalculatorLexer::new("42 + x*3");
		assert_eq!(lx.peek(), Some(sym("NUMBER")));
		assert_eq!(lx.token_span(), Some(TargetSpan::new(0, 2)));
		lx.bump();
		assert_eq!(lx.peek(), Some(sym("+")));
		assert_eq!(lx.token_span(), Some(TargetSpan::new(3, 4)));
		lx.bump();
		// 'x' is not a token: error recorded, peek stays None.
		assert_eq!(lx.peek(), None);
		assert_eq!(lx.error(), Some(CalculatorError::InvalidCharacter('x')));
	}

	#[test]
	fn repeated_peek_does_not_consume() {
		let mut lx = CalculatorLexer::new("1+2");
		let a = lx.peek();
		let b = lx.peek();
		assert_eq!(a, Some(sym("NUMBER")));
		assert_eq!(a, b);
		assert_eq!(lx.token_span(), Some(TargetSpan::new(0, 1)));
		lx.bump();
		assert_eq!(lx.peek(), Some(sym("+")));
	}

	#[test]
	fn bump_consumes_exactly_one_token() {
		let mut lx = CalculatorLexer::new("7/1");
		assert_eq!(lx.token_span(), Some(TargetSpan::new(0, 1)));
		lx.bump();
		assert_eq!(lx.token_span(), Some(TargetSpan::new(1, 2)));
		lx.bump();
		assert_eq!(lx.token_span(), Some(TargetSpan::new(2, 3)));
		lx.bump();
		assert_eq!(lx.peek(), None, "at end of input");
		lx.bump();
		assert_eq!(lx.peek(), None, "bump at EOF is a no-op");
	}

	#[test]
	fn trailing_whitespace_yields_correct_eof_location() {
		let src = "1 + 2   ";
		let mut lx = CalculatorLexer::new(src);
		while lx.peek().is_some() {
			lx.bump();
		}
		assert_eq!(lx.peek(), None);
		// EOF sits after the trailing whitespace, at the true end of the buffer.
		assert_eq!(lx.eof_location(), Some(TargetSpan::point(src.len())));
	}

	#[test]
	fn empty_input_eof_location_is_zero_width_at_origin() {
		let lx = CalculatorLexer::new("");
		assert_eq!(lx.peek(), None);
		assert_eq!(lx.eof_location(), Some(TargetSpan::point(0)));
		assert!(lx.eof_location().unwrap().is_empty());
	}

	#[test]
	fn parentheses_and_all_operators_are_terminal_identities() {
		let mut lx = CalculatorLexer::new("()+-*/");
		let expected = ["(", ")", "+", "-", "*", "/"];
		for (i, name) in expected.iter().enumerate() {
			assert_eq!(lx.peek(), Some(sym(name)), "token {i}");
			assert_eq!(lx.token_span(), Some(TargetSpan::new(i, i + 1)));
			lx.bump();
		}
		assert_eq!(lx.peek(), None);
	}

	#[test]
	fn no_token_cause_distinguishes_eof_from_lexical_failure() {
		// Genuine end-of-input reports EndOfInput even though peek is None.
		let mut lx = CalculatorLexer::new("1+");
		while lx.peek().is_some() {
			lx.bump();
		}
		assert_eq!(lx.peek(), None);
		assert_eq!(lx.no_token_cause(), NoTokenCause::EndOfInput);

		// An invalid character reports a lexical failure with its byte span, not
		// end-of-input.
		let mut lx = CalculatorLexer::new("1+2x");
		while lx.peek().is_some() {
			lx.bump();
		}
		assert_eq!(lx.peek(), None);
		assert_eq!(
			lx.no_token_cause(),
			NoTokenCause::LexicalFailure { span: Some(TargetSpan::new(3, 4)) }
		);
	}

	#[test]
	fn numeral_payload_is_a_zero_copy_slice() {
		let mut lx = CalculatorLexer::new("  123");
		assert_eq!(lx.current_numeral(), Some("123"));
		assert_eq!(lx.peek(), Some(sym("NUMBER")));
		lx.bump();
		assert_eq!(lx.current_numeral(), None, "no numeral after consuming it");
	}

	#[test]
	fn utf8_error_span_uses_byte_offsets() {
		// `é` occupies two UTF-8 bytes. After consuming the one-byte NUMBER,
		// the invalid character must therefore be reported at byte range [1,3),
		// not at a character-index-derived [1,2).
		let mut lx = CalculatorLexer::new("1é");
		assert_eq!(lx.token_span(), Some(TargetSpan::new(0, 1)));
		lx.bump();
		assert_eq!(lx.peek(), None);
		assert_eq!(lx.error(), Some(CalculatorError::InvalidCharacter('é')));
		assert_eq!(
			lx.no_token_cause(),
			NoTokenCause::LexicalFailure { span: Some(TargetSpan::new(1, 3)) }
		);
	}
}
