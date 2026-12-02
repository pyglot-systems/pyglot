use std::collections::{HashMap, VecDeque};

use super::ast::{Expression, ExpressionKind, NamedTerminal, RoleAnnotation, SourceRule};
use super::error::{GrammarSourceError, GrammarSourceErrorKind};
use super::lexer::{Lexer, Token, TokenKind, TokenStream};
use super::resolve::{ValidatedGrammarSource, validate_and_resolve};
use super::span::{OccurrenceId, Span};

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
			TokenKind::Axiom | TokenKind::Terminal => Ok(true),
			TokenKind::Ident(_) => Ok(matches!(self.peek(distance + 1)?.kind, TokenKind::Eq)),
			_ => Ok(false),
		}
	}

	fn newline_precedes_postfix(&mut self) -> Result<bool, GrammarSourceError> {
		let (_, token) = self.after_newlines()?;
		Ok(matches!(token.kind, TokenKind::Question | TokenKind::Star | TokenKind::Plus))
	}

	fn id(&mut self) -> OccurrenceId {
		// Composite expressions call this after their children, yielding dense
		// post-order occurrence identities within one source snapshot.
		let id = OccurrenceId(self.next_id);
		self.next_id += 1;
		id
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

	fn grammar(&mut self) -> Result<ValidatedGrammarSource, GrammarSourceError> {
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
			match self.token.kind.clone() {
				TokenKind::Axiom => {
					let span = self.token.span;
					// A duplicate keyword wins before its malformed declaration can mask it.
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
				}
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
		validate_and_resolve(rules, axiom, axiom_span, axiom_name_span, self.next_id, named_terminals)
	}

	fn expression(&mut self, top_level: bool) -> Result<Expression, GrammarSourceError> {
		let first = self.sequence(top_level)?;
		let mut parts = vec![first];
		while matches!(self.token.kind, TokenKind::Pipe) {
			self.bump()?;
			self.skip_newlines()?;
			if matches!(
				self.token.kind,
				TokenKind::Pipe | TokenKind::Semi | TokenKind::RParen | TokenKind::Eof | TokenKind::Newline
			) {
				return self.error(GrammarSourceErrorKind::EmptyAlternative);
			}
			parts.push(self.sequence(top_level)?)
		}
		if parts.len() == 1 {
			Ok(parts.remove(0))
		} else {
			let span = Span { start: parts[0].span.start, end: parts.last().unwrap().span.end };
			Ok(Expression { id: self.id(), span, role: None, kind: ExpressionKind::Alternative(parts) })
		}
	}

	fn sequence(&mut self, top_level: bool) -> Result<Expression, GrammarSourceError> {
		let mut parts = Vec::new();
		loop {
			if matches!(
				self.token.kind,
				TokenKind::At | TokenKind::Ident(_) | TokenKind::String(_) | TokenKind::LParen
			) {
				// Once a top-level RHS has content, an apparent `IDENT =`
				// declaration header cannot be another sequence atom. Stop before
				// its identifier so a missing separator is diagnosed at the header,
				// rather than later at `=` after consuming the name as a reference.
				if top_level
					&& !parts.is_empty()
					&& matches!(self.token.kind, TokenKind::Ident(_))
					&& matches!(self.peek(1)?.kind, TokenKind::Eq)
				{
					break;
				}
				parts.push(self.postfix(top_level)?);
				continue;
			}
			if matches!(self.token.kind, TokenKind::Newline) {
				if top_level && self.newline_starts_declaration()? {
					break;
				}
				self.skip_newlines()?;
				continue;
			}
			break;
		}
		if parts.is_empty() {
			self.error(GrammarSourceErrorKind::ExpectedExpression)
		} else if parts.len() == 1 {
			Ok(parts.remove(0))
		} else {
			let span = Span { start: parts[0].span.start, end: parts.last().unwrap().span.end };
			Ok(Expression { id: self.id(), span, role: None, kind: ExpressionKind::Sequence(parts) })
		}
	}

	fn postfix(&mut self, top_level: bool) -> Result<Expression, GrammarSourceError> {
		let mut atom = self.atom(top_level)?;
		if matches!(self.token.kind, TokenKind::Newline) && self.newline_precedes_postfix()? {
			self.skip_newlines()?;
		}
		if matches!(self.token.kind, TokenKind::Question | TokenKind::Star | TokenKind::Plus) {
			let kind = self.token.kind.clone();
			let end = self.token.span.end;
			self.bump()?;
			atom = Expression {
				id: self.id(),
				span: Span { start: atom.span.start, end },
				role: None,
				kind: match kind {
					TokenKind::Question => ExpressionKind::Optional(Box::new(atom)),
					TokenKind::Star => ExpressionKind::Repeat(Box::new(atom)),
					TokenKind::Plus => ExpressionKind::OneOrMore(Box::new(atom)),
					_ => unreachable!("postfix token already narrowed"),
				},
			};
			if matches!(self.token.kind, TokenKind::Newline) && self.newline_precedes_postfix()? {
				self.skip_newlines()?;
			}
			if matches!(self.token.kind, TokenKind::Question | TokenKind::Star | TokenKind::Plus) {
				return self.error(GrammarSourceErrorKind::ChainedPostfix);
			}
		}
		Ok(atom)
	}

	fn atom(&mut self, _top_level: bool) -> Result<Expression, GrammarSourceError> {
		// `@name` is parsed as metadata on the immediately following atomic leaf.
		// It does not create an EBNF node, so source-position identities and the
		// recognizer's derivation structure remain unchanged.
		let role = if matches!(self.token.kind, TokenKind::At) {
			let at_span = self.token.span;
			self.bump()?;
			let TokenKind::Ident(name) = self.token.kind.clone() else {
				return self.error(GrammarSourceErrorKind::ExpectedRoleName);
			};
			let name_span = self.token.span;
			self.bump()?;
			Some(RoleAnnotation {
				name,
				name_span,
				span: Span { start: at_span.start, end: name_span.end },
			})
		} else {
			None
		};
		let token = self.token.clone();
		match token.kind {
			TokenKind::Ident(name) => {
				self.bump()?;
				Ok(Expression {
					id: self.id(),
					span: token.span,
					role,
					kind: ExpressionKind::Reference { name, span: token.span },
				})
			}
			TokenKind::String(s) => {
				self.bump()?;
				Ok(Expression { id: self.id(), span: token.span, role, kind: ExpressionKind::Literal(s) })
			}
			TokenKind::LParen if role.is_some() => {
				self.error_at(GrammarSourceErrorKind::RoleRequiresAtomic, token.span)
			}
			TokenKind::LParen => {
				self.bump()?;
				self.skip_newlines()?;
				let inner = self.expression(false)?;
				self.skip_newlines()?;
				if !matches!(self.token.kind, TokenKind::RParen) {
					return self.error(GrammarSourceErrorKind::ExpectedRightParen);
				}
				let end = self.token.span.end;
				self.bump()?;
				Ok(Expression {
					id: self.id(),
					span: Span { start: token.span.start, end },
					role: None,
					kind: ExpressionKind::Group(Box::new(inner)),
				})
			}
			_ if role.is_some() => self.error_at(GrammarSourceErrorKind::RoleRequiresAtomic, token.span),
			_ => self.error(GrammarSourceErrorKind::ExpectedExpression),
		}
	}
}

/// Checks role uniqueness within each authored owner without conflating the
/// role namespace with grammar references or query-capture names.
fn validate_role_names(rules: &[SourceRule]) -> Result<(), GrammarSourceError> {
	fn visit(
		expression: &Expression,
		seen: &mut HashMap<String, Span>,
	) -> Result<(), GrammarSourceError> {
		if let Some(role) = &expression.role {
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
			| ExpressionKind::Repeat(inner)
			| ExpressionKind::OneOrMore(inner) => visit(inner, seen)?,
			ExpressionKind::Sequence(parts) | ExpressionKind::Alternative(parts) => {
				for part in parts {
					visit(part, seen)?;
				}
			}
			ExpressionKind::Reference { .. } | ExpressionKind::Literal(_) => {}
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
	Parser::new(lexer)?.grammar()
}
