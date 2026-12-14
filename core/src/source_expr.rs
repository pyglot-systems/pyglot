//! Shared source-faithful language-expression layer (candidate).
//!
//! The two existing authored frontends (lexer source and grammar source)
//! currently contain very similar source-expression syntax/structure: sequence,
//! alternation, optionality, repetition (`?` `*` `+`), grouping, literals, and
//! references, with post-order occurrence identity, exact UTF-8 byte spans, and
//! structure-earned newline continuation.
//!
//! Both `syntax::lexer` and `syntax::grammar` use this source-expression tree and
//! parser. The span and atom domains remain frontend-specific; an optional
//! annotation type preserves grammar roles on the exact authored atom without
//! making roles part of lexer syntax or semantic resolution.
//!
//! In this candidate layer, domain variation is parameterized, not hidden:
//!
//! ```text
//! SourceExpr<S, A, N>
//!     span type S         (a half-open byte span; each frontend keeps its own)
//!     domain atom A       (lexical: a character class; grammar: empty)
//!     annotation N        (lexer: empty; grammar: role label and spans)
//! ```
//!
//! References are category-neutral source spelling (`Reference { name }`);
//! their resolution (fragment vs rule/terminal) is owned by each frontend's
//! resolution/lowering layer, not here. This is the source-faithful layer only;
//! it does not decide any semantic model or machine representation.

/// Snapshot-local identity of one authored expression occurrence.
///
/// Assigned deterministically within one source snapshot (post-order for
/// expressions). It promises no stability across separately parsed snapshots and
/// is not a semantic identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OccurrenceId(pub usize);

/// A half-open UTF-8 byte span requirement for expression nodes.
pub trait ByteSpan: Copy + PartialEq + Eq + std::fmt::Debug {
	fn span(start: usize, end: usize) -> Self;
	fn start(self) -> usize;
	fn end(self) -> usize;
}

/// One source-faithful expression occurrence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceExpr<S, A, N = ()> {
	pub id: OccurrenceId,
	pub span: S,
	/// Optional domain-owned metadata attached to this exact authored node.
	pub annotation: Option<N>,
	pub kind: SourceExprKind<S, A, N>,
}

/// The kind of a source-faithful expression occurrence.
///
/// Explicit grouping is preserved here (source fidelity); semantic lowering may
/// erase it later. `Atom(A)` is the domain-specific atom (lexical character
/// class); the grammar frontend uses an empty atom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceExprKind<S, A, N = ()> {
	/// A domain-specific atom (e.g. a lexical character class).
	Atom(A),
	/// An exact quoted literal.
	Literal(String),
	/// A category-neutral reference to a named definition/rule/terminal.
	Reference {
		name: String,
	},
	Group(Box<SourceExpr<S, A, N>>),
	Sequence(Vec<SourceExpr<S, A, N>>),
	Alternation(Vec<SourceExpr<S, A, N>>),
	Optional(Box<SourceExpr<S, A, N>>),
	ZeroOrMore(Box<SourceExpr<S, A, N>>),
	OneOrMore(Box<SourceExpr<S, A, N>>),
	/// A counted repetition `X{m,n}` over exactly one preceding primary.
	///
	/// Held as authored counts rather than desugared into copies, because the two
	/// denote the same language but not the same authored expression: a derived
	/// `E E E? E?` accepts some lengths through several routes, and generated
	/// positions must not be identified with source occurrences in any case. Bounds
	/// are validated by the semantic lowering, which can name the owning rule or
	/// definition when an interval is reversed.
	Repeat {
		expression: Box<SourceExpr<S, A, N>>,
		min: u32,
		max: Option<u32>,
	},
}

/// The expression-token kinds shared by both source frontends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExprToken {
	Ident(String),
	String(String),
	LParen,
	RParen,
	Pipe,
	Question,
	Star,
	Plus,
	/// A counted-repetition postfix whose bounds the frontend decodes itself (see
	/// [`ExprCursor::counted_repetition`]). Its presence is all the shared layer
	/// needs to know: it is a postfix, and its spelling is not shared syntax.
	CountedRepetition,
	Semi,
	Newline,
	Eof,
	/// A token that is not part of the shared expression grammar (a domain
	/// keyword, a domain atom token, etc.); the cursor's `atom()` hook decides
	/// whether it is actually an expression start.
	Other,
}

/// A shared expression parse error reason, mapped by each frontend to its own
/// error type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExprError {
	EmptyAlternative,
	ExpectedExpression,
	ExpectedRightParen,
	ChainedPostfix,
}

