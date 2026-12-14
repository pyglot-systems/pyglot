use std::collections::{HashMap, VecDeque};

use super::ast::{Expression, ExpressionKind, NamedTerminal, RoleAnnotation, SourceRule};
use super::error::{GrammarSourceError, GrammarSourceErrorKind};
use super::lexer::{Lexer, Token, TokenKind, TokenStream};
use super::resolve::{LinkedTerminals, ValidatedGrammarSource, validate_and_resolve};
use super::span::{OccurrenceId, Span};
use crate::source_expr::{ExprCursor, ExprError, ExprToken, parse_expression};

struct Parser<S> {
	lexer: S,
	token: Token,
	lookahead: VecDeque<Token>,
	next_id: usize,
}

/// Previously completed source declaration occupying one declaration name.
#[derive(Clone, Copy)]
enum DeclarationKind {
	Rule,
	Terminal {
		// Collisions are diagnosed at the terminal declaration in either order.
		name_span: Span,
	},
}

impl<S: TokenStream> Parser<S> {
	fn new(mut lexer: S) -> Result<Self, GrammarSourceError> {
		let token = lexer.next()?;
		Ok(Self { lexer, token, lookahead: VecDeque::new(), next_id: 0 })
	}

	fn bump(&mut self) -> Result<(), GrammarSourceError> {
		self.token =
			if let Some(token) = self.lookahead.pop_front() { token } else { self.lexer.next()? };
		Ok(())
	}

	fn peek(&mut self, distance: usize) -> Result<Token, GrammarSourceError> {
		if distance == 0 {
			return Ok(self.token.clone());
		}
		while self.lookahead.len() < distance {
			self.lookahead.push_back(self.lexer.next()?);
		}
		Ok(self.lookahead[distance - 1].clone())
	}

	fn skip_newlines(&mut self) -> Result<(), GrammarSourceError> {
		while matches!(self.token.kind, TokenKind::Newline) {
			self.bump()?;
		}
		Ok(())
	}

	fn after_newlines(&mut self) -> Result<(usize, Token), GrammarSourceError> {
		debug_assert!(matches!(self.token.kind, TokenKind::Newline));
		let mut distance = 0;
		loop {
			let token = self.peek(distance)?;
			if !matches!(token.kind, TokenKind::Newline) {
				return Ok((distance, token));
			}
			distance += 1;
		}
	}

	fn newline_starts_declaration(&mut self) -> Result<bool, GrammarSourceError> {
		let (distance, token) = self.after_newlines()?;
		match token.kind {
			TokenKind::Terminal => Ok(true),
			TokenKind::Ident(name) => {
				let next = self.peek(distance + 1)?;
				Ok(
					matches!(&next.kind, TokenKind::Eq)
						|| (name == "axiom" && matches!(&next.kind, TokenKind::Ident(_))),
				)
			}
			_ => Ok(false),
		}
	}

	/// `axiom` is ordinary identifier text; only a declaration-position token not
	/// followed by `=` can begin the `axiom IDENT` directive. The `=` case remains
	/// an ordinary rule named `axiom`.
	fn starts_axiom_declaration(&mut self) -> Result<bool, GrammarSourceError> {
		if !matches!(&self.token.kind, TokenKind::Ident(name) if name == "axiom") {
			return Ok(false);
		}
		Ok(!matches!(&self.peek(1)?.kind, TokenKind::Eq))
	}

	fn newline_precedes_postfix(&mut self) -> Result<bool, GrammarSourceError> {
		let (_, token) = self.after_newlines()?;
		Ok(matches!(token.kind, TokenKind::Question | TokenKind::Star | TokenKind::Plus))
	}

	fn error<T>(&self, kind: GrammarSourceErrorKind) -> Result<T, GrammarSourceError> {
		self.error_at(kind, self.token.span)
	}

	fn error_at<T>(&self, kind: GrammarSourceErrorKind, span: Span) -> Result<T, GrammarSourceError> {
		Err(GrammarSourceError { kind, span })
	}

