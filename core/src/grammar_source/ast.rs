use super::span::{OccurrenceId, Span};

/// One authored named target-terminal declaration.
/// Provenance (the declaration span) is preserved so later diagnostics can
/// point at the terminal that actually collides rather than an unrelated span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NamedTerminal {
	pub(super) name: String,
	pub(super) name_span: Span,
}

/// One authored expression occurrence in grammar source.
/// Equal-valued source expressions remain distinct by span and occurrence ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Expression {
	pub(super) id: OccurrenceId,
	pub(super) span: Span,
	pub(super) kind: ExpressionKind,
}

/// Source expression forms retained without lowering or normalization.
/// Grouping is explicit; alternatives, sequences, optionality, and repetition
/// never become helper rules in the source representation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ExpressionKind {
	Reference { name: String, span: Span },
	Literal(String),
	Group(Box<Expression>),
	Sequence(Vec<Expression>),
	Alternative(Vec<Expression>),
	Optional(Box<Expression>),
	Repeat(Box<Expression>),
	OneOrMore(Box<Expression>),
}

/// One authored source-rule declaration in source declaration order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SourceRule {
	pub(super) name: String,
	pub(super) span: Span,
	pub(super) name_span: Span,
	pub(super) expression: Expression,
}