/// The source-token cursor the shared expression parser reads from.
///
/// A frontend implements this over its own token stream and supplies its own
/// domain-atom parser, declaration-header recognition, and error mapping.
pub trait ExprCursor<S, A, N, E> {
	/// The current token kind.
	fn token(&self) -> ExprToken;
	/// Consumes domain-specific metadata prefix for the next atom, if present.
	/// The frontend validates that any prefix is attached only to a supported atom.
	fn annotation(&mut self) -> Result<Option<N>, E> { Ok(None) }
	/// The current token's span.
	fn span(&self) -> S;
	/// Advances one token.
	fn bump(&mut self) -> Result<(), E>;
	/// Whether the current token can start an expression atom, including any
	/// domain atom (frontend specific: the lexical character class).
	fn is_atom_start(&self) -> bool;
	/// Consumes a domain atom if the current token begins one; returns
	/// `Ok(None)` without consuming otherwise.
	fn atom(&mut self) -> Result<Option<A>, E>;
	/// Whether a newline run starting now begins a new declaration (frontend
	/// specific: `fragment`/rule in lexer source, `axiom`/`terminal`/rule in
	/// grammar source). Caller must ensure the current token is a newline.
	fn newline_starts_declaration(&mut self) -> Result<bool, E>;
	/// Whether a newline run starting now precedes a postfix operator.
	fn newline_precedes_postfix(&mut self) -> Result<bool, E>;
	/// Whether the current `IDENT` (with a sequence already in progress) actually
	/// begins a new declaration header (`IDENT =` in grammar source; `IDENT =` or
	/// `IDENT >` in lexer source), so a missing separator is diagnosed at the
	/// header rather than after consuming the name as a reference.
	fn ident_starts_declaration_header(&mut self) -> Result<bool, E>;
	/// Consumes a counted-repetition postfix at the current position and returns its
	/// authored bounds plus span (`max == None` is an open upper bound).
	///
	/// The hook exists because a count attaches to one **primary**: the interval
	/// bounds exactly the preceding atom or parenthesised group, so the shared loop
	/// cannot recognise it by a token-kind test alone without knowing the frontend's
	/// spelling of a count, and a frontend-side rewrite into `?`/`*` copies would
	/// both mis-attach after a sequence and destroy the authored form. Frontends with
	/// no counted-repetition spelling keep the default, which consumes nothing.
	fn counted_repetition(&mut self) -> Result<Option<(u32, Option<u32>, S)>, E> { Ok(None) }
	/// Maps a shared expression error reason to the frontend error type.
	fn expression_error(&self, reason: ExprError) -> E;
}

/// Parses one language expression (`alternation over sequence over postfix over
/// atom`) from a frontend cursor.
pub fn parse_expression<S, A, N, E, C>(
	cursor: &mut C,
	top_level: bool,
	id: &mut OccurrenceId,
) -> Result<SourceExpr<S, A, N>, E>
where
	S: ByteSpan,
	C: ExprCursor<S, A, N, E>,
{
	let first = parse_sequence(cursor, top_level, id)?;
	let mut parts = vec![first];
	while matches!(cursor.token(), ExprToken::Pipe) {
		cursor.bump()?;
		skip_newlines(cursor)?;
		if matches!(
			cursor.token(),
			ExprToken::Pipe | ExprToken::Semi | ExprToken::RParen | ExprToken::Eof | ExprToken::Newline
		) {
			return Err(cursor.expression_error(ExprError::EmptyAlternative));
		}
		parts.push(parse_sequence(cursor, top_level, id)?);
	}
	if parts.len() == 1 {
		Ok(parts.remove(0))
	} else {
		let span = S::span(parts[0].span.start(), parts.last().unwrap().span.end());
		Ok(node(id, span, SourceExprKind::Alternation(parts)))
	}
}

fn parse_sequence<S, A, N, E, C>(
	cursor: &mut C,
	top_level: bool,
	id: &mut OccurrenceId,
) -> Result<SourceExpr<S, A, N>, E>
where
	S: ByteSpan,
	C: ExprCursor<S, A, N, E>,
{
	let mut parts = Vec::new();
	loop {
		if cursor.is_atom_start() {
			if top_level && !parts.is_empty() && cursor.ident_starts_declaration_header()? {
				break;
			}
			parts.push(parse_postfix(cursor, top_level, id)?);
			continue;
		}
		if matches!(cursor.token(), ExprToken::Newline) {
			if top_level && cursor.newline_starts_declaration()? {
				break;
			}
			skip_newlines(cursor)?;
			continue;
		}
		break;
	}
	if parts.is_empty() {
		Err(cursor.expression_error(ExprError::ExpectedExpression))
	} else if parts.len() == 1 {
		Ok(parts.remove(0))
	} else {
		let span = S::span(parts[0].span.start(), parts.last().unwrap().span.end());
		Ok(node(id, span, SourceExprKind::Sequence(parts)))
	}
}

