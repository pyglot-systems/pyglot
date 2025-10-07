use crate::graph::grammar::{BasicGrammar, BasicGrammarNode};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use super::adapter::GrammarNetAdapter;

impl GrammarNetAdapter for BasicGrammar {
	fn start_node(&self) -> BasicGrammarNode {
		self.start_node().clone()
	}

	fn exit_symbol(&self) -> SimpleSymbol {
		self.exit_symbol().clone()
	}

	fn is_terminal(&self, s: &SimpleSymbol) -> bool {
		s.is_terminal()
	}

	fn edges(&self, n: &BasicGrammarNode) -> Vec<(SimpleSymbol, BasicGrammarNode)> {
		self.edges_of(n)
	}

	fn start_node_of(&self, nt: &SimpleSymbol) -> BasicGrammarNode {
		self.start_node_of(nt)
			.expect("no rule for nonterminal")
			.clone()
	}
}
