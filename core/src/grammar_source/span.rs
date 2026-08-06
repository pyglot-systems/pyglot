/// Half-open UTF-8 byte range `[start, end)` in the original source.
/// EOF is the empty range `[source.len(), source.len())`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Span {
	pub(super) start: usize,
	pub(super) end: usize,
}

/// Snapshot-local identity of one authored expression occurrence.
/// IDs are dense post-order values for one parse only, never persistent IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct OccurrenceId(pub(super) usize);

/// Dense declaration-order, snapshot-local identity, distinct from graph `RuleId`.
/// Numeric values are not persistent across edits or parser versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct SourceRuleId(pub(super) usize);
