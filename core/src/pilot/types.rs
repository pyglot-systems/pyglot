//! # Macro-State Graph Types
//!
//! Stable identifiers and item structures shared by ELR builders.
//!
//! - `RuleId` and `NodeId` identify elements within the Grammar Graph.
//! - `ItemKey` combines those IDs with a reducibility flag.
//! - `MacroStateItem` pairs an `ItemKey` with an optional lookahead set.
//!
//! In contrast to node pointers these types make the Macro-State Graph
//! thread-safe, serialization-friendly, and stable under incremental rebuilds.

#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct RuleId(pub u32);

#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct NodeId(pub u32);

#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct ItemKey {
	pub rule: RuleId,
	pub node: NodeId,
	pub reducible: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct BasicLookaheadSet;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct MacroStateItem {
	pub key: ItemKey,
	pub lookaheads: BasicLookaheadSet,
}

// Deterministic iteration order (useful for tests/snapshots).
pub type MacroStateItemSet = std::collections::BTreeSet<MacroStateItem>;
