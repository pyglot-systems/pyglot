use crate::graph::grammar::{BasicGrammarNode, GrammarNode, GrammarNodePayload};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::types::RuleId;
use std::collections::HashMap;

/// Adapter between the Grammar Graph and ELR builders.
///
/// ELR(0)/ELR(1) interact with the grammar exclusively via this trait.
/// It abstracts node access, adjacency traversal, and rule ownership lookup.
pub trait GrammarNetAdapter {
	/// Returns the designated start node of the grammar.
	fn start_node(&self) -> BasicGrammarNode;

	/// Returns the grammar’s exit (end-of-input) symbol.
	fn exit_symbol(&self) -> SimpleSymbol;

	/// Whether the given symbol is terminal.
	fn is_terminal(&self, s: &SimpleSymbol) -> bool;

	/// Outgoing edges of a grammar node.
	fn edges(&self, n: &BasicGrammarNode) -> Vec<(SimpleSymbol, BasicGrammarNode)>;

	/// Returns the rule identifier that owns this grammar node.
	///
	/// The intention is to be stable across rebuilds.
	/// Enables ID-based items (`ItemKey.rule`) to reference their source rule.
	/// The adapter is responsible for ensuring this mapping remains stable.
	fn rule_id_of(&self, n: &BasicGrammarNode) -> RuleId;

	/// Returns the start node for a given nonterminal symbol.
	///
	/// Used by closure computation to find the entry point for nonterminal expansions.
	fn start_node_of(&self, nt: &SimpleSymbol) -> BasicGrammarNode;
}

/// Simple adapter used in tests until real grammar is wired.
#[derive(Clone)]
pub struct SimpleAdapter {
	pub start: BasicGrammarNode,
	pub exit: SimpleSymbol,
	pub edges: HashMap<usize, Vec<(SimpleSymbol, BasicGrammarNode)>>,
	pub starts: HashMap<String, BasicGrammarNode>,
}
impl SimpleAdapter {
	pub fn new(start: BasicGrammarNode, exit: SimpleSymbol) -> Self {
		Self { start, exit, edges: HashMap::new(), starts: HashMap::new() }
	}
	pub fn set_nt_start(&mut self, nt: &SimpleSymbol, node: BasicGrammarNode) {
		self.starts.insert(nt.name().to_string(), node);
	}
	pub fn push_edge(&mut self, from: &BasicGrammarNode, sym: SimpleSymbol, to: BasicGrammarNode) {
		self.edges.entry(from.payload().node_id()).or_default().push((sym, to));
	}
}
impl GrammarNetAdapter for SimpleAdapter {
	fn start_node(&self) -> BasicGrammarNode { self.start.clone() }
	fn exit_symbol(&self) -> SimpleSymbol { self.exit.clone() }
	fn is_terminal(&self, s: &SimpleSymbol) -> bool { s.is_terminal() }
	fn edges(&self, n: &BasicGrammarNode) -> Vec<(SimpleSymbol, BasicGrammarNode)> {
		self.edges.get(&n.payload().node_id()).cloned().unwrap_or_default()
	}
	fn rule_id_of(&self, _n: &BasicGrammarNode) -> RuleId {
		// SimpleAdapter is used in tests; we don't track real rule IDs yet.
		RuleId(0)
	}
	fn start_node_of(&self, nt: &SimpleSymbol) -> BasicGrammarNode { self.starts[nt.name()].clone() }
}