	fn declaration_end(&mut self, fallback: usize) -> Result<usize, GrammarSourceError> {
		match self.token.kind {
			TokenKind::Semi => {
				let end = self.token.span.end;
				self.bump()?;
				Ok(end)
			}
			TokenKind::Newline | TokenKind::Eof => Ok(fallback),
			_ => self.error(GrammarSourceErrorKind::ExpectedDeclarationSeparator),
		}
	}

	fn grammar(
		&mut self,
		linked: Option<&LinkedTerminals>,
	) -> Result<ValidatedGrammarSource, GrammarSourceError> {
		let mut rules = Vec::new();
		let mut named_terminals: Vec<NamedTerminal> = Vec::new();
		// Parser-local declaration-name index. `rules` and `named_terminals`
		// retain source order; this index provides keyed declaration diagnostics.
		// This is grammar-source parsing state, not generated-parser runtime state.
		let mut declarations: HashMap<String, DeclarationKind> = HashMap::new();
		let mut axiom = None;
		loop {
			self.skip_newlines()?;
			if matches!(self.token.kind, TokenKind::Eof) {
				break;
			}
			if self.starts_axiom_declaration()? {
				let span = self.token.span;
				// Duplicate directives are diagnosed before parsing their malformed tail.
				if axiom.is_some() {
					return Err(GrammarSourceError { kind: GrammarSourceErrorKind::DuplicateAxiom, span });
				}
				self.bump()?;
				let TokenKind::Ident(name) = self.token.kind.clone() else {
					return self.error(GrammarSourceErrorKind::ExpectedIdentifier);
				};
				let name_span = self.token.span;
				self.bump()?;
				let end = self.declaration_end(name_span.end)?;
				axiom = Some((name, Span { start: span.start, end }, name_span));
				continue;
			}
			match self.token.kind.clone() {
				TokenKind::Terminal => {
					self.bump()?;
					let TokenKind::Ident(name) = self.token.kind.clone() else {
						return self.error(GrammarSourceErrorKind::ExpectedIdentifier);
					};
					let name_span = self.token.span;
					// Check the declaration namespace before consuming the tail so an
					// already-known duplicate or collision cannot be masked by later syntax.
					if let Some(previous) = declarations.get(&name) {
						let kind = match previous {
							DeclarationKind::Terminal { .. } => GrammarSourceErrorKind::DuplicateTerminal(name),
							DeclarationKind::Rule => GrammarSourceErrorKind::TerminalNameCollision(name),
						};
						return Err(GrammarSourceError { kind, span: name_span });
					}
					self.bump()?;
					self.declaration_end(name_span.end)?;
					declarations.insert(name.clone(), DeclarationKind::Terminal { name_span });
					named_terminals.push(NamedTerminal { name, name_span });
				}
				TokenKind::Ident(name) => {
					let name_span = self.token.span;
					// Apply the same early diagnostic precedence to rule declarations.
					// Terminal/rule collisions continue to point at the terminal declaration.
					if let Some(previous) = declarations.get(&name) {
						let (kind, span) = match previous {
							DeclarationKind::Rule => (GrammarSourceErrorKind::DuplicateRule(name), name_span),
							DeclarationKind::Terminal { name_span } => {
								(GrammarSourceErrorKind::TerminalNameCollision(name), *name_span)
							}
						};
						return Err(GrammarSourceError { kind, span });
					}
					self.bump()?;
					if !matches!(self.token.kind, TokenKind::Eq) {
						return self.error(GrammarSourceErrorKind::ExpectedEquals);
					}
					self.bump()?;
					self.skip_newlines()?;
					let expression = self.expression(true)?;
					let end = self.declaration_end(expression.span.end)?;
					declarations.insert(name.clone(), DeclarationKind::Rule);
					rules.push(SourceRule {
						name,
						span: Span { start: name_span.start, end },
						name_span,
						expression,
					});
				}
				_ => return self.error(GrammarSourceErrorKind::ExpectedDeclaration),
			}
		}
		let Some((axiom, axiom_span, axiom_name_span)) = axiom else {
			return Err(GrammarSourceError {
				kind: GrammarSourceErrorKind::MissingAxiom,
				span: self.token.span,
			});
		};
		// A role name is one declaration per authored owner. Rejecting duplicate
		// labels keeps role identity explicit rather than silently merging two
		// unrelated source occurrences into one field.
		validate_role_names(&rules)?;
		validate_and_resolve(
			rules,
			axiom,
			axiom_span,
			axiom_name_span,
			self.next_id,
			named_terminals,
			linked,
		)
	}

