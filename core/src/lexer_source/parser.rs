//! Parses authored lexer-source tokens into a source-faithful snapshot and
//! performs source-local validation.
//!
//! This module owns authored source syntax and source namespaces (rule and
//! fragment names, dominance operands) and source spans. It does **not** perform
//! scanner/regular-language semantic validation; that is the canonical
//! responsibility of [`crate::lex::GlobalScannerPlan::build_default`]. It
//! produces [`SourceLexerSpec`], which an explicit lowering step maps to the
//! semantic [`crate::lex::LexicalSpec`].

use std::collections::HashMap;

use super::LexerSourceError;
use super::LexerSourceErrorKind;
use super::Span;
use super::ast::{
	OccurrenceId, SourceDeclaration, SourceDisposition, SourceDominance, SourceExpression,
	SourceExpressionKind, SourceFragment, SourceLexerSpec, SourcePattern, SourceRange, SourceRule,
};
use super::lexer::{LexToken, Tok};

/// Parses one authored lexer-source snapshot from its token stream.
pub(super) struct Parser<'a> {
	tokens: &'a [LexToken],
	pos: usize,
	next_id: usize,
}

impl<'a> Parser<'a> {
	pub(super) fn new(tokens: &'a [LexToken]) -> Self { Self { tokens, pos: 0, next_id: 0 } }

	fn id(&mut self) -> OccurrenceId {
		let id = OccurrenceId(self.next_id);
		self.next_id += 1;
		id
	}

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

	/// The index of the first token at or after `k` that is not a newline.
	fn first_non_newline(&self, mut k: usize) -> usize {
		while k < self.tokens.len() && matches!(self.tokens[k].kind, Tok::Newline) {
			k += 1;
		}
		k
	}

	/// Whether a newline at `k` (followed by further newlines) begins a new
	/// declaration: a `fragment` keyword, or an `IDENT` followed by `=` or `>`.
	fn newline_starts_declaration(&self, k: usize) -> bool {
		let k = self.first_non_newline(k);
		match &self.tokens.get(k).map(|t| &t.kind) {
			Some(Tok::Fragment) => true,
			Some(Tok::Ident(_)) => {
				matches!(self.tokens.get(k + 1).map(|t| &t.kind), Some(Tok::Eq) | Some(Tok::Gt))
			}
			_ => false,
		}
	}

	/// Whether a newline at `k` is followed (past further newlines) by a postfix
	/// operator, so the newline continues a postfix that begins on the next line.
	fn newline_precedes_postfix(&self, k: usize) -> bool {
		let k = self.first_non_newline(k);
		matches!(
			self.tokens.get(k).map(|t| &t.kind),
			Some(Tok::Question) | Some(Tok::Star) | Some(Tok::Plus)
		)
	}

	pub(super) fn parse(&mut self) -> Result<SourceLexerSpec, LexerSourceError> {
		// The complete authored declaration sequence is a first-class
		// source-fidelity property: every rule, fragment, and dominance relation
		// is recorded in `declarations` in authored order. Preserving this order
		// is NOT declaration-order lexical priority (the scanner explicitly
		// rejects declaration order as implicit priority); it is source fidelity.
		let mut declarations: Vec<SourceDeclaration> = Vec::new();
		// Source namespaces are typed and separate: a fragment name and a rule
		// name may coincide without conflation because expression references
		// resolve only in the fragment namespace and dominance only in the rule
		// namespace. Duplicates within one namespace are source errors.
		let mut rule_names: HashMap<String, ()> = HashMap::new();
		let mut fragment_names: HashMap<String, ()> = HashMap::new();

		self.skip_newlines();
		while !matches!(self.peek(), Tok::Eof) {
			if !matches!(self.peek(), Tok::Ident(_) | Tok::Fragment) {
				return self.error(LexerSourceErrorKind::ExpectedRuleName);
			}
			if matches!(self.peek(), Tok::Fragment) {
				let fragment = self.fragment_declaration(&mut fragment_names)?;
				declarations.push(SourceDeclaration::Fragment(fragment));
			} else {
				let decl = self.rule_or_dominance_declaration(&mut rule_names)?;
				declarations.push(decl);
			}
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

		// Resolve authored dominance operands after all rules are known, so
		// declaration order never becomes name-resolution semantics. Operands
		// resolve only in the rule namespace (a fragment is not a competitor and
		// cannot dominate or be dominated).
		for d in declarations.iter().filter_map(|d| match d {
			SourceDeclaration::Dominance(d) => Some(d),
			_ => None,
		}) {
			if !rule_names.contains_key(&d.dominant) {
				return Err(LexerSourceError {
					kind: LexerSourceErrorKind::UnknownRuleInDominance(d.dominant.clone()),
					span: d.dominant_span,
				});
			}
			if !rule_names.contains_key(&d.submissive) {
				return Err(LexerSourceError {
					kind: LexerSourceErrorKind::UnknownRuleInDominance(d.submissive.clone()),
					span: d.submissive_span,
				});
			}
		}
		Ok(SourceLexerSpec::new(declarations))
	}

	/// Parses a `fragment NAME = expression` declaration, recording the authored
	/// occurrence in the fragment namespace. A fragment is a reusable named
	/// fragment, never a scanner competitor, and carries no disposition.
	fn fragment_declaration(
		&mut self,
		fragment_names: &mut HashMap<String, ()>,
	) -> Result<SourceFragment, LexerSourceError> {
		let start_span = self.span();
		self.bump(); // consume `fragment`
		let Tok::Ident(name) = self.peek().clone() else {
			return self.error(LexerSourceErrorKind::ExpectedFragmentName);
		};
		let name_span = self.span();
		self.bump();
		if !matches!(self.peek(), Tok::Eq) {
			return self.error(LexerSourceErrorKind::ExpectedEquals);
		}
		self.bump();
		self.skip_newlines();
		if matches!(self.peek(), Tok::Regex(_)) {
			// A fragment is a native expression; a raw regex cannot be a
			// fragment (raw regex is a whole-rule pattern only).
			return self.error(LexerSourceErrorKind::RawRegexInExpression);
		}
		if fragment_names.contains_key(&name) {
			return Err(LexerSourceError {
				kind: LexerSourceErrorKind::DuplicateFragment(name),
				span: name_span,
			});
		}
		let expression = self.expression()?;
		fragment_names.insert(name.clone(), ());
		Ok(SourceFragment {
			name,
			name_span,
			span: Span { start: start_span.start, end: expression.span.end },
			expression,
		})
	}

	/// Parses a rule declaration (`NAME = ...`) or a dominance relation
	/// (`A > B`) into an ordered [`SourceDeclaration`].
	fn rule_or_dominance_declaration(
		&mut self,
		rule_names: &mut HashMap<String, ()>,
	) -> Result<SourceDeclaration, LexerSourceError> {
		let start_span = self.span();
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
				Ok(SourceDeclaration::Dominance(SourceDominance {
					dominant: name,
					dominant_span: name_span,
					submissive: sub,
					submissive_span: sub_span,
					// Whole-declaration extent: dominant-name start through
					// submissive-name end, excluding any separator/trailing
					// comment, consistently with rule/fragment declaration spans.
					span: Span { start: name_span.start, end: sub_span.end },
				}))
			}
			Tok::Eq => {
				// rule: NAME = rhs [-> (TERMINAL | skip)]
				self.bump();
				self.skip_newlines();
				if rule_names.contains_key(&name) {
					return Err(LexerSourceError {
						kind: LexerSourceErrorKind::DuplicateRule(name),
						span: name_span,
					});
				}
				let pattern = self.rhs()?;
				self.skip_newlines_before_arrow();
				let disposition = self.disposition()?;
				let end = match &disposition {
					SourceDisposition::Emit { span, .. } | SourceDisposition::Skip { span } => span.end,
					SourceDisposition::ImplicitEmit => pattern_end(&pattern),
				};
				rule_names.insert(name.clone(), ());
				Ok(SourceDeclaration::Rule(SourceRule {
					name,
					name_span,
					span: Span { start: start_span.start, end },
					pattern,
					disposition,
				}))
			}
			_ => self.error(LexerSourceErrorKind::ExpectedEquals),
		}
	}

