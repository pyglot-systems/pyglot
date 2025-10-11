use super::adapter::GrammarNetAdapter;
use crate::graph::grammar::{BasicGrammar, BasicGrammarNode, GrammarNode};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::types::RuleId;

impl GrammarNetAdapter for BasicGrammar {
	fn start_node(&self) -> BasicGrammarNode { self.start_node().clone() }

	fn exit_symbol(&self) -> SimpleSymbol { self.exit_symbol().clone() }

	fn is_terminal(&self, s: &SimpleSymbol) -> bool { s.is_terminal() }

	fn edges(&self, n: &BasicGrammarNode) -> Vec<(SimpleSymbol, BasicGrammarNode)> { n.out_edges() }

	/// Maps a grammar node to its owning rule.
	///
	/// Looks up the node’s left-hand-side symbol in the grammar’s
	/// internal rule index and wraps it in a `RuleId`.
	fn rule_id_of(&self, n: &BasicGrammarNode) -> RuleId {
		let sym = n.payload().symbol();
		self.rule_id_for_symbol(sym).expect("adapter: node symbol has no owning rule")
	}

	fn start_node_of(&self, nt: &SimpleSymbol) -> BasicGrammarNode {
		self.start_node_of(nt).expect("adapter: nonterminal has no start node").clone()
	}
}
