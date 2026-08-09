use super::span::Span;

/// Typed failure produced while reading grammar source.
///
/// It is distinct from errors produced while parsing target-language input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GrammarSourceError {
	pub(super) kind: GrammarSourceErrorKind,
	pub(super) span: Span,
}

/// Lexical, source-syntax, and semantic-resolution failure kinds.
/// These variants belong to the grammar-source frontend, not runtime parsing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum GrammarSourceErrorKind {
	InvalidCharacter(char),
	UnterminatedString,
	UnsupportedEscape(char),
	NewlineInString,
	ExpectedDeclaration,
	ExpectedIdentifier,
	ExpectedExpression,
	ExpectedRightParen,
	ExpectedSemicolon,
	ExpectedEquals,
	ChainedPostfix,
	EmptyAlternative,
	MissingAxiom,
	DuplicateAxiom,
	DuplicateRule(String),
	DuplicateTerminal(String),
	TerminalNameCollision(String),
	UnknownAxiomRule(String),
	UndefinedNonterminal(String),
}