	/// Parses the optional disposition after a rule RHS. Defaults to emitting a
	/// parser terminal named after the rule.
	fn disposition(&mut self) -> Result<SourceDisposition, LexerSourceError> {
		if !matches!(self.peek(), Tok::Arrow) {
			return Ok(SourceDisposition::ImplicitEmit);
		}
		self.bump();
		match self.peek().clone() {
			Tok::Ident(t) => {
				let span = self.span();
				self.bump();
				if t == "skip" {
					Ok(SourceDisposition::Skip { span })
				} else {
					Ok(SourceDisposition::Emit { terminal: t, span })
				}
			}
			_ => self.error(LexerSourceErrorKind::ExpectedSkipOrTerminal),
		}
	}

	/// Parses a rule's consuming pattern into the source [`SourcePattern`]:
	///
	/// - a whole-rule raw regex literal (`Regex`, the deliberately opaque
	///   parallel/reference path);
	/// - a native source expression (`Regular`), which uniformly includes a
	///   bare or grouped quoted literal.
	///
	/// Whether a lowered native expression deserves the semantic
	/// [`crate::lex::Pattern::Literal`] specialization (a lone exact literal) or
	/// [`crate::lex::Pattern::Regular`] is decided by semantic lowering, not
	/// here: grouping is precedence-only source structure the semantic layer
	/// does not observe, so whether the author grouped a literal cannot affect
	/// the lowered `Pattern`.
	fn rhs(&mut self) -> Result<SourcePattern, LexerSourceError> {
		if let Tok::Regex(regex) = self.peek().clone() {
			let span = self.span();
			self.bump();
			// A raw regex is a whole-rule pattern; combining it with native
			// expression atoms is a source-syntax error.
			if !matches!(self.peek(), Tok::Arrow | Tok::Semi | Tok::Newline | Tok::Eof) {
				return self.error(LexerSourceErrorKind::RawRegexInExpression);
			}
			return Ok(SourcePattern::Regex { source: regex, span });
		}
		let expr = self.expression()?;
		Ok(SourcePattern::Regular(expr))
	}

