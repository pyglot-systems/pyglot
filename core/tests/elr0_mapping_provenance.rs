//! ELR(0) mapping-source provenance for base and closure items.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::types::NodeId;

fn node(symbol: &SimpleSymbol, id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(symbol.clone(), id, reducible))
}

#[test]
fn mappings_distinguish_base_and_closure_sources() {
	let s = SimpleSymbol::non_terminal("S");
	let a_nt = SimpleSymbol::non_terminal("A");
	let x = SimpleSymbol::terminal("x");
	let a = SimpleSymbol::terminal("a");
	let exit = SimpleSymbol::terminal("$");

	let mut s_rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	s_rule.add_node(node(&s, 1, false)).unwrap();
	s_rule.add_node(node(&s, 2, true)).unwrap();
	let mut a_rule = BasicGrammarRule::new("A", node(&a_nt, 0, false)).unwrap();
	a_rule.add_node(node(&a_nt, 1, true)).unwrap();

	let mut grammar = BasicGrammar::new(exit);
	let s_id = grammar.add_rule(&s, s_rule).unwrap();
	let a_id = grammar.add_rule(&a_nt, a_rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	grammar
		.add_edge(GrammarNodeKey::new(s_id, NodeId(0)), x.clone(), GrammarNodeKey::new(s_id, NodeId(1)))
		.unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(s_id, NodeId(1)),
			a_nt.clone(),
			GrammarNodeKey::new(s_id, NodeId(2)),
		)
		.unwrap();
	grammar
		.add_edge(GrammarNodeKey::new(a_id, NodeId(0)), a.clone(), GrammarNodeKey::new(a_id, NodeId(1)))
		.unwrap();

	let pilot = build_elr_0(&grammar);
	let closure_state = pilot
		.edges
		.iter()
		.find(|edge| edge.from == 0 && edge.payload.symbol == x)
		.expect("root must shift x")
		.to;
	let base_edge = pilot
		.edges
		.iter()
		.find(|edge| edge.from == closure_state && edge.payload.symbol == a_nt)
		.expect("base item must have an A transition");
	let closure_edge = pilot
		.edges
		.iter()
		.find(|edge| edge.from == closure_state && edge.payload.symbol == a)
		.expect("closure-only A entry must have an a transition");

	let base_mapping = &base_edge.payload.vms_surjunctive_mappings[0];
	assert!(base_mapping.is_from_base_item);
	let base_source =
		&pilot.states[closure_state].base_items.items[base_mapping.source_candidate_item_number];
	assert_eq!(base_source.key.rule, s_id);
	assert_eq!(base_source.key.node, NodeId(1));
	let base_target =
		&pilot.states[base_edge.to].base_items.items[base_mapping.target_candidate_item_id];
	assert_eq!(base_target.key.rule, s_id);
	assert_eq!(base_target.key.node, NodeId(2));

	let closure_mapping = &closure_edge.payload.vms_surjunctive_mappings[0];
	assert!(!closure_mapping.is_from_base_item);
	let closure_source =
		&pilot.states[closure_state].closure_items.items[closure_mapping.source_candidate_item_number];
	assert_eq!(closure_source.key.rule, a_id);
	assert_eq!(closure_source.key.node, NodeId(0));
	let closure_target =
		&pilot.states[closure_edge.to].base_items.items[closure_mapping.target_candidate_item_id];
	assert_eq!(closure_target.key.rule, a_id);
	assert_eq!(closure_target.key.node, NodeId(1));
}
