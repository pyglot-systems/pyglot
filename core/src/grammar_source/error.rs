use super::span::Span;

/// Typed failure produced while reading grammar source.
///
/// It is distinct from errors produced while parsing target-language input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrammarSourceError {
	pub kind: GrammarSourceErrorKind,
	pub span: Span,
}

/// Lexical, source-syntax, and semantic-resolution failure kinds.
/// These variants belong to the grammar-source frontend, not runtime parsing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GrammarSourceErrorKind {
	InvalidCharacter(char),
	UnterminatedString,
	UnsupportedEscape(char),
	NewlineInString,
	ExpectedDeclaration,
	ExpectedIdentifier,
	ExpectedExpression,
	ExpectedRoleName,
	RoleRequiresAtomic,
	DuplicateRole(String),
	ExpectedRightParen,
	ExpectedDeclarationSeparator,
	ExpectedEquals,
	ChainedPostfix,
	EmptyAlternative,
	MissingAxiom,
	DuplicateAxiom,
	DuplicateRule(String),
	DuplicateTerminal(String),
	TerminalNameCollision(String),
	UnknownAxiomRule(String),
	UndefinedReference(String),
}