	fn expression(&mut self) -> Result<SourceExpression, LexerSourceError> {
		let first = self.sequence()?;
		let mut parts = vec![first];
		while matches!(self.peek(), Tok::Pipe) {
			self.bump();
			self.skip_newlines();
			if matches!(self.peek(), Tok::Pipe | Tok::RParen | Tok::Semi | Tok::Eof | Tok::Newline) {
				return self.error(LexerSourceErrorKind::EmptyAlternative);
			}
			parts.push(self.sequence()?);
		}
		if parts.len() == 1 {
			Ok(parts.remove(0))
		} else {
			let span = Span { start: parts[0].span.start, end: parts.last().unwrap().span.end };
			Ok(self.node(span, SourceExpressionKind::Alternation(parts)))
		}
	}

	fn sequence(&mut self) -> Result<SourceExpression, LexerSourceError> {
		let mut parts = Vec::new();
		loop {
			if matches!(self.peek(), Tok::Regex(_)) {
				return self.error(LexerSourceErrorKind::RawRegexInExpression);
			}
			if is_atom_start(self.peek()) {
				// Once a sequence has content, an apparent `IDENT =` / `IDENT >`
				// declaration header cannot be another sequence atom. Stop before
				// its identifier so a missing separator is diagnosed at the
				// header rather than after consuming the name as a reference.
				if !parts.is_empty()
					&& matches!(self.peek(), Tok::Ident(_))
					&& matches!(self.tokens.get(self.pos + 1).map(|t| &t.kind), Some(Tok::Eq) | Some(Tok::Gt))
				{
					break;
				}
				parts.push(self.postfix()?);
				continue;
			}
			if matches!(self.peek(), Tok::Newline) {
				if self.newline_starts_declaration(self.pos) {
					break;
				}
				self.skip_newlines();
				continue;
			}
			break;
		}
		if parts.is_empty() {
			self.error(LexerSourceErrorKind::ExpectedExpression)
		} else if parts.len() == 1 {
			Ok(parts.remove(0))
		} else {
			let span = Span { start: parts[0].span.start, end: parts.last().unwrap().span.end };
			Ok(self.node(span, SourceExpressionKind::Sequence(parts)))
		}
	}