fn parse_postfix<S, A, N, E, C>(
	cursor: &mut C,
	top_level: bool,
	id: &mut OccurrenceId,
) -> Result<SourceExpr<S, A, N>, E>
where
	S: ByteSpan,
	C: ExprCursor<S, A, N, E>,
{
	let mut atom = parse_atom(cursor, top_level, id)?;
	if matches!(cursor.token(), ExprToken::Newline) && cursor.newline_precedes_postfix()? {
		skip_newlines(cursor)?;
	}
	// Exactly one postfix may attach to one primary, and both spellings are recognised
	// at this same point: a count bounds one atom or group, so treating it as a
	// separate grammar level would let `a b{2}` be mis-associated, and recognising
	// counts here keeps `a*{2}`, `a{2}*` and `a{2}{3}` in the existing chained-postfix
	// refusal instead of silently re-associating them.
	let start = atom.span.start();
	// The operator is decoded before the primary is moved into it, so the primary is
	// moved exactly once. `Parsed` exists only to carry that decoded choice.
	enum Parsed {
		Loop(ExprToken),
		Count { min: u32, max: Option<u32> },
	}
	let decoded = if matches!(cursor.token(), ExprToken::Question | ExprToken::Star | ExprToken::Plus)
	{
		let op = cursor.token();
		let end = cursor.span().end();
		cursor.bump()?;
		Some((end, Parsed::Loop(op)))
	} else if matches!(cursor.token(), ExprToken::CountedRepetition) {
		// A frontend that has no counted-repetition spelling keeps the default hook,
		// which consumes nothing; a frontend that has one decodes it here. Should a
		// cursor surface the token and still decline to decode it, the count is left
		// unconsumed rather than unwrapped: the enclosing declaration then reports the
		// brace as an unexpected token, which is a diagnostic the author can act on,
		// where an `expect` here would panic inside expression parsing over a trait
		// implementation this layer does not control.
		cursor.counted_repetition()?.map(|(min, max, count)| (count.end(), Parsed::Count { min, max }))
	} else {
		None
	};
	if let Some((end, decoded)) = decoded {
		let expression = Box::new(atom);
		let kind = match decoded {
			Parsed::Loop(ExprToken::Question) => SourceExprKind::Optional(expression),
			Parsed::Loop(ExprToken::Star) => SourceExprKind::ZeroOrMore(expression),
			Parsed::Loop(ExprToken::Plus) => SourceExprKind::OneOrMore(expression),
			Parsed::Loop(_) => unreachable!("postfix token already narrowed"),
			Parsed::Count { min, max } => SourceExprKind::Repeat { expression, min, max },
		};
		atom = node(id, S::span(start, end), kind);
		if matches!(cursor.token(), ExprToken::Newline) && cursor.newline_precedes_postfix()? {
			skip_newlines(cursor)?;
		}
		if matches!(
			cursor.token(),
			ExprToken::Question | ExprToken::Star | ExprToken::Plus | ExprToken::CountedRepetition
		) {
			return Err(cursor.expression_error(ExprError::ChainedPostfix));
		}
	}
	Ok(atom)
}

fn parse_atom<S, A, N, E, C>(
	cursor: &mut C,
	_top_level: bool,
	id: &mut OccurrenceId,
) -> Result<SourceExpr<S, A, N>, E>
where
	S: ByteSpan,
	C: ExprCursor<S, A, N, E>,
{
	let annotation = cursor.annotation()?;
	let span = cursor.span();
	match cursor.token() {
		ExprToken::Ident(name) => {
			cursor.bump()?;
			Ok(annotated_node(id, span, annotation, SourceExprKind::Reference { name }))
		}
		ExprToken::String(value) => {
			cursor.bump()?;
			Ok(annotated_node(id, span, annotation, SourceExprKind::Literal(value)))
		}
		ExprToken::LParen => {
			cursor.bump()?;
			skip_newlines(cursor)?;
			let inner = parse_expression(cursor, false, id)?;
			skip_newlines(cursor)?;
			if !matches!(cursor.token(), ExprToken::RParen) {
				return Err(cursor.expression_error(ExprError::ExpectedRightParen));
			}
			let end = cursor.span().end();
			cursor.bump()?;
			Ok(node(id, S::span(span.start(), end), SourceExprKind::Group(Box::new(inner))))
		}
		_ => {
			if let Some(atom_value) = cursor.atom()? {
				// The atom's span is the token captured before `atom()` consumed
				// it, not the following token.
				return Ok(node(id, span, SourceExprKind::Atom(atom_value)));
			}
			Err(cursor.expression_error(ExprError::ExpectedExpression))
		}
	}
}

fn skip_newlines<S, A, N, E, C>(cursor: &mut C) -> Result<(), E>
where
	S: ByteSpan,
	C: ExprCursor<S, A, N, E>,
{
	while matches!(cursor.token(), ExprToken::Newline) {
		cursor.bump()?;
	}
	Ok(())
}

fn node<S, A, N>(
	id: &mut OccurrenceId,
	span: S,
	kind: SourceExprKind<S, A, N>,
) -> SourceExpr<S, A, N> {
	annotated_node(id, span, None, kind)
}

fn annotated_node<S, A, N>(
	id: &mut OccurrenceId,
	span: S,
	annotation: Option<N>,
	kind: SourceExprKind<S, A, N>,
) -> SourceExpr<S, A, N> {
	let occurrence = OccurrenceId(id.0);
	id.0 += 1;
	SourceExpr { id: occurrence, span, annotation, kind }
}
