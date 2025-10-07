use super::edge::SimpleEdge;
use super::grammar::BasicGrammarNode;
use super::node::Node;
use super::symbol::SimpleSymbol;
use crate::graph::lookahead::BasicLookaheadSet;

/// Mapping used on macro-state edges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmsSurjunctiveMapping {
	/// ID of the target candidate item (modeled by index for now).
	pub target_candidate_item_id: usize,
	pub source_candidate_item_number: i32,
	pub is_from_base_item: bool,
}

/// A macro-state item: a grammar node + a lookahead set.
#[derive(Clone, Debug)]
pub struct MacroStateItem {
	pub node: BasicGrammarNode,
	pub lookaheads: BasicLookaheadSet<SimpleSymbol>,
}

/// Set of macro-state items (vec-backed; ensure uniqueness externally if needed).
#[derive(Clone, Debug, Default)]
pub struct MacroStateItemSet {
	pub items: Vec<MacroStateItem>,
}
impl MacroStateItemSet {
	pub fn push(&mut self, item: MacroStateItem) {
		self.items.push(item);
	}
	pub fn len(&self) -> usize {
		self.items.len()
	}
	pub fn is_empty(&self) -> bool {
		self.items.is_empty()
	}
	pub fn iter(&self) -> impl Iterator<Item = &MacroStateItem> {
		self.items.iter()
	}
}

/// Macro-state node edge payload (symbol + VMS mappings).
#[derive(Clone, Debug)]
pub struct MacroStateEdgePayload {
	pub symbol: SimpleSymbol,
	pub vms_surjunctive_mappings: Vec<VmsSurjunctiveMapping>,
}
impl MacroStateEdgePayload {
	pub fn new(symbol: SimpleSymbol) -> Self {
		Self { symbol, vms_surjunctive_mappings: Vec::new() }
	}
}

/// Macro-state node edges: simple edge with payload.
pub type MacroStateNodeEdge = SimpleEdge<MacroStateNode, MacroStateEdgePayload>;

/// Edge set for a macro-state node.
#[derive(Clone, Debug, Default)]
pub struct MacroStateNodeEdgeSet(pub Vec<MacroStateNodeEdge>);

/// The macro-state (base + closure items, identifier).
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