	fn postfix(&mut self) -> Result<SourceExpression, LexerSourceError> {
		let atom = self.atom()?;
		if matches!(self.peek(), Tok::Newline) && self.newline_precedes_postfix(self.pos) {
			self.skip_newlines();
		}
		let op = match self.peek() {
			Tok::Question => Some(PostfixOp::Optional),
			Tok::Star => Some(PostfixOp::ZeroOrMore),
			Tok::Plus => Some(PostfixOp::OneOrMore),
			_ => None,
		};
		if let Some(op) = op {
			let op_span = self.span();
			self.bump();
			let inner = Box::new(atom);
			if matches!(self.peek(), Tok::Newline) && self.newline_precedes_postfix(self.pos) {
				self.skip_newlines();
			}
			if matches!(self.peek(), Tok::Question | Tok::Star | Tok::Plus) {
				return self.error(LexerSourceErrorKind::ChainedPostfix);
			}
			let span = Span { start: inner.span.start, end: op_span.end };
			let kind = match op {
				PostfixOp::Optional => SourceExpressionKind::Optional(inner),
				PostfixOp::ZeroOrMore => SourceExpressionKind::ZeroOrMore(inner),
				PostfixOp::OneOrMore => SourceExpressionKind::OneOrMore(inner),
			};
			return Ok(self.node(span, kind));
		}
		Ok(atom)
	}

	fn atom(&mut self) -> Result<SourceExpression, LexerSourceError> {
		let span = self.span();
		match self.peek().clone() {
			Tok::String(s) => {
				self.bump();
				Ok(self.node(span, SourceExpressionKind::Literal(s)))
			}
			Tok::Class(content) => {
				self.bump();
				let (negated, ranges) = parse_class(&content, span.start + 1)?;
				Ok(self.node(span, SourceExpressionKind::Class { negated, ranges }))
			}
			Tok::Ident(name) => {
				self.bump();
				Ok(self.node(span, SourceExpressionKind::Reference(name)))
			}
			Tok::LParen => {
				self.bump();
				self.skip_newlines();
				let inner = self.expression()?;
				self.skip_newlines();
				if !matches!(self.peek(), Tok::RParen) {
					return self.error(LexerSourceErrorKind::ExpectedRightParen);
				}
				let end = self.span().end;
				self.bump();
				let group_span = Span { start: span.start, end };
				Ok(self.node(group_span, SourceExpressionKind::Group(Box::new(inner))))
			}
			_ => self.error(LexerSourceErrorKind::ExpectedExpression),
		}
	}

	/// Constructs a source expression node, assigning its occurrence identity
	/// (post-order: this is called after children have been assigned).
	fn node(&mut self, span: Span, kind: SourceExpressionKind) -> SourceExpression {
		SourceExpression { id: self.id(), span, kind }
	}
}

/// The half-open end offset of a rule pattern (used as the declaration end for
/// an implicit disposition).
fn pattern_end(pattern: &SourcePattern) -> usize {
	match pattern {
		SourcePattern::Regex { span, .. } => span.end,
		SourcePattern::Regular(expr) => expr.span.end,
	}
}

/// A native-expression postfix operator.
#[derive(Clone, Copy)]
enum PostfixOp {
	Optional,
	ZeroOrMore,
	OneOrMore,
}

fn is_atom_start(tok: &Tok) -> bool {
	matches!(tok, Tok::Ident(_) | Tok::String(_) | Tok::Class(_) | Tok::LParen)
}

/// Parses the raw interior of a `[ ... ]` class into its negation flag and a
/// union of inclusive Unicode scalar ranges.
///
/// A `^` immediately after the opening `[` complements the class (`[^a-z]`);
/// elsewhere `^` is an ordinary scalar member (matching conventional regex
/// spelling). The ranges then follow the element grammar of
/// [`parse_class_ranges`].
fn parse_class(content: &str, base: usize) -> Result<(bool, Vec<SourceRange>), LexerSourceError> {
	if let Some(stripped) = content.strip_prefix('^') {
		let ranges = parse_class_ranges(stripped, base + 1)?;
		Ok((true, ranges))
	} else {
		let ranges = parse_class_ranges(content, base)?;
		Ok((false, ranges))
	}
}

