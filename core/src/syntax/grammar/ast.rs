use crate::source_expr::{SourceExpr, SourceExprKind};

use super::span::Span;

/// One grammar-source role annotation attached to an exact atomic expression.
/// The introducer and role name retain separate UTF-8 byte spans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RoleAnnotation {
	pub(crate) name: String,
	/// The authored span of the `@role` token itself; frontend-local.
	pub(super) name_span: Span,
	pub(crate) span: Span,
}

/// Grammar expressions use the same source-faithful tree and occurrence identity
/// as lexer expressions; only their atom and annotation domains differ.
pub(crate) type Expression = SourceExpr<Span, (), RoleAnnotation>;
pub(crate) type ExpressionKind = SourceExprKind<Span, (), RoleAnnotation>;

/// One authored named target-terminal declaration.
/// Provenance (the declaration span) is preserved so later diagnostics can
/// point at the terminal that actually collides rather than an unrelated span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NamedTerminal {
	/// Crate-visible so the combined source environment can report the
	/// explicit external terminal identities a language declares.
	pub(crate) name: String,
	pub(super) name_span: Span,
}

/// One authored source-rule declaration in source declaration order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SourceRule {
	pub(crate) name: String,
	pub(super) span: Span,
	pub(super) name_span: Span,
	pub(crate) expression: Expression,
}
