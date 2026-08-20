use super::ast::{Expression, ExpressionKind, NamedTerminal, SourceRule};
use super::error::{GrammarSourceError, GrammarSourceErrorKind};
use super::lexer::{Lexer, Token, TokenKind, TokenStream};
use super::resolve::{ValidatedGrammarSource, validate_and_resolve};
use super::span::{OccurrenceId, Span};
use std::collections::HashMap;

struct Parser<S> {
	lexer: S,
	token: Token,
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
		Ok(Self { lexer, token, next_id: 0 })
	}
	fn bump(&mut self) -> Result<(), GrammarSourceError> {
		self.token = self.lexer.next()?;
		Ok(())
	}
	fn id(&mut self) -> OccurrenceId {
		// Composite expressions call this after their children, yielding dense
		// post-order occurrence identities within one source snapshot.
		let id = OccurrenceId(self.next_id);
		self.next_id += 1;
		id
	}
	fn error<T>(&self, kind: GrammarSourceErrorKind) -> Result<T, GrammarSourceError> {
		Err(GrammarSourceError { kind, span: self.token.span })
	}
	fn grammar(&mut self) -> Result<ValidatedGrammarSource, GrammarSourceError> {
		let mut rules = Vec::new();
		let mut named_terminals: Vec<NamedTerminal> = Vec::new();
		// Parser-local declaration-name index. `rules` and `named_terminals`
		// retain source order; this index provides keyed declaration diagnostics.
		// This is grammar-source parsing state, not generated-parser runtime state.
		let mut declarations: HashMap<String, DeclarationKind> = HashMap::new();
		let mut axiom = None;
		while !matches!(self.token.kind, TokenKind::Eof) {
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
					if !matches!(self.token.kind, TokenKind::Semi) {
						return self.error(GrammarSourceErrorKind::ExpectedSemicolon);
					}
					let declaration_span = Span { start: span.start, end: self.token.span.end };
					self.bump()?;
					axiom = Some((name, declaration_span, name_span));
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
					if !matches!(self.token.kind, TokenKind::Semi) {
						return self.error(GrammarSourceErrorKind::ExpectedSemicolon);
					}
					self.bump()?;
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
					let expression = self.expression()?;
					if !matches!(self.token.kind, TokenKind::Semi) {
						return self.error(GrammarSourceErrorKind::ExpectedSemicolon);
					}
					let end = self.token.span.end;
					self.bump()?;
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
		validate_and_resolve(rules, axiom, axiom_span, axiom_name_span, self.next_id, named_terminals)
	}
	fn expression(&mut self) -> Result<Expression, GrammarSourceError> {
		let first = self.sequence()?;
		let mut parts = vec![first];
		while matches!(self.token.kind, TokenKind::Pipe) {
			self.bump()?;
			if matches!(
				self.token.kind,
				TokenKind::Pipe | TokenKind::Semi | TokenKind::RParen | TokenKind::Eof
			) {
				return self.error(GrammarSourceErrorKind::EmptyAlternative);
			}
			parts.push(self.sequence()?)
		}
		if parts.len() == 1 {
			Ok(parts.remove(0))
		} else {
			let span = Span { start: parts[0].span.start, end: parts.last().unwrap().span.end };
			Ok(Expression { id: self.id(), span, kind: ExpressionKind::Alternative(parts) })
		}
	}
	fn sequence(&mut self) -> Result<Expression, GrammarSourceError> {
		let mut parts = Vec::new();
		while matches!(self.token.kind, TokenKind::Ident(_) | TokenKind::String(_) | TokenKind::LParen)
		{
			parts.push(self.postfix()?)
		}
		if parts.is_empty() {
			self.error(GrammarSourceErrorKind::ExpectedExpression)
		} else if parts.len() == 1 {
			Ok(parts.remove(0))
		} else {
			let span = Span { start: parts[0].span.start, end: parts.last().unwrap().span.end };
			Ok(Expression { id: self.id(), span, kind: ExpressionKind::Sequence(parts) })
		}
	}
	fn postfix(&mut self) -> Result<Expression, GrammarSourceError> {
		let mut atom = self.atom()?;
		if matches!(self.token.kind, TokenKind::Question | TokenKind::Star | TokenKind::Plus) {
			let kind = self.token.kind.clone();
			let end = self.token.span.end;
			self.bump()?;
			atom = Expression {
				id: self.id(),
				span: Span { start: atom.span.start, end },
				kind: match kind {
					TokenKind::Question => ExpressionKind::Optional(Box::new(atom)),
					TokenKind::Star => ExpressionKind::Repeat(Box::new(atom)),
					TokenKind::Plus => ExpressionKind::OneOrMore(Box::new(atom)),
					_ => unreachable!("postfix token already narrowed"),
				},
			};
			if matches!(self.token.kind, TokenKind::Question | TokenKind::Star | TokenKind::Plus) {
				return self.error(GrammarSourceErrorKind::ChainedPostfix);
			}
		}
		Ok(atom)
	}
	fn atom(&mut self) -> Result<Expression, GrammarSourceError> {
		let token = self.token.clone();
		match token.kind {
			TokenKind::Ident(name) => {
				self.bump()?;
				Ok(Expression {
					id: self.id(),
					span: token.span,
					kind: ExpressionKind::Reference { name, span: token.span },
				})
			}
			TokenKind::String(s) => {
				self.bump()?;
				Ok(Expression { id: self.id(), span: token.span, kind: ExpressionKind::Literal(s) })
			}
			TokenKind::LParen => {
				self.bump()?;
				let inner = self.expression()?;
				if !matches!(self.token.kind, TokenKind::RParen) {
					return self.error(GrammarSourceErrorKind::ExpectedRightParen);
				}
				let end = self.token.span.end;
				self.bump()?;
				Ok(Expression {
					id: self.id(),
					span: Span { start: token.span.start, end },
					kind: ExpressionKind::Group(Box::new(inner)),
				})
			}
			_ => self.error(GrammarSourceErrorKind::ExpectedExpression),
		}
	}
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
