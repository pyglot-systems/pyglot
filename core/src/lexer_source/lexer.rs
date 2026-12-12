//! Tokenization of the authored lexer-source DSL.
//!
//! This is the concrete-syntax layer: it maps source text to source tokens with
//! exact UTF-8 byte spans. It performs no semantic interpretation. Concrete
//! punctuation (`=`, `;`, `->`, `>`, `|`, `(`, `)`, `?`, `*`, `+`, `[`, `]`,
//! `/`, `#`) is source representation, not deep semantic identity.

use super::LexerSourceError;
use super::LexerSourceErrorKind;
use super::Span;

/// The authored source-language token kinds, with grammar-source-like source
/// values decoded where the parser consumes them directly (identifier text,
/// decoded string contents). A `[ ... ]` class is lexed as a single token
/// carrying its raw interior, decoded when parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Tok {
	Ident(String),
	String(String),
	Regex(String),
	Class(String),
	Eq,
	Arrow,
	Gt,
	Pipe,
	LParen,
	RParen,
	Question,
	Star,
	Plus,
	/// A counted repetition `{m}`, `{m,n}` or `{m,}`; `max == None` is the open
	/// upper bound. Bounds are decoded here but not compared: which rule the count
	/// belongs to is a parser-and-plan question.
	CountedRepetition {
		min: u32,
		max: Option<u32>,
	},
	Semi,
	Newline,
	/// Structural TAB indentation: the number of consecutive leading TABs of a
	/// line whose **first character** is a TAB. Emitted only at line start; a TAB
	/// anywhere else is ordinary horizontal whitespace and produces no token.
	/// Outside structural blocks (rule groups) the declaration parser treats this
	/// as layout; inside a block it is the block's structural layout. Horizontal
	/// spaces never produce this token, so space-indented lines carry no
	/// structural information.
	Indent(usize),
	Eof,
}

/// One source token with its half-open UTF-8 span.
#[derive(Clone, Debug)]
pub(super) struct LexToken {
	pub kind: Tok,
	pub span: Span,
}

