/// Half-open UTF-8 byte range `[start, end)` in the original source.
/// EOF is the empty range `[source.len(), source.len())`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Span {
	pub start: usize,
	pub end: usize,
}

impl crate::source_expr::ByteSpan for Span {
	fn span(start: usize, end: usize) -> Self { Self { start, end } }
	fn start(self) -> usize { self.start }
	fn end(self) -> usize { self.end }
}

/// Grammar source aliases the shared source-expression occurrence coordinate;
/// both frontends assign the same dense post-order, snapshot-local identity.
pub(super) use crate::source_expr::OccurrenceId;

/// Dense declaration-order, snapshot-local identity, distinct from graph `RuleId`.
/// Numeric values are not persistent across edits or parser versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct SourceRuleId(pub(super) usize);
