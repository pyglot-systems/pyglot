use crate::graph::grammar::{BasicGrammarNode, GrammarNode, GrammarNodePayload};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use std::collections::HashMap;


/// Minimal read-only view the ELR(0) builder needs.
/// Later you can `impl GrammarNetAdapter for BasicGrammar`.
pub trait GrammarNetAdapter: Send + Sync {
	fn start_node(&self) -> BasicGrammarNode;
	fn exit_symbol(&self) -> SimpleSymbol;
	fn is_terminal(&self, sym: &SimpleSymbol) -> bool;
	fn edges(&self, node: &BasicGrammarNode) -> Vec<(SimpleSymbol, BasicGrammarNode)>;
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
	fn start_node_of(&self, nt: &SimpleSymbol) -> BasicGrammarNode {
		self.starts[nt.name()].clone()
	}
}