pub(super) fn lex(source: &str) -> Result<Vec<LexToken>, LexerSourceError> {
	let mut out = Vec::new();
	let bytes = source.as_bytes();
	let mut i = 0usize;
	// Structural indentation is recognized only at the beginning of a line:
	// after a newline token or at the start of the source. Any other horizontal
	// whitespace at line start clears the flag, so only a TAB in a line's first
	// column carries structural indentation; a TAB elsewhere is ordinary
	// horizontal whitespace and produces no token.
	let mut at_line_start = true;
	while i < source.len() {
		let ch = source[i..].chars().next().expect("valid char boundary");
		if is_line_terminator(ch) {
			let end =
				if ch == '\r' && bytes.get(i + 1) == Some(&b'\n') { i + 2 } else { i + ch.len_utf8() };
			out.push(LexToken { kind: Tok::Newline, span: Span { start: i, end } });
			i = end;
			at_line_start = true;
			continue;
		}
		if at_line_start && ch == '\t' {
			let tabs_start = i;
			while bytes.get(i) == Some(&b'\t') {
				i += 1;
			}
			out.push(LexToken {
				kind: Tok::Indent(i - tabs_start),
				span: Span { start: tabs_start, end: i },
			});
			at_line_start = false;
			continue;
		}
		if ch.is_whitespace() {
			i += ch.len_utf8();
			at_line_start = false;
			continue;
		}
		if ch == '#' {
			// Authored lexer-source trivia: consume a `#` line comment up to
			// (not including) the next Unicode newline. It produces no token;
			// only the meta-language skips it.
			i += 1; // consume the '#'
			while i < source.len() {
				let c = source[i..].chars().next().expect("valid char boundary");
				if is_line_terminator(c) {
					break;
				}
				i += c.len_utf8();
			}
			continue;
		}
		let start = i;
		at_line_start = false;
		match ch {
			'=' => {
				out.push(LexToken { kind: Tok::Eq, span: Span { start, end: i + 1 } });
				i += 1;
			}
			';' => {
				out.push(LexToken { kind: Tok::Semi, span: Span { start, end: i + 1 } });
				i += 1;
			}
			'|' => {
				out.push(LexToken { kind: Tok::Pipe, span: Span { start, end: i + 1 } });
				i += 1;
			}
			'(' => {
				out.push(LexToken { kind: Tok::LParen, span: Span { start, end: i + 1 } });
				i += 1;
			}
			')' => {
				out.push(LexToken { kind: Tok::RParen, span: Span { start, end: i + 1 } });
				i += 1;
			}
			'?' => {
				out.push(LexToken { kind: Tok::Question, span: Span { start, end: i + 1 } });
				i += 1;
			}
			'*' => {
				out.push(LexToken { kind: Tok::Star, span: Span { start, end: i + 1 } });
				i += 1;
			}
			'+' => {
				out.push(LexToken { kind: Tok::Plus, span: Span { start, end: i + 1 } });
				i += 1;
			}
			'{' => {
				let (min, max, end) = scan_count(source, i)?;
				out.push(LexToken { kind: Tok::CountedRepetition { min, max }, span: Span { start, end } });
				i = end;
			}
			'[' => {
				let (content, end) = scan_class(source, i)?;
				out.push(LexToken { kind: Tok::Class(content), span: Span { start, end } });
				i = end;
			}
			'-' => {
				if bytes.get(i + 1) == Some(&b'>') {
					out.push(LexToken { kind: Tok::Arrow, span: Span { start, end: i + 2 } });
					i += 2;
				} else {
					return Err(LexerSourceError {
						kind: LexerSourceErrorKind::InvalidCharacter(ch),
						span: Span { start, end: i + 1 },
					});
				}
			}
			'>' => {
				out.push(LexToken { kind: Tok::Gt, span: Span { start, end: i + 1 } });
				i += 1;
			}
			'/' => {
				// Raw regex literal: scan until an unescaped closing '/'.
				let mut j = i + 1;
				let mut content = String::new();
				let mut escaped = false;
				let mut closed = false;
				while j < source.len() {
					let c = source[j..].chars().next().expect("valid char");
					if c == '/' && !escaped {
						closed = true;
						j += 1;
						break;
					}
					if c == '\\' && !escaped {
						escaped = true;
						content.push('\\');
						j += 1;
						continue;
					}
					escaped = false;
					content.push(c);
					j += c.len_utf8();
				}
				if !closed {
					return Err(LexerSourceError {
						kind: LexerSourceErrorKind::UnterminatedRegex,
						span: Span { start, end: source.len() },
					});
				}
				out.push(LexToken { kind: Tok::Regex(content), span: Span { start, end: j } });
				i = j;
			}
			'"' => {
				let mut j = i + 1;
				let mut content = String::new();
				let mut closed = false;
				while j < source.len() {
					let c = source[j..].chars().next().expect("valid char");
					if c == '"' {
						closed = true;
						j += 1;
						break;
					}
					if c == '\\' {
						let next = source[j + 1..].chars().next().ok_or(LexerSourceError {
							kind: LexerSourceErrorKind::UnterminatedString,
							span: Span { start, end: source.len() },
						})?;
						if next == 'u' || next == 'x' {
							// `\u{…}` / `\xNN` name one Unicode scalar, so a string
							// atom and a class member spell the same scalar identically
							// (`"\x1F"` and `[\x1F]` are U+001F).
							// The helper is given the slice that starts at the atom and
							// an offset relative to it, the same convention the class
							// parser uses, and returns an offset in that same frame.
							let (scalar, after) =
								super::parser::parse_numeric_escape(&source[start..], start, j - start)?;
							content.push(scalar);
							j = start + after;
							continue;
						}
						let decoded = match next {
							'"' => '"',
							'\\' => '\\',
							'n' => '\n',
							'r' => '\r',
							't' => '\t',
							'v' => '\u{0B}',
							'f' => '\u{0C}',
							other => {
								return Err(LexerSourceError {
									kind: LexerSourceErrorKind::UnsupportedEscape(other),
									span: Span { start: j, end: j + next.len_utf8() + 1 },
								});
							}
						};
						content.push(decoded);
						j += next.len_utf8() + 1;
						continue;
					}
					if is_line_terminator(c) {
						let end =
							if c == '\r' && bytes.get(j + 1) == Some(&b'\n') { j + 2 } else { j + c.len_utf8() };
						return Err(LexerSourceError {
							kind: LexerSourceErrorKind::NewlineInString,
							span: Span { start: j, end },
						});
					}
					content.push(c);
					j += c.len_utf8();
				}
				if !closed {
					return Err(LexerSourceError {
						kind: LexerSourceErrorKind::UnterminatedString,
						span: Span { start, end: source.len() },
					});
				}
				out.push(LexToken { kind: Tok::String(content), span: Span { start, end: j } });
				i = j;
			}
			c if is_ident_start(c) => {
				let mut j = i + c.len_utf8();
				while j < source.len() {
					let c2 = source[j..].chars().next().expect("valid char");
					if is_ident_continue(c2) {
						j += c2.len_utf8();
					} else {
						break;
					}
				}
				let name = source[i..j].to_string();
				out.push(LexToken { kind: Tok::Ident(name), span: Span { start, end: j } });
				i = j;
			}
			other => {
				return Err(LexerSourceError {
					kind: LexerSourceErrorKind::InvalidCharacter(other),
					span: Span { start, end: i + other.len_utf8() },
				});
			}
		}
	}
	out.push(LexToken { kind: Tok::Eof, span: Span { start: source.len(), end: source.len() } });
	Ok(out)
}