	fn expression(&mut self, top_level: bool) -> Result<Expression, GrammarSourceError> {
		let mut cursor = GrammarCursor { parser: self };
		let mut id = OccurrenceId(cursor.parser.next_id);
		let expression = parse_expression(&mut cursor, top_level, &mut id)?;
		cursor.parser.next_id = id.0;
		Ok(expression)
	}
}

/// Grammar-specific token and role hooks for the shared source-expression parser.
struct GrammarCursor<'a, S> {
	parser: &'a mut Parser<S>,
}

impl<S: TokenStream> ExprCursor<Span, (), RoleAnnotation, GrammarSourceError>
	for GrammarCursor<'_, S>
{
	fn token(&self) -> ExprToken {
		match &self.parser.token.kind {
			TokenKind::Ident(name) => ExprToken::Ident(name.clone()),
			TokenKind::String(value) => ExprToken::String(value.clone()),
			TokenKind::LParen => ExprToken::LParen,
			TokenKind::RParen => ExprToken::RParen,
			TokenKind::Pipe => ExprToken::Pipe,
			TokenKind::Question => ExprToken::Question,
			TokenKind::Star => ExprToken::Star,
			TokenKind::Plus => ExprToken::Plus,
			TokenKind::Semi => ExprToken::Semi,
			TokenKind::Newline => ExprToken::Newline,
			TokenKind::Eof => ExprToken::Eof,
			_ => ExprToken::Other,
		}
	}

	fn annotation(&mut self) -> Result<Option<RoleAnnotation>, GrammarSourceError> {
		if !matches!(self.parser.token.kind, TokenKind::At) {
			return Ok(None);
		}
		let at_span = self.parser.token.span;
		self.parser.bump()?;
		let TokenKind::Ident(name) = self.parser.token.kind.clone() else {
			return self.parser.error(GrammarSourceErrorKind::ExpectedRoleName);
		};
		let name_span = self.parser.token.span;
		self.parser.bump()?;
		if !matches!(self.parser.token.kind, TokenKind::Ident(_) | TokenKind::String(_)) {
			return self
				.parser
				.error_at(GrammarSourceErrorKind::RoleRequiresAtomic, self.parser.token.span);
		}
		Ok(Some(RoleAnnotation {
			name,
			name_span,
			span: Span { start: at_span.start, end: name_span.end },
		}))
	}

	fn span(&self) -> Span { self.parser.token.span }
	fn bump(&mut self) -> Result<(), GrammarSourceError> { self.parser.bump() }
	fn is_atom_start(&self) -> bool {
		matches!(
			self.parser.token.kind,
			TokenKind::At | TokenKind::Ident(_) | TokenKind::String(_) | TokenKind::LParen
		)
	}
	fn atom(&mut self) -> Result<Option<()>, GrammarSourceError> { Ok(None) }
	fn newline_starts_declaration(&mut self) -> Result<bool, GrammarSourceError> {
		self.parser.newline_starts_declaration()
	}
	fn newline_precedes_postfix(&mut self) -> Result<bool, GrammarSourceError> {
		self.parser.newline_precedes_postfix()
	}
	fn ident_starts_declaration_header(&mut self) -> Result<bool, GrammarSourceError> {
		if !matches!(&self.parser.token.kind, TokenKind::Ident(_)) {
			return Ok(false);
		}
		Ok(matches!(&self.parser.peek(1)?.kind, TokenKind::Eq))
	}
	fn expression_error(&self, reason: ExprError) -> GrammarSourceError {
		let kind = match reason {
			ExprError::EmptyAlternative => GrammarSourceErrorKind::EmptyAlternative,
			ExprError::ExpectedExpression => GrammarSourceErrorKind::ExpectedExpression,
			ExprError::ExpectedRightParen => GrammarSourceErrorKind::ExpectedRightParen,
			ExprError::ChainedPostfix => GrammarSourceErrorKind::ChainedPostfix,
		};
		GrammarSourceError { kind, span: self.parser.token.span }
	}
}

