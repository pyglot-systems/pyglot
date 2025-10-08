use super::adapter::GrammarNetAdapter;
use crate::graph::grammar::{BasicGrammar, BasicGrammarNode};
use crate::graph::symbol::{SimpleSymbol, Symbol};

impl GrammarNetAdapter for BasicGrammar {
	fn start_node(&self) -> BasicGrammarNode { BasicGrammar::start_node(self).clone() }

	fn exit_symbol(&self) -> SimpleSymbol { BasicGrammar::exit_symbol(self).clone() }

	fn is_terminal(&self, s: &SimpleSymbol) -> bool { s.is_terminal() }

	// TODO: when BasicGrammarNode exposes real adjacency, return it here.
	fn edges(&self, _n: &BasicGrammarNode) -> Vec<(SimpleSymbol, BasicGrammarNode)> { Vec::new() }

	fn start_node_of(&self, nt: &SimpleSymbol) -> BasicGrammarNode {
		BasicGrammar::start_node_of(self, nt).expect("no rule for nonterminal").clone()
	}
}