/// Lexes one section slice of a combined source, reporting every span in the
/// combined source's coordinates.
///
/// `base` is the slice's offset within the combined source. The slice-local
/// lexing produces spans relative to the slice; this boundary shifts token and
/// error spans by `base` once, so every downstream span — declarations,
/// diagnostics, emission evidence — addresses the original combined source
/// directly instead of an offset into concatenated or synthetic text.
pub(super) fn lex_section(source: &str, base: usize) -> Result<Vec<LexToken>, LexerSourceError> {
	lex(source)
		.map_err(|error| LexerSourceError {
			kind: error.kind,
			span: Span { start: error.span.start + base, end: error.span.end + base },
		})
		.map(|tokens| {
			tokens
				.into_iter()
				.map(|token| LexToken {
					kind: token.kind,
					span: Span { start: token.span.start + base, end: token.span.end + base },
				})
				.collect()
		})
}

/// Scans a `[ ... ]` character class from the `[` at `i`, returning its raw
/// interior (before escape decoding) and the offset just past the closing `]`.
///
/// The scan tracks quoted scalars so a `]` inside `"..."` is content, not the
/// terminator. A raw logical newline anywhere inside the class is rejected
/// here. Bare escapes are retained for the class parser to decode.
/// Scans one counted-repetition postfix `{m}`, `{m,n}` or `{m,}` starting at `i`,
/// returning its bounds and the offset just past the closing brace.
///
/// The count is deliberately not compared with its upper bound here: `{5,2}` is a
/// well-formed *count* whose interval is empty, and reporting it as a reversed
/// repetition with the owning rule named is a plan-time judgement the tokenizer
/// cannot make. What is rejected here are spellings whose digits cannot denote a
/// count (overflow, `{2,`, `{2,3`) and a lower bound that was left out (`{,3}`).
///
/// A `{` followed by no digit at all is not reported as a malformed count but as the
/// invalid character it is: the file grammar has no other use for a brace, so a
/// wrapper block such as `lexer { … }` is diagnosed at the brace itself rather than
/// being described as a broken count the author never wrote.
fn scan_count(source: &str, i: usize) -> Result<(u32, Option<u32>, usize), LexerSourceError> {
	let malformed = |end: usize| LexerSourceError {
		kind: LexerSourceErrorKind::MalformedCount,
		span: Span { start: i, end },
	};
	let digits_at = |start: usize| {
		let mut end = start;
		while matches!(source.get(end..end + 1), Some(d) if d.chars().all(|c| c.is_ascii_digit()) && !d.is_empty())
		{
			end += 1;
		}
		end
	};
	let min_end = digits_at(i + 1);
	if min_end == i + 1 && source.get(min_end..min_end + 1) != Some(",") {
		return Err(LexerSourceError {
			kind: LexerSourceErrorKind::InvalidCharacter('{'),
			span: Span { start: i, end: i + 1 },
		});
	}
	let min: u32 = source[i + 1..min_end].parse().map_err(|_| malformed(min_end))?;
	let mut j = min_end;
	// The lower bound is mandatory: `{,3}` would otherwise read as "zero to three",
	// which is not what an author who left the lower bound out means to say.
	let max = if source.get(j..j + 1) == Some(",") {
		j += 1;
		let max_end = digits_at(j);
		if max_end == j {
			// `{m,}` is the open upper bound: no digits after the separator is the
			// spelling, not an omission, and the closing-brace check below is what turns
			// `{m,x}` into an error.
			None
		} else {
			let parsed = source[j..max_end].parse::<u32>().map_err(|_| malformed(max_end))?;
			j = max_end;
			Some(parsed)
		}
	} else {
		Some(min)
	};
	if source.get(j..j + 1) != Some("}") {
		// A count group cut off by end of input has no character to point past, so the
		// span clamps to the source length like every other unterminated form in this
		// lexer: consumers slice the reported span out of the source, and an end one
		// byte past it panics in any diagnostic that renders a snippet.
		return Err(malformed((j + 1).min(source.len())));
	}
	Ok((min, max, j + 1))
}