/// Parses the raw interior of a `[ ... ]` class into a union of inclusive
/// Unicode scalar ranges. Elements are whitespace-separated single scalars or
/// `start-end` ranges; a bare `-` is always the range operator (a literal
/// hyphen must be quoted), and a quoted scalar must decode to exactly one
/// scalar. Reversed ranges are left as authored and diagnosed by the semantic
/// layer.
fn parse_class_ranges(content: &str, base: usize) -> Result<Vec<SourceRange>, LexerSourceError> {
	let mut ranges = Vec::new();
	let mut rel = 0usize;
	while rel < content.len() {
		// Skip horizontal whitespace between elements.
		while rel < content.len() {
			let c = content[rel..].chars().next().expect("valid char boundary");
			if c.is_whitespace() && !super::lexer::is_line_terminator(c) {
				rel += c.len_utf8();
			} else {
				break;
			}
		}
		if rel >= content.len() {
			break;
		}
		let (first, first_span, mut end_rel) = parse_class_scalar(content, base, rel)?;
		if content[end_rel..].starts_with('-') {
			let after = end_rel + 1;
			let invalid = || LexerSourceError {
				kind: LexerSourceErrorKind::InvalidClass('-'),
				span: Span { start: base + end_rel, end: base + after },
			};
			// A `-` is the range operator only when directly followed by a
			// scalar start; otherwise it is an orphan range hyphen.
			let next = content[after..].chars().next().ok_or_else(invalid)?;
			if next == ']'
				|| next == '-'
				|| (next.is_whitespace() && !super::lexer::is_line_terminator(next))
			{
				return Err(invalid());
			}
			let (second, second_span, end_after) = parse_class_scalar(content, base, after)?;
			let range_span = Span { start: first_span.start, end: second_span.end };
			ranges.push(SourceRange { start: first, end: second, span: range_span });
			end_rel = end_after;
		} else {
			ranges.push(SourceRange { start: first, end: first, span: first_span });
		}
		rel = end_rel;
	}
	Ok(ranges)
}

