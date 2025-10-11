//! # Macro-State Graph Types (IDs)
//!
//! Shared stable identifiers used across all ELR builders.
//!
//! - `RuleId` and `NodeId` uniquely identify elements within the Grammar Graph.
//! - `ItemKey` combines those IDs with a reducibility flag.
//!
//! Using IDs instead of direct node references makes the Macro-State Graph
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