/// Checks role uniqueness within each authored owner without conflating the
/// role namespace with grammar references or query-capture names.
fn validate_role_names(rules: &[SourceRule]) -> Result<(), GrammarSourceError> {
	fn visit(
		expression: &Expression,
		seen: &mut HashMap<String, Span>,
	) -> Result<(), GrammarSourceError> {
		if let Some(role) = &expression.annotation {
			if seen.contains_key(&role.name) {
				return Err(GrammarSourceError {
					kind: GrammarSourceErrorKind::DuplicateRole(role.name.clone()),
					span: role.name_span,
				});
			}
			seen.insert(role.name.clone(), role.name_span);
		}
		match &expression.kind {
			ExpressionKind::Group(inner)
			| ExpressionKind::Optional(inner)
			| ExpressionKind::ZeroOrMore(inner)
			| ExpressionKind::OneOrMore(inner) => visit(inner, seen)?,
			ExpressionKind::Sequence(parts) | ExpressionKind::Alternation(parts) => {
				for part in parts {
					visit(part, seen)?;
				}
			}
			ExpressionKind::Reference { .. } | ExpressionKind::Literal(_) => {}
			ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
				unreachable!("grammar source has no domain atoms or counted repetition")
			}
		}
		Ok(())
	}

	for rule in rules {
		visit(&rule.expression, &mut HashMap::new())?;
	}
	Ok(())
}

/// Parses and resolves one complete grammar-source snapshot via the
/// handwritten lexical oracle.
///
/// Success has exactly one axiom and resolves every authored reference to
/// either a source rule or a declared named target terminal. Failure returns no
/// partial result. This constructs no `BasicGrammar`,
/// machine net, pilot, or target-input lexer artifacts.
pub(super) fn parse_and_resolve(
	source: &str,
) -> Result<ValidatedGrammarSource, GrammarSourceError> {
	parse_and_resolve_with(Lexer::new(source))
}

/// Parses and resolves one complete grammar-source snapshot via an arbitrary
/// [`TokenStream`].
///
/// Both the handwritten [`Lexer`] and a generated-scanner adapter implement
/// [`TokenStream`], so the entire downstream parse/resolve logic is genuinely
/// shared: the produced [`ValidatedGrammarSource`] is independent of which
/// token source produced the tokens.
pub(super) fn parse_and_resolve_with<S: TokenStream>(
	lexer: S,
) -> Result<ValidatedGrammarSource, GrammarSourceError> {
	Parser::new(lexer)?.grammar(None)
}

/// Parses and resolves one token stream against a linked visible terminal
/// environment.
///
/// This is the combined-source entry: the token stream normally comes from
/// [`SectionLexer`] (original combined-source coordinates), and `linked`
/// carries the resolved emission environment of the source's `lexer` section,
/// or `None` for a parser-only section where literals stay external.
pub(super) fn parse_and_resolve_linked<S: TokenStream>(
	lexer: S,
	linked: Option<&LinkedTerminals>,
) -> Result<ValidatedGrammarSource, GrammarSourceError> {
	Parser::new(lexer)?.grammar(linked)
}
