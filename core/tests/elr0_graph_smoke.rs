//! ELR(0) must terminate when closure encounters a real grammar cycle.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::types::NodeId;

#[test]
fn elr0_builds_over_a_cyclic_canonical_graph() {
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let exit = SimpleSymbol::terminal("$");

	let n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 1, false));
	let n2 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 2, true));
	let mut rule = BasicGrammarRule::new("S", n0).unwrap();
	rule.add_node(n1).unwrap();
	rule.add_node(n2).unwrap();

	let mut grammar = BasicGrammar::new(exit);
	let rule_id = grammar.add_rule(&s, rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(rule_id, NodeId(0)),
			s.clone(),
			GrammarNodeKey::new(rule_id, NodeId(1)),
		)
		.unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(rule_id, NodeId(1)),
			a.clone(),
			GrammarNodeKey::new(rule_id, NodeId(2)),
		)
		.unwrap();

	let pilot = build_elr_0(&grammar);
	assert!(!pilot.states.is_empty());
	assert!(pilot.edges.iter().any(|edge| edge.payload.symbol.name() == "a"));
}