/// Parses one class scalar at relative offset `rel` into `content`, returning
/// the scalar, its span, and the relative offset just past it. A scalar is
/// either a bare character or a quoted single-scalar string.
fn parse_class_scalar(
	content: &str,
	base: usize,
	rel: usize,
) -> Result<(char, Span, usize), LexerSourceError> {
	let c = content[rel..].chars().next().expect("valid char boundary");
	let scalar_span = Span { start: base + rel, end: base + rel + c.len_utf8() };
	if c == '"' {
		let mut j = rel + 1;
		let mut value = String::new();
		let mut closed = false;
		while j < content.len() {
			let cc = content[j..].chars().next().expect("valid char");
			if cc == '"' {
				closed = true;
				j += 1;
				break;
			}
			if cc == '\\' {
				let next = content[j + 1..].chars().next().ok_or(LexerSourceError {
					kind: LexerSourceErrorKind::UnterminatedString,
					span: Span { start: base + rel, end: base + content.len() },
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
							span: Span { start: base + j, end: base + j + next.len_utf8() + 1 },
						});
					}
				};
				value.push(decoded);
				j += next.len_utf8() + 1;
				continue;
			}
			value.push(cc);
			j += cc.len_utf8();
		}
		if !closed {
			return Err(LexerSourceError {
				kind: LexerSourceErrorKind::UnterminatedString,
				span: Span { start: base + rel, end: base + content.len() },
			});
		}
		let mut chars = value.chars();
		let invalid = || LexerSourceError {
			kind: LexerSourceErrorKind::ClassScalarNotSingle,
			span: Span { start: base + rel, end: base + j },
		};
		let Some(first) = chars.next() else {
			return Err(invalid());
		};
		if chars.next().is_some() {
			return Err(invalid());
		}
		return Ok((first, Span { start: base + rel, end: base + j }, j));
	}
	// Bare scalar: a character, or a `\X` escape producing a character. The
	// escape set lets `\t`/`\n`/`\r` and literal `]`/`-`/`\`/`"` be written
	// without a quoted scalar. A literal U+0020 space is NOT a bare scalar:
	// whitespace separates class elements (and is skipped here), so a space
	// member is written as a quoted scalar (`" "`) — e.g. a whitespace class is
	// `[" " \t \r \n]`, never `[ \t\r\n]` (which drops the space).
	if c == '\\' {
		let esc = content[rel + 1..].chars().next().ok_or(LexerSourceError {
			kind: LexerSourceErrorKind::UnterminatedString,
			span: scalar_span,
		})?;
		let decoded = match esc {
			't' => '\t',
			'n' => '\n',
			'r' => '\r',
			'\\' => '\\',
			'"' => '"',
			']' => ']',
			'[' => '[',
			'-' => '-',
			'^' => '^',
			other => {
				return Err(LexerSourceError {
					kind: LexerSourceErrorKind::UnsupportedEscape(other),
					span: Span { start: base + rel, end: base + rel + 1 + esc.len_utf8() },
				});
			}
		};
		let end_rel = rel + 1 + esc.len_utf8();
		return Ok((decoded, Span { start: base + rel, end: base + end_rel }, end_rel));
	}
	if c.is_whitespace() || c == ']' || c == '-' || c == '"' {
		return Err(LexerSourceError {
			kind: LexerSourceErrorKind::InvalidClass(c),
			span: scalar_span,
		});
	}
	Ok((c, scalar_span, rel + c.len_utf8()))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::lexer_source::lexer::lex;

	fn snapshot(source: &str) -> SourceLexerSpec {
		let tokens = lex(source).expect("lex");
		Parser::new(&tokens).parse().expect("parse")
	}

	#[test]
	fn explicit_grouping_is_preserved_at_the_source_facing_phase() {
		// Grouping has no RegularExpression semantic effect and is erased during
		// semantic lowering, but the source-facing phase must retain it so the
		// authored structure survives to the correspondence boundary.
		let src = "fragment A = (\"a\" | \"b\")*";
		let snap = snapshot(src);
		let expr = &snap.fragments().next().unwrap().expression;
		assert!(matches!(expr.kind, SourceExpressionKind::ZeroOrMore(_)));
		let SourceExpressionKind::ZeroOrMore(inner) = &expr.kind else { unreachable!() };
		assert!(matches!(inner.kind, SourceExpressionKind::Group(_)));
	}

	#[test]
	fn equal_valued_authored_occurrences_keep_distinct_source_identities() {
		// Two `"a"` literals have equal regular-language semantics but are
		// distinct authored occurrences; snapshot-local occurrence identity must
		// keep them distinguishable source-side.
		let src = "fragment A = \"a\" \"a\"";
		let snap = snapshot(src);
		let expr = &snap.fragments().next().unwrap().expression;
		let SourceExpressionKind::Sequence(parts) = &expr.kind else { panic!("expected sequence") };
		assert_eq!(parts.len(), 2);
		assert_ne!(parts[0].id, parts[1].id, "distinct occurrences must have distinct ids");
		let SourceExpressionKind::Literal(a) = &parts[0].kind else { panic!() };
		let SourceExpressionKind::Literal(b) = &parts[1].kind else { panic!() };
		assert_eq!(a, b, "semantically equal values");
		assert_eq!(parts[0].span.start, 13);
		assert_eq!(parts[1].span.start, 17);
	}

	#[test]
	fn occurrence_ids_are_deterministic_within_an_identical_snapshot() {
		let src = "fragment A = (\"a\" | \"b\")*\nN = A+ -> NUM";
		let a = snapshot(src);
		let b = snapshot(src);

		fn collect(
			e: &SourceExpression,
			out: &mut Vec<(std::mem::Discriminant<SourceExpressionKind>, usize)>,
		) {
			out.push((std::mem::discriminant(&e.kind), e.id.0));
			match &e.kind {
				SourceExpressionKind::Sequence(v) | SourceExpressionKind::Alternation(v) => {
					v.iter().for_each(|c| collect(c, out));
				}
				SourceExpressionKind::Optional(x)
				| SourceExpressionKind::ZeroOrMore(x)
				| SourceExpressionKind::OneOrMore(x)
				| SourceExpressionKind::Group(x) => collect(x, out),
				_ => {}
			}
		}
		let snapshot_ids =
			|snap: &SourceLexerSpec| -> Vec<(std::mem::Discriminant<SourceExpressionKind>, usize)> {
				let mut v = Vec::new();
				for f in snap.fragments() {
					collect(&f.expression, &mut v);
				}
				for r in snap.rules() {
					if let SourcePattern::Regular(e) = &r.pattern {
						collect(e, &mut v);
					}
				}
				v
			};
		assert_eq!(snapshot_ids(&a), snapshot_ids(&b), "identical source -> identical ids");
	}

	#[test]
	fn occurrence_ids_are_unique_and_post_order_within_a_snapshot() {
		fn collect_post_order(expr: &SourceExpression, ids: &mut Vec<usize>) {
			match &expr.kind {
				SourceExpressionKind::Sequence(parts) | SourceExpressionKind::Alternation(parts) => {
					parts.iter().for_each(|part| collect_post_order(part, ids));
				}
				SourceExpressionKind::Optional(inner)
				| SourceExpressionKind::ZeroOrMore(inner)
				| SourceExpressionKind::OneOrMore(inner)
				| SourceExpressionKind::Group(inner) => collect_post_order(inner, ids),
				_ => {}
			}
			ids.push(expr.id.0);
		}

		let snap = snapshot(r#"fragment A = (("a" | "b") "c"?)+"#);
		let mut ids = Vec::new();
		collect_post_order(&snap.fragments().next().unwrap().expression, &mut ids);
		assert_eq!(ids, (0..ids.len()).collect::<Vec<_>>());
	}

	#[test]
	fn duplicate_fragment_is_a_source_error_in_the_fragment_namespace() {
		let src = "fragment A = [0-9]\nfragment A = [a-z]";
		let tokens = lex(src).expect("lex");
		let e = Parser::new(&tokens).parse().expect_err("duplicate fragment name");
		assert!(matches!(e.kind, LexerSourceErrorKind::DuplicateFragment(_)));
		assert_eq!(e.span.start, src.rfind("A = [a-z]").unwrap());
	}

	#[test]
	fn fragment_and_rule_namespaces_are_separate_and_allow_equal_spellings() {
		// A fragment and a rule may share a textual name because expression
		// references resolve only in the fragment namespace and dominance only
		// in the rule namespace.
		let src = "fragment A = [0-9]\nA = A+ -> NUM";
		let snap = snapshot(src);
		assert_eq!(snap.fragments().count(), 1);
		assert_eq!(snap.rules().count(), 1);
		assert_eq!(snap.fragments().next().unwrap().name, "A");
		assert_eq!(snap.rules().next().unwrap().name, "A");
	}

	#[test]
	fn source_rule_and_fragment_spans_are_exact_utf8_offsets() {
		let src = "fragment A = [0-9]\nB = A+ -> NUM";
		let snap = snapshot(src);
		assert_eq!(snap.fragments().next().unwrap().name_span, Span { start: 9, end: 10 });
		assert_eq!(snap.fragments().next().unwrap().span, Span { start: 0, end: 18 });
		assert_eq!(snap.rules().next().unwrap().name_span, Span { start: 19, end: 20 });
		assert_eq!(snap.rules().next().unwrap().span, Span { start: 19, end: 32 });
	}

	#[test]
	fn interleaved_declaration_order_is_preserved_in_the_snapshot() {
		// Complete authored declaration order (not just within-category order)
		// is a first-class source-fidelity property. Preserving it is unrelated
		// to lexical priority: the scanner still rejects declaration order as
		// implicit arbitration.
		let src = "fragment A = [0-9]\nR1 = A -> T1\nR1 > R2\nfragment B = [a-z]\nR2 = B -> T2";
		let snap = snapshot(src);
		use SourceDeclaration as D;
		let kinds: Vec<&str> = snap
			.declarations()
			.iter()
			.map(|d| match d {
				D::Rule(_) => "rule",
				D::Fragment(_) => "fragment",
				D::Dominance(_) => "dominance",
			})
			.collect();
		assert_eq!(kinds, ["fragment", "rule", "dominance", "fragment", "rule"]);
		// Typed views preserve within-category order and see every category.
		let fragments: Vec<&str> = snap.fragments().map(|f| f.name.as_str()).collect();
		let rules: Vec<&str> = snap.rules().map(|r| r.name.as_str()).collect();
		assert_eq!(fragments, ["A", "B"]);
		assert_eq!(rules, ["R1", "R2"]);
		assert_eq!(snap.dominance().count(), 1);

		// Every declaration carries an exact whole-declaration span, including
		// the dominance declaration (dominant-name start through submissive-name
		// end), so the snapshot really promises "exact span for every
		// declaration" across all SourceDeclaration variants.
		let spans: Vec<Span> = snap.declarations().iter().map(|d| d.span()).collect();
		assert_eq!(
			spans,
			[
				Span { start: 0, end: 18 },  // "fragment A = [0-9]"
				Span { start: 19, end: 31 }, // "R1 = A -> T1"
				Span { start: 32, end: 39 }, // "R1 > R2"
				Span { start: 40, end: 58 }, // "fragment B = [a-z]"
				Span { start: 59, end: 71 }, // "R2 = B -> T2"
			]
		);
	}

	#[test]
	fn grouped_and_bare_literals_are_distinct_source_side() {
		// Source fidelity keeps authored grouping and occurrence identity within
		// ONE snapshot: `"a"` is a bare Literal occurrence while `("a")` is a
		// Group occurrence wrapping a Literal occurrence, with distinct spans
		// and distinct snapshot-local occurrence ids. OccurrenceId is
		// snapshot-local, so ids are only compared within this single snapshot,
		// never across separately parsed snapshots. Semantic lowering
		// intentionally quotients both to the same literal language; that
		// quotient is a lowering decision, not a source-model collapse.
		let snap = snapshot("fragment BARE = \"a\"\nfragment GROUPED = (\"a\")");
		let mut frags = snap.fragments();
		let bare = frags.next().unwrap();
		let grouped = frags.next().unwrap();
		assert_eq!(bare.name, "BARE");
		assert_eq!(grouped.name, "GROUPED");
		let bare_expr = &bare.expression;
		let grouped_expr = &grouped.expression;
		assert!(matches!(bare_expr.kind, SourceExpressionKind::Literal(_)));
		assert!(matches!(grouped_expr.kind, SourceExpressionKind::Group(_)));
		let SourceExpressionKind::Group(inner) = &grouped_expr.kind else { unreachable!() };
		assert!(matches!(inner.kind, SourceExpressionKind::Literal(_)));
		assert_ne!(bare_expr.span, grouped_expr.span);
		assert_ne!(bare_expr.id, grouped_expr.id, "ids are distinct within one snapshot");
	}

	#[test]
	fn class_range_spans_are_retained() {
		let src = "fragment A = [0-9a-f]";
		let snap = snapshot(src);
		let expr = &snap.fragments().next().unwrap().expression;
		let SourceExpressionKind::Class { negated, ranges } = &expr.kind else {
			panic!("expected class")
		};
		assert!(!negated);
		assert_eq!(ranges.len(), 2);
		assert_eq!(ranges[0].span, Span { start: 14, end: 17 }); // "0-9"
		assert_eq!(ranges[1].span, Span { start: 17, end: 20 }); // "a-f"
	}

	#[test]
	fn quoted_class_scalar_spans_cover_complete_authored_occurrences() {
		let src = r#"fragment A = ["α"-"ω" "\t"]"#;
		let snap = snapshot(src);
		let expr = &snap.fragments().next().unwrap().expression;
		let SourceExpressionKind::Class { negated, ranges } = &expr.kind else {
			panic!("expected class")
		};
		assert!(!negated);
		assert_eq!(ranges.len(), 2);
		assert_eq!(&src[ranges[0].span.start..ranges[0].span.end], r#""α"-"ω""#);
		assert_eq!(&src[ranges[1].span.start..ranges[1].span.end], r#""\t""#);
	}

	#[test]
	fn source_local_resolution_reports_the_actual_occurrence() {
		let src = "A = [0-9]\nB = [a-z]\nA > MISSING";
		let tokens = lex(src).expect("lex");
		let e = Parser::new(&tokens).parse().expect_err("unknown rule in dominance");
		assert!(matches!(e.kind, LexerSourceErrorKind::UnknownRuleInDominance(n) if n == "MISSING"));
		let start = src.find("MISSING").unwrap();
		assert_eq!(e.span, Span { start, end: start + "MISSING".len() });
	}
}
