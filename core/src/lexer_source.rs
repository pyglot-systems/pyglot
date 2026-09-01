//! Authored textual lexer-definition frontend.
//!
//! A small generic source language for lexical definitions that lowers into the
//! existing programmatic [`LexicalSpec`] model. This is the authored-language
//! route for lexical definitions, analogous in role to the parser grammar-source
//! frontend for syntax:
//!
//! ```text
//! lexer source
//!   -> tokenize / parse / resolve
//!   -> LexicalSpec
//!   -> GlobalScannerPlan
//!   -> GlobalScanner
//! ```
//!
//! This frontend owns authored **source syntax and name resolution** (rule
//! names, patterns, dispositions, explicit dominance). It deliberately does
//! **not** validate regex/scanner semantics: that is the existing canonical
//! responsibility of `GlobalScannerPlan::build_default`, which rejects invalid,
//! nullable, empty, look-around, non-UTF-8, or non-greedy regexes and detects
//! unresolved lexical competition. Do not duplicate that semantic validation
//! here merely to produce an earlier rejection — it would create a second regex
//! semantic owner.
//!
//! It deliberately reuses the existing lexical semantic model rather than
//! replacing it: authored literal rules become [`crate::lex::LexicalRule`]s with
//! a literal [`crate::lex::Pattern`], authored regex rules become regex
//! [`crate::lex::Pattern`]s, an emitted token identity becomes
//! [`crate::lex::Disposition::Emit`], a `skip` rule becomes
//! [`crate::lex::Disposition::Skip`], and an authored `A > B` relation becomes
//! an explicit lexical-dominance edge.
//!
//! The source language (declaration model compatible with later composition into
//! a language-environment model) is:
//!
//! ```text
//! # emit parser terminal NAME (rule name sugar)
//! NAME = PATTERN
//! # emit parser terminal TERMINAL
//! NAME = PATTERN -> TERMINAL
//! # skip/trivia rule
//! NAME = PATTERN -> skip
//!
//! # explicit non-transitive lexical dominance
//! A > B
//! ```
//!
//! A lexer-source file is the declaration list directly; there is no enclosing
//! `lexer { ... }` wrapper. A logical newline normally separates complete
//! declarations. A semicolon is an explicit hard separator, allowing declarations
//! on the same line, and is also accepted after the final declaration. Horizontal
//! whitespace by itself never separates declarations. Newlines continue an
//! incomplete RHS after `=`, and a disposition arrow may begin on the following
//! line. Declaration names, `=`, dominance syntax, and the arrow's disposition
//! remain together on their respective lines; newline is not a generic
//! token-by-token continuation mechanism.
//!
//! `#` starts an ordinary line comment: trivia of the lexer-source
//! meta-language, consumed while reading the source and never emitted into the
//! returned [`LexicalSpec`] (it creates no [`crate::lex::LexicalRule`], consumes
//! no rule identity, and is not target skip/dominance/provenance). A comment
//! runs to the end of the line (before any Unicode newline); a `#` inside a
//! quoted literal or raw regex remains literal pattern content.
//! `PATTERN` is either a quoted literal (`"+"`) or a raw regex literal
//! (`/[A-Za-z_][A-Za-z0-9_]*/`). Rule identity (`NAME`) and emitted parser
//! terminal identity may differ (e.g. `DECIMAL` and `HEX` both emitting
//! `NUMBER`), and `skip` is an explicit disposition. Dominance is explicit and
//! directed, never inferred from declaration order.
//!
//! A raw regex literal is delimited by unescaped `/`; a slash that should be
//! part of the pattern is written `\/` and is retained verbatim in the regex
//! source (e.g. `/a\/b/` denotes the pattern `a\/b`, which matches the literal
//! text `a/b`). Quoted literals admit the same escapes as parser grammar
//! source (`\"`, `\\`, `\n`, `\r`, `\t`); a raw logical newline inside a
//! quoted literal is rejected as a newline-in-string error.

use std::collections::HashMap;

use crate::lex::LexicalSpec;

/// Half-open UTF-8 byte range `[start, end)` into lexer-source text.
///
/// Domain-distinct from grammar-source `Span` and target-input `TargetSpan`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
	pub start: usize,
	pub end: usize,
}

/// Structured failure while parsing authored lexer source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexerSourceError {
	pub kind: LexerSourceErrorKind,
	pub span: Span,
}

