use super::edge::SimpleEdge;
use super::node::Node;
use super::symbol::SimpleSymbol;
use crate::graph::lookahead::BasicLookaheadSet;
use crate::pilot::types::ItemKey;
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

/// Mapping used on macro-state edges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmsSurjunctiveMapping {
	/// Zero-based position of the target in the successor state's kernel.
	pub target_candidate_item_id: usize,
	/// Zero-based position of the source in the selected source item set.
	pub source_candidate_item_number: usize,
	/// Whether `source_candidate_item_number` indexes `base_items` rather than
	/// `closure_items`.
	pub is_from_base_item: bool,
}

#[derive(Clone, Debug)]
pub struct MacroStateItem {
	pub key: ItemKey,
	pub lookaheads: BasicLookaheadSet<SimpleSymbol>,
}

impl PartialEq for MacroStateItem {
	fn eq(&self, other: &Self) -> bool { self.key == other.key }
}
impl Eq for MacroStateItem {}

impl PartialOrd for MacroStateItem {
	fn partial_cmp(&self, other: &Self) -> Option<Ordering> { self.key.partial_cmp(&other.key) }
}
impl Ord for MacroStateItem {
	fn cmp(&self, other: &Self) -> Ordering { self.key.cmp(&other.key) }
}
impl Hash for MacroStateItem {
	fn hash<H: Hasher>(&self, state: &mut H) { self.key.hash(state) }
}

/// Set of macro-state items (vec-backed; ensure uniqueness externally if needed).
#[derive(Clone, Debug, Default)]
pub struct MacroStateItemSet {
	pub items: Vec<MacroStateItem>,
}
impl MacroStateItemSet {
	pub fn push(&mut self, item: MacroStateItem) { self.items.push(item); }
	pub fn len(&self) -> usize { self.items.len() }
	pub fn is_empty(&self) -> bool { self.items.is_empty() }
	pub fn iter(&self) -> impl Iterator<Item = &MacroStateItem> { self.items.iter() }
}

/// Macro-state node edge payload (symbol + VMS mappings).
#[derive(Clone, Debug)]
pub struct MacroStateEdgePayload {
	pub symbol: SimpleSymbol,
	pub vms_surjunctive_mappings: Vec<VmsSurjunctiveMapping>,
}
impl MacroStateEdgePayload {
	pub fn new(symbol: SimpleSymbol) -> Self { Self { symbol, vms_surjunctive_mappings: Vec::new() } }
}

/// Macro-state node edges: simple edge with payload.
pub type MacroStateNodeEdge = SimpleEdge<MacroStateNode, MacroStateEdgePayload>;

/// Edge set for a macro-state node.
#[derive(Clone, Debug, Default)]
pub struct MacroStateNodeEdgeSet(pub Vec<MacroStateNodeEdge>);

/// A macro-state with its transition kernel and full nonterminal closure.
///
/// `base_items` retain the successor kernel while `closure_items` include that
/// kernel plus reachable nonterminal entries. ELR(0) maps transition sources
/// and kernel targets to state-local item positions, including whether a source
/// belongs to the base kernel. Richer provenance and lookahead propagation
/// remain unimplemented.
#[derive(Clone, Debug)]
pub struct MacroState {
	pub base_items: MacroStateItemSet,
	pub closure_items: MacroStateItemSet,
	pub identifier: u32,
}
impl MacroState {
	pub fn new(identifier: u32) -> Self {
		Self {
			base_items: MacroStateItemSet::default(),
			closure_items: MacroStateItemSet::default(),
			identifier,
		}
	}
}

/// Macro-state node: payload = MacroState, edges = MacroStateNodeEdgeSet.
pub type MacroStateNode = Node<MacroState, MacroStateNodeEdgeSet>;