fn scan_class(source: &str, i: usize) -> Result<(String, usize), LexerSourceError> {
	let bytes = source.as_bytes();
	let start = i;
	let mut j = i + 1; // past '['
	let content_start = j;
	let mut in_quote = false;
	// Offset of the `"` that opened the quoted element currently being scanned. An
	// unterminated quoted element runs to the line end or to end of input, and the
	// author's fix site is that opening quote, not the line terminator the scan
	// happened to stop on: `[^" \\]` is a missing closing quote, and reporting the
	// newline alone sends the author hunting for a stray line ending.
	let mut quote_open = 0;
	let mut escaped = false;
	let mut closed = false;
	while j < source.len() {
		let c = source[j..].chars().next().expect("valid char boundary");
		if in_quote {
			if escaped {
				escaped = false;
				j += c.len_utf8();
			} else if c == '\\' {
				escaped = true;
				j += 1;
			} else if c == '"' {
				in_quote = false;
				j += 1;
			} else if is_line_terminator(c) {
				// A quoted element cannot cross a line end, so the line terminator is
				// the consequence and the unclosed quote is the cause: report the quote,
				// and carry the class opening so a renderer can name both.
				return Err(LexerSourceError {
					kind: LexerSourceErrorKind::UnterminatedClassQuote {
						class: Span { start, end: start + 1 },
					},
					span: Span { start: quote_open, end: quote_open + 1 },
				});
			} else {
				j += c.len_utf8();
			}
		} else {
			match c {
				'"' => {
					in_quote = true;
					quote_open = j;
					j += 1;
				}
				']' => {
					closed = true;
					j += 1;
					break;
				}
				'\\' => {
					// Escape introducer. Consume the escaped character so a `\]`
					// (literal `]`) or `\\` does not terminate or confuse the
					// class scan. The class parser decodes the escape.
					j += 1; // the backslash
					if j < source.len() {
						let ec = source[j..].chars().next().expect("valid char boundary");
						if is_line_terminator(ec) {
							let end = if ec == '\r' && bytes.get(j + 1) == Some(&b'\n') {
								j + 2
							} else {
								j + ec.len_utf8()
							};
							return Err(LexerSourceError {
								kind: LexerSourceErrorKind::NewlineInClass,
								span: Span { start: j, end },
							});
						}
						j += ec.len_utf8();
					}
				}
				_ if is_line_terminator(c) => {
					let end =
						if c == '\r' && bytes.get(j + 1) == Some(&b'\n') { j + 2 } else { j + c.len_utf8() };
					return Err(LexerSourceError {
						kind: LexerSourceErrorKind::NewlineInClass,
						span: Span { start: j, end },
					});
				}
				_ => j += c.len_utf8(),
			}
		}
	}
	if !closed {
		if in_quote {
			// End of input inside a quoted element: the same missing closing quote as
			// the line-end case above, diagnosed at the quote that was never closed.
			return Err(LexerSourceError {
				kind: LexerSourceErrorKind::UnterminatedClassQuote {
					class: Span { start, end: start + 1 },
				},
				span: Span { start: quote_open, end: quote_open + 1 },
			});
		}
		return Err(LexerSourceError {
			kind: LexerSourceErrorKind::UnterminatedClass,
			span: Span { start, end: source.len() },
		});
	}
	let content = source[content_start..j - 1].to_string();
	Ok((content, j))
}

fn is_ident_start(c: char) -> bool { c.is_ascii_alphabetic() || c == '_' }
fn is_ident_continue(c: char) -> bool { c.is_ascii_alphanumeric() || c == '_' }

/// The authored lexer-source line-comment terminator set: the Unicode newline
/// characters. A `#` comment ends before the next of these; the terminating
/// character is retained as a declaration or continuation token. CRLF is one
/// logical newline with a span covering both original bytes. Identical to the
/// grammar-source comment terminator set.
pub(super) fn is_line_terminator(c: char) -> bool {
	matches!(
		c,
		'\u{000A}' | '\u{000B}' | '\u{000C}' | '\u{000D}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
	)
}