/// Lexical, source-syntax, and semantic-resolution failure kinds for the
/// lexer-source frontend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LexerSourceErrorKind {
	/// A character that is not valid lexer-source syntax.
	InvalidCharacter(char),
	ExpectedRuleName,
	ExpectedEquals,
	ExpectedPattern,
	ExpectedSkipOrTerminal,
	/// A completed declaration was not followed by a logical newline,
	/// semicolon, or end of file.
	ExpectedDeclarationSeparator,
	UnterminatedString,
	UnterminatedRegex,
	/// A raw logical newline appeared inside a quoted literal.
	NewlineInString,
	/// An escape sequence that is not in the supported set.
	UnsupportedEscape(char),
	/// A rule with this name was declared more than once.
	DuplicateRule(String),
	/// A dominance relation referenced a rule with this name that was never
	/// declared (at the exact authored occurrence of that name).
	UnknownRuleInDominance(String),
	/// A dominance relation declared a rule as dominating itself.
	SelfDominance(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Tok {
	Ident(String),
	String(String),
	Regex(String),
	Eq,
	Arrow,
	Gt,
	Semi,
	Newline,
	Eof,
}

struct LexToken {
	kind: Tok,
	span: Span,
}

fn lex(source: &str) -> Result<Vec<LexToken>, LexerSourceError> {
	let mut out = Vec::new();
	let bytes = source.as_bytes();
	let mut i = 0usize;
	while i < source.len() {
		let ch = source[i..].chars().next().expect("valid char boundary");
		if is_line_terminator(ch) {
			let end =
				if ch == '\r' && bytes.get(i + 1) == Some(&b'\n') { i + 2 } else { i + ch.len_utf8() };
			out.push(LexToken { kind: Tok::Newline, span: Span { start: i, end } });
			i = end;
			continue;
		}
		if ch.is_whitespace() {
			i += ch.len_utf8();
			continue;
		}
		if ch == '#' {
			// Authored lexer-source trivia: consume a `#` line comment up to
			// (not including) the next Unicode newline. It produces no returned
			// LexicalRule and no token; only the meta-language skips it.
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
		match ch {
			'=' => {
				out.push(LexToken { kind: Tok::Eq, span: Span { start, end: i + 1 } });
				i += 1;
			}
			';' => {
				out.push(LexToken { kind: Tok::Semi, span: Span { start, end: i + 1 } });
				i += 1;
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
						let decoded = match next {
							'"' => '"',
							'\\' => '\\',
							'n' => '\n',
							'r' => '\r',
							't' => '\t',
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

fn is_ident_start(c: char) -> bool { c.is_ascii_alphabetic() || c == '_' }
fn is_ident_continue(c: char) -> bool { c.is_ascii_alphanumeric() || c == '_' }

/// The authored lexer-source line-comment terminator set: the Unicode newline
/// characters. A `#` comment ends before the next of these; the terminating
/// character is retained as a declaration or continuation token. CRLF is one
/// logical newline with a span covering both original bytes. Identical to the
/// grammar-source comment terminator set.
fn is_line_terminator(c: char) -> bool {
	matches!(
		c,
		'\u{000A}' | '\u{000B}' | '\u{000C}' | '\u{000D}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
	)
}

/// Parses authored lexer-source text into the existing [`LexicalSpec`] semantic
/// model.
///
/// The returned [`LexicalSpec`] is semantically equivalent to what the
/// programmatic [`crate::lex::LexicalSpecBuilder`] API would produce for the
/// same rules (same rule order, patterns, emit/skip dispositions, and explicit
/// dominance), and in addition retains each authored rule name as `LexicalRule`
/// provenance so scanner-generation diagnostics can identify the authored rule.
/// It is then compiled and validated by
/// [`crate::lex::GlobalScannerPlan::build_default`].
pub fn parse(source: &str) -> Result<LexicalSpec, LexerSourceError> {
	let tokens = lex(source)?;
	let mut p = Parser { tokens: &tokens, pos: 0 };
	p.parse_spec()
}

struct Parser<'a> {
	tokens: &'a [LexToken],
	pos: usize,
}

impl<'a> Parser<'a> {
	fn peek(&self) -> &'a Tok { &self.tokens[self.pos].kind }
	fn span(&self) -> Span { self.tokens[self.pos].span }
	fn bump(&mut self) {
		if self.pos + 1 < self.tokens.len() {
			self.pos += 1;
		}
	}
	fn error<T>(&self, kind: LexerSourceErrorKind) -> Result<T, LexerSourceError> {
		Err(LexerSourceError { kind, span: self.span() })
	}
	fn skip_newlines(&mut self) {
		while matches!(self.peek(), Tok::Newline) {
			self.bump();
		}
	}
	fn skip_newlines_before_arrow(&mut self) {
		let mut next = self.pos;
		while matches!(self.tokens[next].kind, Tok::Newline) {
			next += 1;
		}
		if matches!(self.tokens[next].kind, Tok::Arrow) {
			self.pos = next;
		}
	}

	fn parse_spec(&mut self) -> Result<LexicalSpec, LexerSourceError> {
		let mut builder = crate::lex::LexicalSpec::builder();
		let mut rule_ids: HashMap<String, crate::lex::LexicalRuleId> = HashMap::new();
		// (dominant name, dominant occurrence span, submissive name, submissive
		// occurrence span). Operand spans are retained so an unresolved name is
		// diagnosed at the exact authored occurrence, not at a later position.
		let mut dominance: Vec<(String, Span, String, Span)> = Vec::new();

		self.skip_newlines();
		while !matches!(self.peek(), Tok::Eof) {
			if !matches!(self.peek(), Tok::Ident(_)) {
				return self.error(LexerSourceErrorKind::ExpectedRuleName);
			}
			self.declaration(&mut builder, &mut rule_ids, &mut dominance)?;
			match self.peek() {
				Tok::Semi => {
					self.bump();
					self.skip_newlines();
				}
				Tok::Newline => self.skip_newlines(),
				Tok::Eof => {}
				_ => return self.error(LexerSourceErrorKind::ExpectedDeclarationSeparator),
			}
		}

		// Resolve authored dominance relations after all rules are known, so
		// declaration order never becomes name-resolution semantics.
		for (dom, dom_span, sub, sub_span) in dominance {
			let dom_id = *rule_ids.get(&dom).ok_or_else(|| LexerSourceError {
				kind: LexerSourceErrorKind::UnknownRuleInDominance(dom.clone()),
				span: dom_span,
			})?;
			let sub_id = *rule_ids.get(&sub).ok_or_else(|| LexerSourceError {
				kind: LexerSourceErrorKind::UnknownRuleInDominance(sub.clone()),
				span: sub_span,
			})?;
			builder.dominates(dom_id, sub_id);
		}

		Ok(builder.build())
	}

	fn declaration(
		&mut self,
		builder: &mut crate::lex::LexicalSpecBuilder,
		rule_ids: &mut HashMap<String, crate::lex::LexicalRuleId>,
		dominance: &mut Vec<(String, Span, String, Span)>,
	) -> Result<(), LexerSourceError> {
		let Tok::Ident(name) = self.peek().clone() else {
			return self.error(LexerSourceErrorKind::ExpectedRuleName);
		};
		let name_span = self.span();
		self.bump();
		match self.peek() {
			Tok::Gt => {
				// dominance: A > B
				self.bump();
				let Tok::Ident(sub) = self.peek().clone() else {
					return self.error(LexerSourceErrorKind::ExpectedRuleName);
				};
				let sub_span = self.span();
				self.bump();
				if name == sub {
					return Err(LexerSourceError {
						kind: LexerSourceErrorKind::SelfDominance(name),
						span: name_span,
					});
				}
				dominance.push((name, name_span, sub, sub_span));
				Ok(())
			}
			Tok::Eq => {
				self.bump();
				self.skip_newlines();
				if rule_ids.contains_key(&name) {
					return Err(LexerSourceError {
						kind: LexerSourceErrorKind::DuplicateRule(name),
						span: name_span,
					});
				}
				let pattern = match self.peek() {
					Tok::String(s) => {
						let s = s.clone();
						self.bump();
						Some(crate::lex::Pattern::Literal(s))
					}
					Tok::Regex(r) => {
						let r = r.clone();
						self.bump();
						Some(crate::lex::Pattern::Regex(r))
					}
					_ => None,
				};
				let Some(pattern) = pattern else {
					return self.error(LexerSourceErrorKind::ExpectedPattern);
				};
				self.skip_newlines_before_arrow();
				// Disposition: optional `-> (TERMINAL | skip)`; default emits a
				// parser terminal named after the rule (sugar that lowers to the
				// canonical model).
				let disposition = if matches!(self.peek(), Tok::Arrow) {
					self.bump();
					match self.peek().clone() {
						Tok::Ident(t) => {
							if t == "skip" {
								self.bump();
								Disposition::Skip
							} else {
								self.bump();
								Disposition::Emit(t)
							}
						}
						_ => return self.error(LexerSourceErrorKind::ExpectedSkipOrTerminal),
					}
				} else {
					Disposition::Emit(name.clone())
				};

				// Lower through `rule_with_provenance` so the authored rule name is
				// retained as source provenance on the resulting `LexicalRule`.
				// This lets scanner-generation diagnostics (conflicts and
				// rule-scoped failures) identify the authored rule, not just an
				// opaque snapshot-local `LexicalRuleId`. Provenance is evidence,
				// distinct from lexical rule identity and from parser terminal
				// identity.
				let lex_disposition = match disposition {
					Disposition::Emit(t) => {
						crate::lex::Disposition::Emit(crate::pilot::token::TerminalSymbol::terminal(t))
					}
					Disposition::Skip => crate::lex::Disposition::Skip,
				};
				let id = builder.rule_with_provenance(pattern, lex_disposition, name.clone());
				rule_ids.insert(name, id);
				Ok(())
			}
			_ => self.error(LexerSourceErrorKind::ExpectedEquals),
		}
	}
}

enum Disposition {
	Emit(String),
	Skip,
}
